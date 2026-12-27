use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{header, Client, Response, StatusCode, Url};
use ring::rand::{SecureRandom, SystemRandom};
use std::{env, fs, path::PathBuf, time::Duration};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    server: String,
    cookie: String,
}

#[derive(Deserialize)]
struct Pair {
    code: String,
    expires_in: u64,
}

pub(super) struct Api {
    http: Client,
    base: String,
    path: PathBuf,
    cookie: Option<String>,
    space: Option<String>,
    binding: std::sync::OnceLock<String>,
}

fn origin(value: &str) -> Result<String> {
    let url = Url::parse(value).context("provide the HTTPS origin of Xero Ops")?;
    ensure!(
        (url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.path() == "/"
            && url.query().is_none(),
        "use a dedicated HTTPS origin or local loopback"
    );
    Ok(url.origin().ascii_serialization())
}

fn default_path() -> Result<PathBuf> {
    let dir = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .context("provide --session-file")?;
    Ok(dir.join("xero-ops/cli.json"))
}
fn check_cookie(cookie: &str, base: &str) -> Result<()> {
    let prefix = if base.starts_with("https://") {
        "__Host-xero_ops="
    } else {
        "xero_ops_session="
    };
    let value = cookie.strip_prefix(prefix).context("invalid Ops session")?;
    ensure!(
        value.len() == 43
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "invalid Ops session"
    );
    Ok(())
}

impl Api {
    pub(super) fn open(opt: Connection, login: bool) -> Result<Self> {
        let path = match opt.session_file {
            Some(path) => path,
            None => default_path()?,
        };
        let saved: Option<Saved> = if path.try_exists()? {
            let meta = fs::symlink_metadata(&path)?;
            ensure!(meta.is_file() && meta.len() < 4096, "invalid session file");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    meta.permissions().mode() & 0o077 == 0,
                    "session file must be owner-only"
                );
            }
            Some(
                serde_json::from_slice(&fs::read(&path)?)
                    .map_err(|_| anyhow::anyhow!("invalid session file"))?,
            )
        } else {
            None
        };
        let base = origin(
            &opt.server
                .or_else(|| env::var("XERO_OPS_URL").ok())
                .or_else(|| saved.as_ref().map(|s| s.server.clone()))
                .context("run xero-ops login --server https://ops.example.org first")?,
        )?;
        if let Some(s) = saved.as_ref() {
            ensure!(
                s.server == base,
                "session file belongs to a different server, use --session-file"
            );
            check_cookie(&s.cookie, &base)?;
        }
        ensure!(
            login || saved.is_some(),
            "sign in first with xero-ops login --server {base}"
        );
        let space = opt
            .space
            .or_else(|| env::var("XERO_OPS_SPACE").ok())
            .map(|name| {
                if matches!(name.as_str(), "local" | "personal") || name.starts_with("org:") {
                    name
                } else {
                    format!("org:{name}")
                }
            });
        Ok(Self {
            space,
            binding: std::sync::OnceLock::new(),
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .user_agent(concat!("xero-ops-cli/", env!("CARGO_PKG_VERSION")))
                .build()?,
            base,
            path,
            cookie: if login { None } else { saved.map(|s| s.cookie) },
        })
    }
    async fn send(&self, path: &str, body: Option<&Value>) -> Result<Response> {
        let url = format!("{}{path}", self.base);
        let mut req = if let Some(payload) = body {
            self.http
                .post(url)
                .header(header::ORIGIN, &self.base)
                .json(payload)
        } else {
            self.http.get(url)
        };
        let scoped = matches!(path, "/api/board" | "/api/workspace");
        if scoped {
            if let Some(space) = &self.space {
                req = req.query(&[("space", space)]);
            }
            if let Some(binding) = self.binding.get() {
                req = req.header("x-xero-space", binding);
            }
        }
        if let Some(cookie) = &self.cookie {
            let mut h = header::HeaderValue::from_str(cookie).context("invalid session")?;
            h.set_sensitive(true);
            req = req.header(header::COOKIE, h);
        }
        let response = req
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("cannot reach Xero Ops at {}", self.base))?;
        if response.status().is_success() {
            if scoped {
                if let Some(binding) = response.headers().get("x-xero-space") {
                    let value = binding.to_str()?;
                    ensure!(
                        self.binding.get_or_init(|| value.to_owned()) == value,
                        "workspace changed"
                    );
                } else {
                    ensure!(
                        self.space.is_none() && self.binding.get().is_none(),
                        "server does not support separate boards"
                    );
                }
            }
            return Ok(response);
        }
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            bail!("sign in again with xero-ops login --server {}", self.base)
        }
        if status == StatusCode::CONFLICT {
            bail!("the plan changed on the server, refresh and try again")
        }
        let msg = response.json::<Value>().await.ok().and_then(|v| {
            v.get("error")?
                .as_str()
                .filter(|s| collect::segment(s))
                .map(str::to_owned)
        });
        bail!("{} {}", status, msg.unwrap_or_default())
    }
    pub(super) async fn login(&self, open: bool) -> Result<()> {
        let mut buf = [0u8; 32];
        SystemRandom::new()
            .fill(&mut buf)
            .map_err(|_| anyhow::anyhow!("could not begin login"))?;
        let payload = json!({"secret":URL_SAFE_NO_PAD.encode(buf)});
        let pair: Pair = self
            .send("/api/cli/start", Some(&payload))
            .await?
            .json()
            .await
            .context("invalid pairing response")?;
        ensure!(
            pair.code.len() == 9 && collect::segment(&pair.code),
            "invalid pairing code"
        );
        let url = format!("{}/cli", self.base);
        eprintln!("Open {url} in your browser.\nEnter {} only on that site to authorize this terminal. Expires in five minutes.",pair.code);
        if open {
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(&url).status();
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("xdg-open").arg(&url).status();
        }
        let end = std::time::Instant::now() + Duration::from_secs(pair.expires_in.min(300));
        while std::time::Instant::now() < end {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let res = self.send("/api/cli/finish", Some(&payload)).await?;
            if res.status() == StatusCode::ACCEPTED {
                continue;
            }
            ensure!(
                res.status() == StatusCode::NO_CONTENT,
                "unexpected login response"
            );
            let cookie = res
                .headers()
                .get(header::SET_COOKIE)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.split(';').next())
                .context("session missing")?;
            check_cookie(cookie, &self.base)?;
            let saved = Saved {
                cookie: cookie.into(),
                server: self.base.clone(),
            };
            plan::atomic_write(&self.path, &serde_json::to_vec(&saved)?)?;
            println!("Signed in to {}", self.base);
            return Ok(());
        }
        bail!("pairing expired")
    }
    pub(super) async fn logout(&self) -> Result<()> {
        self.send("/api/logout", Some(&json!({}))).await?;
        fs::remove_file(&self.path)?;
        println!("Signed out of {}", self.base);
        Ok(())
    }
    pub(super) async fn whoami(&self) -> Result<Value> {
        Ok(self.send("/api/session", None).await?.json().await?)
    }
    pub(super) async fn relations(&self) -> Result<crate::relations::Board> {
        Ok(self.send("/api/board", None).await?.json().await?)
    }
    pub(super) async fn board(&self) -> Result<Workspace> {
        let board: Workspace = self.send("/api/workspace", None).await?.json().await?;
        board.validate()?;
        Ok(board)
    }
    pub(super) async fn save(&self, change: Mutation) -> Result<Workspace> {
        if self.space.is_none() && self.binding.get().is_some_and(|b| b != "local") {
            bail!("choose --space personal or --space ORG before editing. List boards with xero-ops spaces");
        }
        let body = serde_json::to_value(change)?;
        ensure!(
            serde_json::to_vec(&body)?.len() <= 256 * 1024,
            "split this import into smaller groups"
        );
        let board: Workspace = self
            .send("/api/workspace", Some(&body))
            .await?
            .json()
            .await?;
        board.validate()?;
        Ok(board)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_limits_credentials_to_its_endpoint() {
        assert!(origin("http://ops.example.com").is_err());
        assert!(origin("https://ops.example.com/path").is_err());
        let base = origin("https://ops.example.com/").unwrap();
        assert_eq!(base, "https://ops.example.com");
        assert!(check_cookie(&format!("__Host-xero_ops={}", "a".repeat(43)), &base).is_ok());
        assert!(check_cookie(&format!("xero_ops_session={}", "a".repeat(43)), &base).is_err());
        assert!(origin("http://127.0.0.1:9999").is_ok());
    }
}
