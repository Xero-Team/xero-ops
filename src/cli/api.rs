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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_space: Option<DefaultSpace>,
}

// A name alone can point to another board after an organization change.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultSpace {
    key: String,
    binding: String,
}

impl DefaultSpace {
    fn matches(&self, identity: &Value) -> bool {
        find_space(identity, &self.key).is_some_and(|s| s["binding"] == self.binding)
    }
}

fn selector(name: String) -> String {
    if matches!(name.as_str(), "local" | "personal") || name.starts_with("org:") {
        name
    } else {
        format!("org:{name}")
    }
}

fn find_space<'a>(identity: &'a Value, key: &str) -> Option<&'a Value> {
    identity["spaces"].as_array()?.iter().find(|s| {
        s["key"]
            .as_str()
            .is_some_and(|k| k.eq_ignore_ascii_case(key))
    })
}

fn verified_default(identity: &Value, key: &str) -> Result<DefaultSpace> {
    let record =
        find_space(identity, key).context("no access to this workspace, run xero-ops spaces")?;
    Ok(DefaultSpace {
        key: record["key"]
            .as_str()
            .context("missing workspace key")?
            .into(),
        binding: record["binding"]
            .as_str()
            .context("missing workspace identity")?
            .into(),
    })
}

#[derive(Deserialize)]
struct Pair {
    code: String,
    expires_in: u64,
    #[serde(default)]
    device_days: u16,
}

pub(super) struct Api {
    http: Client,
    base: String,
    path: PathBuf,
    cookie: Option<String>,
    space: Option<String>,
    default_space: Option<DefaultSpace>,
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

fn read_saved(path: &std::path::Path) -> Result<Option<Saved>> {
    if path.try_exists()? {
        let meta = fs::symlink_metadata(path)?;
        ensure!(meta.is_file() && meta.len() < 4096, "invalid session file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                meta.permissions().mode() & 0o077 == 0,
                "session file must be owner-only"
            );
        }
        Ok(Some(
            serde_json::from_slice(&fs::read(path)?)
                .map_err(|_| anyhow::anyhow!("invalid session file"))?,
        ))
    } else {
        Ok(None)
    }
}

impl Api {
    pub(super) fn open(opt: Connection, login: bool) -> Result<Self> {
        let path = match opt.session_file {
            Some(path) => path,
            None => default_path()?,
        };
        let saved = read_saved(&path)?;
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
        let default_space = saved.as_ref().and_then(|s| s.default_space.clone());
        let mut space = opt.space.map(selector);
        let binding = std::sync::OnceLock::new();
        if !login {
            space = space.or_else(|| env::var("XERO_OPS_SPACE").ok().map(selector));
            if let (None, Some(default)) = (&space, &default_space) {
                space = Some(default.key.clone());
                let _ = binding.set(default.binding.clone());
            }
        }
        Ok(Self {
            space,
            default_space,
            binding,
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .user_agent(concat!("xero-ops-cli/", env!("CARGO_PKG_VERSION")))
                .build()?,
            base,
            path,
            cookie: saved.map(|s| s.cookie),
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
        let msg = response.json::<Value>().await.ok().and_then(|v| {
            v.get("error")?
                .as_str()
                .filter(|s| collect::segment(s))
                .map(str::to_owned)
        });
        match msg.as_deref() {
            Some("device_verification_required") => bail!(
                "verify private membership by signing in at {}/cli again, then retry",
                self.base
            ),
            Some("membership_unavailable") => {
                bail!("membership check unavailable, try again later")
            }
            Some("space_changed" | "space_not_available") => {
                bail!("workspace unavailable or changed. Run xero-ops spaces and xero-ops use NAME. For a private membership, sign in at {}/cli again", self.base)
            }
            Some("device_limit") => {
                bail!("remove an old device at {}/cli, then try again", self.base)
            }
            Some("device_login_disabled") => {
                bail!("the server does not support remembered devices, omit --remember")
            }
            _ if status == StatusCode::CONFLICT => {
                bail!("the plan changed on the server, refresh and try again")
            }
            _ => bail!("{} {}", status, msg.unwrap_or_default()),
        }
    }
    pub(super) async fn login(
        &mut self,
        open: bool,
        remember: bool,
        device: Option<String>,
    ) -> Result<()> {
        let old = self.cookie.take();
        let label = device.unwrap_or_else(|| format!("{} CLI", env::consts::OS));
        ensure!(
            plan::text(&label, 1, 48, false),
            "use a device name of 1–48 printable characters"
        );
        let mut buf = [0u8; 32];
        SystemRandom::new()
            .fill(&mut buf)
            .map_err(|_| anyhow::anyhow!("could not begin login"))?;
        let payload = json!({"secret":URL_SAFE_NO_PAD.encode(buf)});
        let mut start = payload.clone();
        if remember {
            start["device"] = json!(label.trim());
        }
        let pair: Pair = self
            .send("/api/cli/start", Some(&start))
            .await?
            .json()
            .await
            .context("invalid pairing response")?;
        ensure!(
            pair.code.len() == 9 && collect::segment(&pair.code),
            "invalid pairing code"
        );
        ensure!(
            remember == (pair.device_days > 0),
            "server does not support this login mode"
        );
        let url = format!("{}/cli", self.base);
        eprintln!("Open {url} in your browser.\nEnter {} only on that site to authorize this terminal. Expires in five minutes.",pair.code);
        if remember {
            eprintln!(
                "Device: {} · {} days. Revoke at {url}.",
                label.trim(),
                pair.device_days
            );
        }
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
            self.cookie = Some(cookie.into());
            let verified = self.finish_login(remember, old.as_deref()).await;
            if let Err(err) = verified {
                // A failed local save must not leave a new unattended device.
                let _ = self.send("/api/logout", Some(&json!({}))).await;
                return Err(err);
            }
            if let Some(previous) = old {
                let fresh = self.cookie.replace(previous);
                if self.send("/api/logout", Some(&json!({}))).await.is_err() {
                    eprintln!("Revoke the old device at {url} if it is still listed.");
                }
                self.cookie = fresh;
            }
            println!("Signed in to {}", self.base);
            return Ok(());
        }
        bail!("pairing expired")
    }
    fn save_session(&self, expected: Option<&str>) -> Result<()> {
        // Never replace another login from a simultaneous command.
        let _lock = self.check_saved(expected)?;
        let saved = Saved {
            server: self.base.clone(),
            cookie: self.cookie.clone().context("no active login")?,
            default_space: self.default_space.clone(),
        };
        plan::atomic_write(&self.path, &serde_json::to_vec(&saved)?)
    }

    // A separate lock survives the atomic rename of the session itself.
    // Hold it only for local file operations, never while waiting on a server.
    fn check_saved(&self, expected: Option<&str>) -> Result<fs::File> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut name = self.path.as_os_str().to_os_string();
        name.push(".cli-lock");
        let mut options = fs::OpenOptions::new();
        options.create(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(name)?;
        lock.try_lock()
            .context("another command is updating your login, try again")?;
        let prior = read_saved(&self.path)?;
        ensure!(
            prior.as_ref().map(|s| s.cookie.as_str()) == expected
                && prior.is_none_or(|s| s.server == self.base),
            "login changed while this command was running, try again"
        );
        Ok(lock)
    }

    async fn finish_login(&mut self, remember: bool, previous: Option<&str>) -> Result<()> {
        let identity = self.whoami().await?;
        ensure!(
            identity["cli"] == true && remember == identity["device"].is_object(),
            "server returned an unexpected login mode"
        );
        self.default_space = if let Some(key) = &self.space {
            Some(verified_default(&identity, key)?)
        } else {
            self.default_space.take().filter(|d| d.matches(&identity))
        };
        self.save_session(previous)
    }

    pub(super) fn is_default(&self, space: &Value) -> bool {
        self.default_space
            .as_ref()
            .is_some_and(|d| space["key"] == d.key && space["binding"] == d.binding)
    }

    pub(super) async fn set_default(&mut self, name: Option<String>, machine: bool) -> Result<()> {
        let identity = self.whoami().await?;
        self.default_space = name
            .map(|n| verified_default(&identity, &selector(n)))
            .transpose()?;
        self.save_session(self.cookie.as_deref())?;
        let value = self.default_space.as_ref().map(|s| s.key.as_str());
        if machine {
            return print_json(&json!({"server": self.base, "default_space":value}));
        }
        println!("Default workspace: {}", value.unwrap_or("(none)"));
        Ok(())
    }

    pub(super) async fn current(&self, machine: bool) -> Result<()> {
        let mut identity = self.whoami().await?;
        let selected = if let Some(key) = &self.space {
            let default = verified_default(&identity, key)?;
            ensure!(
                self.binding.get().is_none_or(|b| *b == default.binding),
                "saved workspace has changed, run xero-ops use NAME"
            );
            default.key
        } else {
            identity["spaces"][0]["key"]
                .as_str()
                .context("no workspace")?
                .to_owned()
        };
        let default = self.default_space.as_ref().map(|d| d.key.as_str());
        if machine {
            identity["server"] = json!(self.base);
            identity["space"] = json!(selected);
            identity["default_space"] = json!(default);
            return print_json(&identity);
        }
        println!(
            "Server: {}\nAccount: {}\nWorkspace: {}\nDefault: {}",
            self.base,
            identity["username"].as_str().unwrap_or("?"),
            selected,
            default.unwrap_or("(none)")
        );
        if let Some(device) = identity["device"]["name"].as_str() {
            println!(
                "Device: {}\nExpires: {}",
                device,
                identity["device"]["expires_at"].as_str().unwrap_or("?")
            );
        } else {
            println!("Expires in: {} seconds", identity["expires_in"]);
        }
        Ok(())
    }

    pub(super) async fn logout(&self) -> Result<()> {
        self.send("/api/logout", Some(&json!({}))).await?;
        let _lock = self.check_saved(self.cookie.as_deref())?;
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
    fn legacy_sessions_need_no_migration_and_defaults_follow_the_account() {
        let saved: Saved = serde_json::from_value(
            json!({"server":"https://ops.example.com","cookie":"placeholder"}),
        )
        .unwrap();
        assert!(saved.default_space.is_none());
        let scope = |uid, oid| {
            json!({"spaces":[
                {"key":"personal","binding":format!("user-{uid}")},
                {"key":"org:Example","binding":format!("user-{uid}.org-{oid}")}
            ]})
        };
        let user = scope(11, 41);
        let personal = verified_default(&user, "personal").unwrap();
        assert!(personal.matches(&user));
        assert!(!personal.matches(&scope(12, 41)));
        let org = verified_default(&user, &selector("example".into())).unwrap();
        assert_eq!(org.key, "org:Example");
        assert!(org.matches(&user));
        assert!(!org.matches(&scope(11, 42)));
        assert!(!org.matches(&scope(12, 41)));
        assert!(verified_default(&user, "org:Elsewhere").is_err());
    }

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
