//! Browser sessions for one local operator. Session tokens never enter the report cache.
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
const MAX_SESSIONS: usize = 32;
const COOLDOWN: Delay = Delay::from_secs(30);
const LIMIT: usize = 5;

type Fingerprint = [u8; 32];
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
    fn name(&self) -> &'static str {
        if self.secure {
            "__Host-xero_ops"
        } else {
            "xero_ops_session"
        }
    }
    fn cookie(&self, token: &str) -> String {
        let age = if token.is_empty() {
            0
        } else {
            LIFETIME.as_secs()
        };
        let tls = if self.secure { "; Secure" } else { "" };
        format!(
            "{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{tls}",
            self.name()
        )
    }
    fn read(&self, headers: &HeaderMap) -> Option<Fingerprint> {
        let mut values = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|s| s.split(';'))
            .filter_map(|entry| entry.trim().split_once('='))
            .filter(|(key, _)| *key == self.name())
            .map(|(_, v)| v);
        let value = values.next()?;
        if values.next().is_some() || value.len() != 43 {
            return None;
        }
        Some(fingerprint(value.as_bytes()))
    }
}

struct Session {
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
    fn remaining(
        &mut self,
        origin: &Origin,
        id: Option<Fingerprint>,
        now: Instant,
    ) -> Option<Delay> {
        self.active.retain(|entry| entry.expires > now);
        let id = id?;
        self.active
            .iter()
            .find(|s| s.id == id && s.origin == origin.base)
            .map(|s| s.expires.duration_since(now))
    }
    fn revoke(&mut self, origin: &Origin, id: Option<Fingerprint>) {
        self.active
            .retain(|s| Some(s.id) != id || s.origin != origin.base);
    }
    fn issue(&mut self, origin: &Origin, old: Option<Fingerprint>, now: Instant) -> Result<String> {
        let mut bytes = [0u8; 32];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("session unavailable"))?;
        let token = URL_SAFE_NO_PAD.encode(bytes);
        self.revoke(origin, old);
        self.active.retain(|s| s.expires > now);
        if self.active.len() >= MAX_SESSIONS {
            self.active.pop_front();
        }
        self.active.push_back(Session {
            id: fingerprint(token.as_bytes()),
            origin: origin.base.clone(),
            expires: now + LIFETIME,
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
    username: String,
    key: Fingerprint,
    origins: BTreeMap<String, Origin>,
    tokens: Mutex<Tokens>,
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
        Ok(Arc::new(Self {
            username: user.into(),
            key: login_key(user, password),
            origins,
            tokens: Mutex::default(),
        }))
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
    let mut response = if let Some(origin) = auth.origin(&req) {
        req.extensions_mut().insert(origin);
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, "Unrecognized request origin").into_response()
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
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
        HeaderValue::from_static("same-origin"),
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
    req: Request,
    next: Next,
) -> Response {
    let remaining =
        auth.tokens
            .lock()
            .await
            .remaining(&origin, origin.read(req.headers()), Instant::now());
    if remaining.is_some() {
        next.run(req).await
    } else if req.uri().path() == "/" {
        Redirect::to("/login").into_response()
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
    let mut store = auth.tokens.lock().await;
    let now = Instant::now();
    if let Some(seconds) = store.retry_after(now) {
        let mut res = error(StatusCode::TOO_MANY_REQUESTS, "try_later");
        res.headers_mut()
            .insert(header::RETRY_AFTER, seconds.into());
        return res;
    }
    let provided = login_key(&input.username, &input.password);
    if !bool::from(auth.key.ct_eq(&provided)) {
        store.failed.push_back(now);
        return error(StatusCode::UNAUTHORIZED, "invalid_credentials");
    }
    store.failed.clear();
    match store.issue(&origin, origin.read(&headers), now) {
        Ok(token) => (
            StatusCode::NO_CONTENT,
            [(header::SET_COOKIE, origin.cookie(&token))],
        )
            .into_response(),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "session_unavailable"),
    }
}
async fn logout(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
) -> Response {
    auth.tokens
        .lock()
        .await
        .revoke(&origin, origin.read(&headers));
    (
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, origin.cookie(""))],
    )
        .into_response()
}
async fn current(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
) -> Response {
    let remaining =
        auth.tokens
            .lock()
            .await
            .remaining(&origin, origin.read(&headers), Instant::now());
    if let Some(left) = remaining {
        Json(serde_json::json!({"username":auth.username,"expires_in":left.as_secs()}))
            .into_response()
    } else {
        error(StatusCode::UNAUTHORIZED, "sign_in_required")
    }
}
async fn page(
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
        Redirect::to("/").into_response()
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
        let token = store.issue(&origin, None, start).unwrap();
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
        let first = store.issue(&origin, None, now).unwrap();
        for _ in 0..MAX_SESSIONS {
            store.issue(&origin, None, now).unwrap();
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
