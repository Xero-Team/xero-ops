//! GitHub App authorization. The user token lives only for identity and membership reads.
use super::*;
use axum::extract::Query;
use reqwest::{Client, Url};
use serde_json::json;

const TIMEOUT: Delay = Delay::from_secs(600);
const MAX_FLOWS: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    client_id: String,
    client_secret_file: PathBuf,
    origin: String,
    organizations: BTreeMap<String, u64>,
}
pub(super) struct GitHub {
    pub(super) base: String,
    client_id: String,
    secret: String,
    organizations: BTreeMap<String, u64>,
    http: Client,
    flows: Mutex<VecDeque<Flow>>,
    #[cfg(test)]
    pub(super) mock: Option<String>,
}
struct Flow {
    state: Fingerprint,
    binding: Fingerprint,
    verifier: String,
    origin: String,
    next: String,
    view: String,
    expires: Instant,
    grant: Option<String>,
}
#[derive(Deserialize)]
struct Grant {
    access_token: String,
}
#[derive(Deserialize)]
struct User {
    id: u64,
    login: String,
}
#[derive(Deserialize)]
struct Org {
    id: u64,
    login: String,
}
#[derive(Deserialize)]
struct Membership {
    state: String,
    organization: Org,
}

impl GitHub {
    pub(super) fn new(path: &Path) -> Result<Self> {
        let cfg: Settings = toml::from_str(&fs::read_to_string(path)?)
            .map_err(|_| anyhow::anyhow!("invalid GitHub settings"))?;
        ensure!(
            collect::segment(&cfg.client_id),
            "invalid GitHub App client ID"
        );
        let origin = Origin::parse(&cfg.origin)?.1;
        ensure!(
            origin.secure && cfg.origin == origin.base,
            "use an exact HTTPS origin without a trailing slash"
        );
        ensure!(
            !cfg.organizations.is_empty()
                && cfg
                    .organizations
                    .iter()
                    .all(|(name, &id)| collect::segment(name) && id > 0)
                && cfg.organizations.values().collect::<HashSet<_>>().len()
                    == cfg.organizations.len(),
            "set unique GitHub organization IDs"
        );
        let secret_path = path
            .parent()
            .unwrap_or(Path::new("."))
            .join(&cfg.client_secret_file);
        let secret = super::super::private_file(&secret_path)?;
        ensure!(
            (24..=256).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_graphic()),
            "invalid GitHub client secret file"
        );
        Ok(Self {
            base: cfg.origin,
            client_id: cfg.client_id,
            secret,
            organizations: cfg.organizations,
            http: Client::builder()
                .user_agent(concat!("xero-ops/", env!("CARGO_PKG_VERSION")))
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Delay::from_secs(10))
                .build()?,
            flows: Mutex::default(),
            #[cfg(test)]
            mock: None,
        })
    }
    fn url(&self, path: &str, api: bool) -> String {
        #[cfg(test)]
        if let Some(base) = &self.mock {
            return format!("{base}{path}");
        }
        let base = if api {
            "https://api.github.com"
        } else {
            "https://github.com"
        };
        format!("{base}{path}")
    }

    fn matches(&self, membership: &Membership) -> bool {
        membership.state == "active"
            && self.organizations.iter().any(|(name, &id)| {
                id == membership.organization.id
                    && name.eq_ignore_ascii_case(&membership.organization.login)
            })
    }
    async fn exchange(&self, code: &str, verifier: &str) -> Result<Option<Actor>> {
        let grant: Grant = collect::json(
            self.http
                .post(self.url("/login/oauth/access_token", false))
                .header(header::ACCEPT, "application/json")
                .form(&[
                    ("client_id", self.client_id.as_str()),
                    ("client_secret", self.secret.as_str()),
                    ("code", code),
                    (
                        "redirect_uri",
                        &format!("{}/auth/github/callback", self.base),
                    ),
                    ("code_verifier", verifier),
                ]),
        )
        .await
        .context("token exchange")?;
        ensure!(!grant.access_token.is_empty(), "token exchange failed");
        let get = |path: &str| {
            self.http
                .get(self.url(path, true))
                .header(header::ACCEPT, "application/vnd.github+json")
                .bearer_auth(&grant.access_token)
        };
        let user: User = collect::json(get("/user")).await.context("user lookup")?;
        ensure!(
            user.id > 0 && collect::segment(&user.login),
            "unusable identity"
        );
        let mut names = Vec::new();
        for page in 1..=20 {
            let rows: Vec<Membership> = collect::json(get(&format!(
                "/user/memberships/orgs?state=active&per_page=100&page={page}"
            )))
            .await
            .context("membership lookup")?;
            for row in &rows {
                if self.matches(row) && !names.contains(&row.organization.login) {
                    names.push(row.organization.login.clone());
                }
            }
            if rows.len() < 100 || !names.is_empty() {
                break;
            }
        }
        if names.is_empty() {
            return Ok(None);
        }
        Ok(Some(Actor {
            username: user.login,
            github_id: Some(user.id),
            organizations: names,
            cli: false,
        }))
    }
    async fn take(&self, key: &str, grant: bool) -> Option<Flow> {
        let value = fingerprint(key.as_bytes());
        let mut flows = self.flows.lock().await;
        flows.retain(|f| f.expires > Instant::now());
        let index = flows
            .iter()
            .position(|f| f.state == value && f.grant.is_some() == grant)?;
        flows.remove(index)
    }
}
fn flow_cookie(origin: &Origin) -> &'static str {
    if origin.secure {
        "__Host-xero_login"
    } else {
        "xero_ops_login"
    }
}
fn failure(reason: &str) -> Response {
    Redirect::to(&format!("/login?error={reason}")).into_response()
}

pub(super) async fn config(State(auth): State<Arc<Auth>>) -> Response {
    if let Some(gh) = &auth.github {
        Json(json!({"mode":"github","organizations":gh.organizations.keys().collect::<Vec<_>>(),"lifetime":auth.lifetime().as_secs()})).into_response()
    } else {
        Json(json!({"mode":"local"})).into_response()
    }
}
#[derive(Deserialize)]
pub(super) struct Start {
    #[serde(default)]
    next: String,
    #[serde(default)]
    view: String,
}
pub(super) async fn start(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    Json(body): Json<Start>,
) -> Response {
    let Some(gh) = &auth.github else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if body.next.len() > 320
        || !body
            .next
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
    {
        return error(StatusCode::BAD_REQUEST, "invalid_target");
    }
    let (Ok(state), Ok(binding), Ok(verifier)) = (random(), random(), random()) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    };
    let challenge = URL_SAFE_NO_PAD.encode(fingerprint(verifier.as_bytes()));
    let mut flows = gh.flows.lock().await;
    flows.retain(|f| f.expires > Instant::now());
    if flows.len() >= MAX_FLOWS {
        return error(StatusCode::TOO_MANY_REQUESTS, "try_later");
    }
    flows.push_back(Flow {
        state: fingerprint(state.as_bytes()),
        binding: fingerprint(binding.as_bytes()),
        verifier,
        origin: origin.base.clone(),
        next: body.next,
        view: match body.view.as_str() {
            "plans" => "/plans",
            "board" => "/board",
            "cli" => "/cli",
            _ => "/",
        }
        .to_owned(),
        expires: Instant::now() + TIMEOUT,
        grant: None,
    });
    let mut url = Url::parse("https://github.com/login/oauth/authorize").expect("fixed GitHub URL");
    url.query_pairs_mut()
        .append_pair("client_id", &gh.client_id)
        .append_pair("redirect_uri", &format!("{}/auth/github/callback", gh.base))
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("allow_signup", "false");
    (
        [(
            header::SET_COOKIE,
            origin.set_cookie(flow_cookie(&origin), &binding, TIMEOUT),
        )],
        Json(json!({"url":url.as_str()})),
    )
        .into_response()
}

#[derive(Deserialize, Default)]
pub(super) struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}
pub(super) async fn callback(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> Response {
    let Some(gh) = &auth.github else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if origin.base != gh.base {
        return failure("invalid");
    }
    let Some(state) = query.state else {
        return failure("invalid");
    };
    let Some(mut flow) = gh.take(&state, false).await else {
        return failure("invalid");
    };
    if query.error.is_some() {
        return failure("cancelled");
    }
    let Some(code) = query.code.filter(|s| !s.is_empty() && s.len() < 512) else {
        return failure("invalid");
    };
    flow.grant = Some(code);
    if flow.origin != origin.base {
        // GitHub always returns to HTTPS. A private entry point has a separate browser
        // cookie. Pass it only a short-lived, single-use handle, never the OAuth code.
        let Ok(handle) = random() else {
            return failure("unavailable");
        };
        flow.state = fingerprint(handle.as_bytes());
        flow.expires = Instant::now() + Delay::from_secs(45);
        let location = format!("{}/auth/github/complete?handle={handle}", flow.origin);
        gh.flows.lock().await.push_back(flow);
        return Redirect::to(&location).into_response();
    }
    finish(&auth, gh, &origin, headers, flow).await
}

#[derive(Deserialize)]
pub(super) struct Complete {
    handle: String,
}
pub(super) async fn complete(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
    Query(query): Query<Complete>,
) -> Response {
    let Some(gh) = &auth.github else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(flow) = gh.take(&query.handle, true).await else {
        return failure("invalid");
    };
    finish(&auth, gh, &origin, headers, flow).await
}

async fn finish(
    auth: &Auth,
    gh: &GitHub,
    origin: &Origin,
    headers: HeaderMap,
    flow: Flow,
) -> Response {
    let name = flow_cookie(origin);
    if flow.origin != origin.base || Origin::read_named(name, &headers) != Some(flow.binding) {
        return failure("invalid");
    }
    let Some(code) = flow.grant else {
        return failure("invalid");
    };
    let result =
        tokio::time::timeout(Delay::from_secs(17), gh.exchange(&code, &flow.verifier)).await;
    let mut response = match result {
        Ok(Ok(Some(actor))) => {
            let Ok(cookie) = auth.issue(origin, &headers, actor, auth.lifetime()).await else {
                return failure("unavailable");
            };
            let target = if flow.next.is_empty() {
                flow.view
            } else {
                format!("{}#{}", flow.view, flow.next)
            };
            ([(header::SET_COOKIE, cookie)], Redirect::to(&target)).into_response()
        }
        Ok(Ok(None)) => failure("membership"),
        Ok(Err(e)) => {
            eprintln!("GitHub login failed during {e}");
            failure("unavailable")
        }
        Err(_) => failure("unavailable"),
    };
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&origin.set_cookie(name, "", Delay::ZERO))
            .expect("fixed cookie attributes"),
    );
    response
}
