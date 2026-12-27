//! Origin-bound web and CLI sessions. No GitHub credentials are stored in sessions.
mod devices;
mod github;
#[cfg(test)]
mod github_tests;
mod pairing;
use super::*;
use axum::{
    extract::{DefaultBodyLimit, Request},
    http::{HeaderMap, HeaderValue, Method},
    middleware::{self, Next},
    response::Redirect,
    routing::post,
    Extension,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use std::{collections::VecDeque, time::Instant};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

const LIFETIME: Delay = Delay::from_secs(12 * 60 * 60);
const MAX_SESSIONS: usize = 256;
const COOLDOWN: Delay = Delay::from_secs(30);
const LIMIT: usize = 5;

type Fingerprint = [u8; 32];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Actor {
    pub username: String,
    pub github_id: Option<u64>,
    pub organizations: Vec<String>,
    pub cli: bool,
}
impl Actor {
    fn local(username: &str) -> Self {
        Self {
            username: username.to_owned(),
            github_id: None,
            organizations: Vec::new(),
            cli: false,
        }
    }
}

fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("session unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn fingerprint(b: &[u8]) -> Fingerprint {
    let mut result = [0; 32];
    result.copy_from_slice(digest::digest(&digest::SHA256, b).as_ref());
    result
}
// The input is a generated high-entropy secret. Compare fixed-length values.
fn login_key(username: &str, password: &str) -> Fingerprint {
    fingerprint(format!("{username}\0{password}").as_bytes())
}

#[derive(Clone)]
struct Origin {
    base: String,
    secure: bool,
}
impl Origin {
    fn parse(raw: &str) -> Result<(String, Self)> {
        let url = reqwest::Url::parse(raw).context("invalid --origin URL")?;
        let secure = url.scheme() == "https";
        let host = url.host_str().context("origin needs a host")?;
        let private = match host.parse::<std::net::Ipv4Addr>() {
            Ok(ip) => {
                ip.is_loopback() || ip.is_private() || matches!(ip.octets(), [100, 64..=127, _, _])
            }
            Err(_) => matches!(host, "localhost" | "[::1]"),
        };
        ensure!(
            secure || (url.scheme() == "http" && private),
            "HTTP is limited to loopback and private IPv4 origins. Use HTTPS for public names."
        );
        let base = url.origin().ascii_serialization();
        ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none(),
            "origin cannot contain credentials, path, query or fragment"
        );
        let authority = base
            .split_once("://")
            .context("origin needs a scheme")?
            .1
            .to_owned();
        Ok((authority, Self { base, secure }))
    }
    fn device_allowed(&self) -> bool {
        self.secure
            || reqwest::Url::parse(&self.base).is_ok_and(|url| {
                matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            })
    }
    fn name(&self) -> &'static str {
        if self.secure {
            "__Host-xero_ops"
        } else {
            "xero_ops_session"
        }
    }
    fn set_cookie(&self, name: &str, token: &str, lifetime: Delay) -> String {
        let age = if token.is_empty() {
            0
        } else {
            lifetime.as_secs()
        };
        let tls = if self.secure { "; Secure" } else { "" };
        format!("{name}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{tls}")
    }
    fn read(&self, headers: &HeaderMap) -> Option<Fingerprint> {
        Self::read_named(self.name(), headers)
    }
    fn read_named(name: &str, headers: &HeaderMap) -> Option<Fingerprint> {
        let mut values = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|s| s.split(';'))
            .filter_map(|entry| entry.trim().split_once('='))
            .filter(|(key, _)| *key == name)
            .map(|(_, v)| v);
        let value = values.next()?;
        if values.next().is_some() || value.len() != 43 {
            return None;
        }
        Some(fingerprint(value.as_bytes()))
    }
}

struct Session {
    actor: Actor,
    id: Fingerprint,
    origin: String,
    expires: Instant,
}
#[derive(Default)]
struct Tokens {
    active: VecDeque<Session>,
    failed: VecDeque<Instant>,
}
impl Tokens {
    fn lookup(
        &mut self,
        origin: &Origin,
        id: Option<Fingerprint>,
        now: Instant,
    ) -> Option<(Actor, Delay)> {
        self.active.retain(|entry| entry.expires > now);
        let id = id?;
        self.active
            .iter()
            .find(|s| s.id == id && s.origin == origin.base)
            .map(|s| (s.actor.clone(), s.expires.duration_since(now)))
    }
    fn remaining(
        &mut self,
        origin: &Origin,
        id: Option<Fingerprint>,
        now: Instant,
    ) -> Option<Delay> {
        self.lookup(origin, id, now).map(|(_, left)| left)
    }
    fn revoke(&mut self, origin: &Origin, id: Option<Fingerprint>) {
        self.active
            .retain(|s| Some(s.id) != id || s.origin != origin.base);
    }
    fn issue(
        &mut self,
        origin: &Origin,
        old: Option<Fingerprint>,
        now: Instant,
        actor: Actor,
        lifetime: Delay,
    ) -> Result<String> {
        let token = random()?;
        self.revoke(origin, old);
        self.active.retain(|s| s.expires > now);
        if self.active.len() >= MAX_SESSIONS {
            self.active.pop_front();
        }
        self.active.push_back(Session {
            actor,
            id: fingerprint(token.as_bytes()),
            origin: origin.base.clone(),
            expires: now + lifetime,
        });
        Ok(token)
    }
    fn retry_after(&mut self, now: Instant) -> Option<u64> {
        self.failed.retain(|t| now.duration_since(*t) < COOLDOWN);
        if self.failed.len() < LIMIT {
            return None;
        }
        let wait = COOLDOWN.saturating_sub(now.duration_since(self.failed[0]));
        Some(wait.as_secs() + u64::from(wait.subsec_nanos() > 0))
    }
}

pub(super) struct Auth {
    local: Option<(String, Fingerprint)>,
    github: Option<github::GitHub>,
    origins: BTreeMap<String, Origin>,
    tokens: Mutex<Tokens>,
    pairs: Mutex<pairing::Pairs>,
    devices: devices::Registry,
}

impl Auth {
    pub(super) fn new(
        user: &str,
        password: &str,
        port: u16,
        extra: &[String],
    ) -> Result<Arc<Self>> {
        ensure!(
            collect::segment(user)
                && (32..=256).contains(&password.len())
                && password.bytes().all(|b| b.is_ascii_graphic()),
            "use a simple login and 32–256 random printable ASCII characters"
        );
        Self::build(
            Some((user.to_string(), login_key(user, password))),
            None,
            port,
            extra,
        )
    }
    pub(super) fn github(path: &Path, port: u16, extra: &[String]) -> Result<Arc<Self>> {
        let provider = github::GitHub::new(path)?;
        Self::build(None, Some(provider), port, extra)
    }
    fn build(
        local: Option<(String, Fingerprint)>,
        github: Option<github::GitHub>,
        port: u16,
        extra: &[String],
    ) -> Result<Arc<Self>> {
        let mut origins = BTreeMap::new();
        for raw in [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ]
        .iter()
        .chain(extra)
        {
            let (authority, origin) = Origin::parse(raw)?;
            if let Some(other) = origins.insert(authority, origin.clone()) {
                ensure!(other.base == origin.base, "conflicting origin schemes");
            }
        }
        if let Some(g) = &github {
            ensure!(
                origins.values().any(|o| o.base == g.base && o.secure),
                "register the GitHub callback HTTPS origin with --origin"
            );
        }
        let realm = if let Some(gh) = &github {
            gh.device_realm()?
        } else {
            let (_, key) = local.as_ref().context("missing authentication provider")?;
            fingerprint(key)
        };
        Ok(Arc::new(Self {
            devices: devices::Registry::new(realm),
            local,
            github,
            origins,
            tokens: Mutex::default(),
            pairs: Mutex::default(),
        }))
    }
    pub(super) fn device_store(&mut self, path: Option<&Path>, days: u16) -> Result<()> {
        self.devices.open(path, days)
    }
    pub(super) fn org_ids(&self) -> Option<&BTreeMap<String, u64>> {
        self.github.as_ref().map(|gh| gh.org_ids())
    }
    fn lifetime(&self) -> Delay {
        if self.github.is_some() {
            Delay::from_secs(3600)
        } else {
            LIFETIME
        }
    }
    async fn issue(
        &self,
        origin: &Origin,
        headers: &HeaderMap,
        actor: Actor,
        lifetime: Delay,
    ) -> Result<String> {
        let token = self.tokens.lock().await.issue(
            origin,
            origin.read(headers),
            Instant::now(),
            actor,
            lifetime,
        )?;
        Ok(origin.set_cookie(origin.name(), &token, lifetime))
    }
    fn origin(&self, req: &Request) -> Option<Origin> {
        let headers = req.headers();
        if headers.get_all(header::HOST).iter().count() != 1 {
            return None;
        }
        let host = headers
            .get(header::HOST)?
            .to_str()
            .ok()?
            .to_ascii_lowercase();
        let origin = self.origins.get(&host)?;
        if req.method() != Method::GET
            && req.method() != Method::HEAD
            && (headers.get_all(header::ORIGIN).iter().count() != 1
                || headers.get(header::ORIGIN)?.as_bytes() != origin.base.as_bytes())
        {
            return None;
        }
        Some(origin.clone())
    }
}

async fn guard(State(auth): State<Arc<Auth>>, mut req: Request, next: Next) -> Response {
    let callback = req.uri().path().starts_with("/auth/github/");
    // Only these embedded, versioned files are independent of the viewer.
    // HTML, board responses, redirects and errors must never be stored.
    let static_asset = req.method() == Method::GET
        && req.uri().query() == Some(concat!("v=", env!("CARGO_PKG_VERSION")))
        && matches!(
            req.uri().path(),
            "/app.css"
                | "/session.js"
                | "/app.js"
                | "/plans.css"
                | "/plans.js"
                | "/board.css"
                | "/board.js"
        );
    let mut response = if let Some(origin) = auth.origin(&req) {
        req.extensions_mut().insert(origin);
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, "Unrecognized request origin").into_response()
    };
    let cache = if static_asset && response.status() == StatusCode::OK {
        "private, max-age=86400, immutable"
    } else {
        "no-store"
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(concat!(
            "default-src 'none'; style-src 'self'; script-src 'self'; ",
            "img-src 'self'; connect-src 'self'; object-src 'none'; ",
            "frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        )),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static(if callback {
            "no-referrer"
        } else {
            "same-origin"
        }),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

fn error(status: StatusCode, code: &str) -> Response {
    (status, Json(serde_json::json!({"error":code}))).into_response()
}

async fn require_session(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    mut req: Request,
    next: Next,
) -> Response {
    let allow_device = matches!(
        req.uri().path(),
        "/api/workspace" | "/api/board" | "/api/report" | "/api/last-good" | "/report.md"
    );
    let remaining = match auth.access(&origin, req.headers(), allow_device).await {
        Ok(value) => value,
        Err(e) => return e,
    };
    if let Some(devices::Access { actor, left, .. }) = remaining {
        let mut binding = None;
        if matches!(req.uri().path(), "/plans" | "/board") {
            // A denied selector gets the board switcher only. Never substitute
            // another board's data, even when project IDs happen to match.
            let selected =
                spaces::select(&actor, auth.org_ids(), req.uri(), req.headers(), false).ok();
            req.extensions_mut().insert(PageAccess {
                info: session_info(&actor, left, &auth),
                selected,
            });
        }
        if matches!(req.uri().path(), "/api/board" | "/api/workspace") {
            let selected = match spaces::select(
                &actor,
                auth.org_ids(),
                req.uri(),
                req.headers(),
                req.method() == Method::POST,
            ) {
                Ok(item) => item,
                Err((code, reason)) => return error(code, reason),
            };
            binding = Some(selected.binding);
            req.extensions_mut().insert(selected.space);
        }
        req.extensions_mut().insert(actor);
        let mut response = next.run(req).await;
        if let Some(binding) = binding {
            response.headers_mut().insert(
                spaces::HEADER,
                HeaderValue::from_str(&binding).expect("numeric board identifier"),
            );
        }
        response
    } else if matches!(req.uri().path(), "/" | "/plans" | "/board" | "/cli") {
        let target = match req.uri().path() {
            "/plans" => "/login?view=plans",
            "/board" => "/login?view=board",
            "/cli" => "/login?view=cli",
            _ => "/login",
        };
        if matches!(req.uri().path(), "/plans" | "/board") {
            if let Some(key) = spaces::login_query(req.uri(), auth.org_ids()) {
                return Redirect::to(&format!("{target}&space={key}")).into_response();
            }
        }
        Redirect::to(target).into_response()
    } else {
        error(StatusCode::UNAUTHORIZED, "sign_in_required")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    username: String,
    password: String,
}
async fn login(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
    Json(input): Json<Login>,
) -> Response {
    let Some((username, key)) = &auth.local else {
        return error(StatusCode::FORBIDDEN, "github_required");
    };
    let mut store = auth.tokens.lock().await;
    let now = Instant::now();
    if let Some(seconds) = store.retry_after(now) {
        let mut res = error(StatusCode::TOO_MANY_REQUESTS, "try_later");
        res.headers_mut()
            .insert(header::RETRY_AFTER, seconds.into());
        return res;
    }
    let provided = login_key(&input.username, &input.password);
    if !bool::from(key.ct_eq(&provided)) {
        store.failed.push_back(now);
        return error(StatusCode::UNAUTHORIZED, "invalid_credentials");
    }
    store.failed.clear();
    drop(store);
    match auth
        .issue(&origin, &headers, Actor::local(username), auth.lifetime())
        .await
    {
        Ok(cookie) => (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response(),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "session_unavailable"),
    }
}
async fn logout(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
) -> Response {
    if auth
        .devices
        .sign_out(&origin, origin.read(&headers))
        .await
        .is_err()
    {
        return error(StatusCode::SERVICE_UNAVAILABLE, "device_store_unavailable");
    }
    auth.tokens
        .lock()
        .await
        .revoke(&origin, origin.read(&headers));
    (
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            origin.set_cookie(origin.name(), "", Delay::ZERO),
        )],
    )
        .into_response()
}
#[derive(Clone)]
pub(super) struct PageAccess {
    pub info: serde_json::Value,
    pub selected: Option<spaces::Choice>,
}

fn session_info(actor: &Actor, left: Delay, auth: &Auth) -> serde_json::Value {
    serde_json::json!({
        "username": actor.username, "github_id": actor.github_id,
        "organizations": actor.organizations, "cli": actor.cli,
        "expires_in": left.as_secs(), "spaces": spaces::available(actor, auth.org_ids())
    })
}
async fn current(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
) -> Response {
    match auth.access(&origin, &headers, true).await {
        Ok(Some(devices::Access {
            actor,
            left,
            device,
        })) => {
            let mut info = session_info(&actor, left, &auth);
            if let Some(d) = device {
                info["device"] = d;
            }
            Json(info).into_response()
        }
        Ok(None) => error(StatusCode::UNAUTHORIZED, "sign_in_required"),
        Err(e) => e,
    }
}
#[derive(Deserialize)]
struct PageQuery {
    view: Option<String>,
    space: Option<String>,
}
fn destination(view: &str, selector: &str, auth: &Auth) -> String {
    let base = match view {
        "plans" => "/plans",
        "board" => "/board",
        "cli" => return "/cli".into(),
        _ => return "/".into(),
    };
    match spaces::login_key(selector, auth.org_ids()) {
        Some(key) => format!("{base}?space={key}"),
        None => base.to_owned(),
    }
}
async fn page(
    axum::extract::Query(query): axum::extract::Query<PageQuery>,
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
) -> Response {
    if auth
        .tokens
        .lock()
        .await
        .remaining(&origin, origin.read(&headers), Instant::now())
        .is_some()
    {
        Redirect::to(&destination(
            query.view.as_deref().unwrap_or_default(),
            query.space.as_deref().unwrap_or_default(),
            &auth,
        ))
        .into_response()
    } else if auth.github.is_some() {
        Html(include_str!("../../assets/github.html")).into_response()
    } else {
        Html(include_str!("../../assets/login.html")).into_response()
    }
}

pub(super) fn routes(protected: Router, auth: Arc<Auth>) -> Router {
    let public = Router::new()
        .route("/login", get(page))
        .route(
            "/login.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../../assets/login.css"),
                )
            }),
        )
        .route(
            "/login.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../../assets/login.js"),
                )
            }),
        )
        .route(
            "/artwork.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../../assets/artwork.svg"),
                )
            }),
        )
        .route("/auth/github/start", post(github::start))
        .route("/auth/github/callback", get(github::callback))
        .route("/auth/github/complete", get(github::complete))
        .route("/api/auth/config", get(github::config))
        .route(
            "/github.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../../assets/github.js"),
                )
            }),
        )
        .route("/api/cli/start", post(pairing::start))
        .route("/api/cli/finish", post(pairing::finish))
        .route("/api/cli/approve", post(pairing::approve))
        .route("/api/cli/preview", post(pairing::preview))
        .route("/api/cli/devices", get(devices::list))
        .route("/api/cli/revoke", post(devices::revoke))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/session", get(current))
        .layer(DefaultBodyLimit::max(2048))
        .with_state(auth.clone());
    protected
        .route_layer(middleware::from_fn_with_state(
            auth.clone(),
            require_session,
        ))
        .merge(public)
        .layer(middleware::from_fn_with_state(auth, guard))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_expiry_is_absolute_and_origin_specific() {
        let mut store = Tokens::default();
        let (_, origin) = Origin::parse("http://127.0.0.1:9843").unwrap();
        let (_, other) = Origin::parse("http://localhost:9843").unwrap();
        let start = Instant::now();
        let token = store
            .issue(&origin, None, start, Actor::local("demo"), LIFETIME)
            .unwrap();
        let id = Some(fingerprint(token.as_bytes()));
        assert_eq!(store.remaining(&other, id, start), None);
        assert_eq!(store.remaining(&origin, id, start), Some(LIFETIME));
        let end = start + LIFETIME;
        let second = Delay::from_secs(1);
        assert_eq!(store.remaining(&origin, id, end - second), Some(second));
        assert_eq!(store.remaining(&origin, id, end), None);
        assert!(store.active.is_empty());
    }

    #[test]
    fn session_limit_drops_the_oldest_entry() {
        let mut store = Tokens::default();
        let (_, origin) = Origin::parse("http://localhost:9843").unwrap();
        let now = Instant::now();
        let first = store
            .issue(&origin, None, now, Actor::local("demo"), LIFETIME)
            .unwrap();
        for _ in 0..MAX_SESSIONS {
            store
                .issue(&origin, None, now, Actor::local("demo"), LIFETIME)
                .unwrap();
        }
        assert_eq!(store.active.len(), MAX_SESSIONS);
        assert_eq!(
            store.remaining(&origin, Some(fingerprint(first.as_bytes())), now),
            None
        );
    }

    #[test]
    fn login_cooldown_ends_without_another_attempt() {
        let mut store = Tokens::default();
        let start = Instant::now();
        for _ in 0..LIMIT {
            store.failed.push_back(start);
        }
        assert_eq!(store.retry_after(start), Some(COOLDOWN.as_secs()));
        assert_eq!(
            store.retry_after(start + COOLDOWN - Delay::from_millis(100)),
            Some(1)
        );
        assert_eq!(store.retry_after(start + COOLDOWN), None);
        assert!(store.failed.is_empty());
    }
}
