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
    #[serde(default)]
    direct_memberships: bool,
    #[serde(default)]
    membership_token_files: BTreeMap<String, PathBuf>,
    organizations: BTreeMap<String, u64>,
}
pub(super) struct GitHub {
    pub(super) base: String,
    client_id: String,
    secret: String,
    direct_memberships: bool,
    membership_token_files: BTreeMap<String, PathBuf>,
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
enum Login {
    Member(Actor),
    NotVerified(u64),
    NotPersonal,
}
#[derive(Deserialize)]
struct Grant {
    access_token: String,
}
#[derive(Deserialize)]
struct User {
    id: u64,
    login: String,
    #[serde(rename = "type")]
    kind: String,
}
#[derive(Deserialize)]
struct Org {
    id: u64,
    login: String,
}
#[derive(Deserialize)]
struct MemberAccount {
    id: u64,
    login: String,
}
#[derive(Deserialize)]
struct DirectMembership {
    user: MemberAccount,
    organization: Org,
    state: String,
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
                && (!cfg.direct_memberships || cfg.organizations.len() <= 20)
                && cfg
                    .organizations
                    .iter()
                    .all(|(name, &id)| collect::segment(name) && id > 0)
                && cfg
                    .organizations
                    .keys()
                    .map(|s| s.to_ascii_lowercase())
                    .collect::<HashSet<_>>()
                    .len()
                    == cfg.organizations.len()
                && cfg.organizations.values().collect::<HashSet<_>>().len()
                    == cfg.organizations.len(),
            "set unique GitHub organization names and IDs (up to 20 for direct verification)"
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
        ensure!(
            cfg.membership_token_files
                .keys()
                .all(|n| cfg.organizations.contains_key(n)),
            "membership token files must match configured organizations"
        );
        let membership_token_files = cfg
            .membership_token_files
            .into_iter()
            .map(|(name, p)| (name, path.parent().unwrap_or(Path::new(".")).join(p)))
            .collect();
        Ok(Self {
            membership_token_files,
            base: cfg.origin,
            client_id: cfg.client_id,
            secret,
            direct_memberships: cfg.direct_memberships,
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

    pub(super) fn org_ids(&self) -> &BTreeMap<String, u64> {
        &self.organizations
    }
    pub(super) fn device_realm(&self) -> Result<Fingerprint> {
        Ok(fingerprint(&serde_json::to_vec(&(
            "github",
            &self.base,
            &self.client_id,
            &self.organizations,
            self.direct_memberships,
            self.membership_token_files.keys().collect::<Vec<_>>(),
        ))?))
    }

    // Revalidate only what was approved. A deployment can provide separately
    // managed, Members:read credentials for private memberships. In their
    // absence a public record or a new browser sign-in is required.
    pub(super) async fn device_memberships(
        &self,
        actor: &Actor,
        approved: &[String],
    ) -> Result<Vec<String>> {
        let uid = actor.github_id.context("no GitHub identity")?;
        ensure!(
            uid > 0 && collect::segment(&actor.username),
            "invalid identity"
        );
        let mut verified = Vec::new();
        let mut public = Vec::new();
        for (name, expected) in &self.organizations {
            if !approved.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                continue;
            }
            let Some(file) = self.membership_token_files.get(name) else {
                public.push(name);
                continue;
            };
            let read_token = super::super::private_file(file)?;
            ensure!(!read_token.is_empty(), "missing membership reader");
            let path = format!("/orgs/{name}/memberships/{}", actor.username);
            let res = self
                .http
                .get(self.url(&path, true))
                .header(header::ACCEPT, "application/vnd.github+json")
                .bearer_auth(read_token)
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("membership check failed"))?;
            if res.status() == StatusCode::NOT_FOUND {
                continue;
            }
            let item: DirectMembership = collect::response_json(res).await?;
            if item.state == "active"
                && item.user.id == uid
                && item.user.login.eq_ignore_ascii_case(&actor.username)
                && item.organization.id == *expected
                && name.eq_ignore_ascii_case(&item.organization.login)
            {
                verified.push(name.clone());
            }
        }
        if !public.is_empty() {
            let path = format!("/users/{}", actor.username);
            let get = |path: &str| {
                self.http
                    .get(self.url(path, true))
                    .header(header::ACCEPT, "application/vnd.github+json")
            };
            let mut matches = Vec::new();
            for page in 1..=20 {
                let orgs: Vec<Org> =
                    collect::json(get(&format!("{path}/orgs?per_page=100&page={page}"))).await?;
                for org in &orgs {
                    if self.allowed(org)
                        && public
                            .iter()
                            .any(|name| name.eq_ignore_ascii_case(&org.login))
                        && !matches.contains(&org.login)
                    {
                        matches.push(org.login.clone());
                    }
                }
                if orgs.len() < 100 || matches.len() == public.len() {
                    break;
                }
            }
            if !matches.is_empty() {
                let user: User = collect::json(get(&path)).await?;
                if user.kind == "User"
                    && user.id == uid
                    && user.login.eq_ignore_ascii_case(&actor.username)
                {
                    verified.extend(matches);
                }
            }
        }
        Ok(verified)
    }

    fn allowed(&self, org: &Org) -> bool {
        self.organizations
            .iter()
            .any(|(name, &id)| id == org.id && name.eq_ignore_ascii_case(&org.login))
    }
    fn related(&self, org: &Org) -> bool {
        self.organizations
            .iter()
            .any(|(name, &id)| id == org.id || name.eq_ignore_ascii_case(&org.login))
    }
    async fn direct(&self, user: &User, token: &str) -> Result<Vec<String>> {
        let mut names = Vec::new();
        let mut inaccessible = false;
        // Read only the signed-in person's membership of each configured org.
        // GitHub may hide a non-membership behind a 404. No team roster is needed.
        for (name, id) in &self.organizations {
            let path = format!("/user/memberships/orgs/{name}");
            let res = self
                .http
                .get(self.url(&path, true))
                .header(header::ACCEPT, "application/vnd.github+json")
                .bearer_auth(token)
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("membership request failed"))?;
            if res.status() == StatusCode::NOT_FOUND {
                continue;
            }
            // An installation may still be awaiting approval. An inaccessible
            // organization cannot grant access or veto a separate, verified one.
            if res.status() == StatusCode::FORBIDDEN {
                inaccessible = true;
                continue;
            }
            let item: DirectMembership = collect::response_json(res)
                .await
                .context("organization membership lookup")?;
            if item.state == "active"
                && item.user.id == user.id
                && item.user.login.eq_ignore_ascii_case(&user.login)
                && item.organization.id == *id
                && name.eq_ignore_ascii_case(&item.organization.login)
            {
                names.push(name.clone());
            }
        }
        ensure!(
            !inaccessible || !names.is_empty(),
            "membership access unavailable"
        );
        Ok(names)
    }
    async fn exchange(&self, code: &str, verifier: &str) -> Result<Login> {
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
        if user.kind != "User" {
            return Ok(Login::NotPersonal);
        }
        ensure!(
            user.id > 0 && collect::segment(&user.login),
            "unusable identity"
        );
        let names = if self.direct_memberships {
            self.direct(&user, &grant.access_token).await?
        } else {
            self.listed(&user, &grant.access_token).await?
        };
        if names.is_empty() {
            return Ok(Login::NotVerified(user.id));
        }
        Ok(Login::Member(Actor {
            username: user.login,
            github_id: Some(user.id),
            organizations: names,
            cli: false,
        }))
    }

    async fn listed(&self, user: &User, token: &str) -> Result<Vec<String>> {
        let get = |path: &str| {
            self.http
                .get(self.url(path, true))
                .header(header::ACCEPT, "application/vnd.github+json")
                .bearer_auth(token)
        };
        let mut names = Vec::new();
        let mut complete = false;
        let mut conflicting = false;
        for page in 1..=20 {
            let rows: Vec<Membership> = collect::json(get(&format!(
                "/user/memberships/orgs?state=active&per_page=100&page={page}"
            )))
            .await
            .context("membership lookup")?;
            for row in &rows {
                let org = &row.organization;
                if self.allowed(org) && row.state == "active" {
                    if !names.contains(&org.login) {
                        names.push(org.login.clone());
                    }
                } else if self.related(org) {
                    conflicting = true;
                }
            }
            complete = rows.len() < 100;
            if complete || names.len() == self.organizations.len() {
                break;
            }
        }
        // An App grant can see an empty membership list even for a public member.
        // Only try public evidence after a complete, successful, non-conflicting read.
        if names.is_empty() && complete && !conflicting {
            let path = format!("/users/{}", user.login);
            for page in 1..=20 {
                let orgs: Vec<Org> =
                    collect::json(get(&format!("{path}/orgs?per_page=100&page={page}")))
                        .await
                        .context("public membership lookup")?;
                for org in &orgs {
                    if self.allowed(org) && !names.contains(&org.login) {
                        names.push(org.login.clone());
                    }
                }
                if names.len() == self.organizations.len() || orgs.len() < 100 {
                    break;
                }
            }
            if !names.is_empty() {
                // The public endpoint addresses users by handle. Bind it back to
                // the authenticated numeric ID before granting an Ops session.
                let owner: User = collect::json(get(&path))
                    .await
                    .context("identity recheck")?;
                ensure!(
                    owner.kind == "User"
                        && owner.id == user.id
                        && owner.login.eq_ignore_ascii_case(&user.login),
                    "GitHub account changed during verification"
                );
                eprintln!("GitHub sign-in verified through public membership");
            }
        }
        Ok(names)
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
    #[serde(default)]
    space: String,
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
        view: destination(&body.view, &body.space, &auth),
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
        .append_pair("prompt", "select_account")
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
        Ok(Ok(Login::Member(actor))) => {
            if let Some(uid) = actor.github_id {
                if auth.devices.verified(uid, Some(&actor)).await.is_err() {
                    return failure("unavailable");
                }
            }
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
        Ok(Ok(Login::NotVerified(uid))) => {
            if auth.devices.verified(uid, None).await.is_err() {
                return failure("unavailable");
            }
            failure("membership")
        }
        Ok(Ok(Login::NotPersonal)) => failure("personal"),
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
