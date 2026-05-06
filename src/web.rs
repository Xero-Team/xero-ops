//! Authenticated, read-only views of a single background collector.
use super::*;
use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::get,
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{path::Path, sync::Arc, time::Duration as Delay};
use subtle::ConstantTimeEq;
use tokio::sync::RwLock;

#[derive(clap::Args)]
pub struct Options {
    #[arg(short, long, default_value = "examples/projects.toml")]
    config: PathBuf,
    #[arg(long)]
    receipts: Option<PathBuf>,
    #[arg(long, default_value_t = 9843)]
    port: u16,
    #[arg(long, default_value = "ops")]
    user: String,
    /// A single randomly generated password, at least 32 ASCII characters
    #[arg(long)]
    password_file: PathBuf,
    /// GitHub polling interval in seconds
    #[arg(long,default_value_t=1800,value_parser=clap::value_parser!(u64).range(300..=86400))]
    interval: u64,
    #[arg(long, default_value = "data/last.json")]
    cache: PathBuf,
    /// Show the bundled offline example, without making requests
    #[arg(long)]
    demo: bool,
}
#[derive(Clone, Default)]
struct Views {
    current: Option<report::Report>,
    previous: Option<report::Report>,
    github_at: Option<Time>,
    error: bool,
}
type Shared = Arc<RwLock<Views>>;
fn credentials(user: &str, secret: &str) -> Result<Arc<String>> {
    ensure!(
        collect::segment(user)
            && (32..=256).contains(&secret.len())
            && secret.bytes().all(|b| b.is_ascii_graphic()),
        "use a simple login and 32–256 random printable ASCII characters"
    );
    Ok(Arc::new(format!(
        "Basic {}",
        STANDARD.encode(format!("{user}:{secret}"))
    )))
}
async fn auth(State(expected): State<Arc<String>>, req: Request, next: Next) -> Response {
    let provided = req
        .headers()
        .get(header::AUTHORIZATION)
        .map_or(&[][..], HeaderValue::as_bytes);
    let mut response = if bool::from(provided.ct_eq(expected.as_bytes())) {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(
                header::WWW_AUTHENTICATE,
                "Basic realm=\"Xero Ops\", charset=\"UTF-8\"",
            )],
            "Authentication required",
        )
            .into_response()
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static("default-src 'none'; style-src 'self'; script-src 'self'; img-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

async fn json_view(State(s): State<Shared>) -> Response {
    let d = s.read().await;
    match &d.current {
        Some(view) => Json(serde_json::json!({"report":view,"github_at":d.github_at,
            "last_good":d.previous.as_ref().map(|x|x.as_of),"refresh_failed":d.error}))
        .into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"waiting":true,"refresh_failed":d.error})),
        )
            .into_response(),
    }
}
async fn last_good(State(s): State<Shared>) -> Response {
    let d = s.read().await;
    if let Some(view) = &d.previous {
        Json(view).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}
async fn markdown(State(s): State<Shared>) -> Response {
    let d = s.read().await;
    if let Some(view) = &d.current {
        let note = if d.error {
            "**The latest collection was incomplete. Check the observation times.**\n\n"
        } else {
            ""
        };
        let github = d
            .github_at
            .map(|t| format!("GitHub snapshot · {t}\n\n"))
            .unwrap_or_default();
        (
            [
                (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"xero-ops.md\"",
                ),
            ],
            format!("{note}{github}{}", view.markdown()),
        )
            .into_response()
    } else {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    }
}
async fn readiness(State(s): State<Shared>) -> Response {
    let d = s.read().await;
    if d.current.is_some() && !d.error {
        Json(serde_json::json!({"status":"ok"})).into_response()
    } else {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    }
}

fn routes(s: Shared, token: Arc<String>) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../assets/index.html")) }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../assets/app.css"),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../assets/app.js"),
                )
            }),
        )
        .route("/api/report", get(json_view))
        .route("/api/last-good", get(last_good))
        .route("/report.md", get(markdown))
        .route("/health", get(readiness))
        .with_state(s)
        .layer(middleware::from_fn_with_state(token, auth))
}

fn save(path: &Path, view: &report::Report) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?
    }
    let tmp = path.with_extension("json.tmp");
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let f = opts.open(&tmp)?;
    serde_json::to_writer(&f, view)?;
    f.sync_all()?;
    fs::rename(tmp, path)?;
    Ok(())
}

async fn poll(opts: Options, p: Policy, mut collector: collect::Collector, views: Shared) {
    let mut snapshot = None;
    let mut last = None;
    let mut last_fetch = None;
    loop {
        if last_fetch
            .is_none_or(|t: std::time::Instant| t.elapsed() >= Delay::from_secs(opts.interval))
        {
            last_fetch = Some(std::time::Instant::now());
            match tokio::time::timeout(Delay::from_secs(180), collector.fetch(&p)).await {
                Ok(s) => {
                    last = Some(s.as_of);
                    snapshot = Some(s);
                }
                Err(_) => {
                    views.write().await.error = true;
                    last_fetch = None;
                    tokio::time::sleep(Delay::from_secs(300)).await;
                    continue;
                }
            }
        }
        let s = snapshot.as_mut().expect("initial collection");
        let update = services::update(&collector, &p, s, opts.receipts.as_deref()).await;
        if update.is_err() || validate(&p, s).is_err() {
            eprintln!("Invalid service records. Retaining the previous snapshot.");
            views.write().await.error = true;
        } else {
            let view = report::Report::new(&p, s, false);
            let mut complete = s.errors.is_empty();
            if complete && save(&opts.cache, &view).is_err() {
                complete = false;
                eprintln!("Snapshot persistence failed.");
            }
            let mut d = views.write().await;
            d.github_at = last;
            d.error = !complete;
            if complete {
                d.previous = Some(view.clone())
            }
            d.current = Some(view);
        }
        let until_next =
            Delay::from_secs(opts.interval).saturating_sub(last_fetch.unwrap().elapsed());
        tokio::time::sleep(until_next.min(Delay::from_secs(120))).await;
    }
}

pub async fn serve(opts: Options) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            fs::metadata(&opts.password_file)?.permissions().mode() & 0o077 == 0,
            "password file must be owner-only"
        );
    }
    let token = credentials(
        &opts.user,
        fs::read_to_string(&opts.password_file)?.trim_end(),
    )?;
    let listener =
        tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, opts.port)).await?;
    let views = Shared::default();
    if opts.demo {
        let (p, s) = demo()?;
        views.write().await.current = Some(report::Report::new(&p, &s, true));
    } else {
        let p = policy(&opts.config)?;
        if let Ok(bytes) = fs::read(&opts.cache) {
            if let Ok(old) = serde_json::from_slice::<report::Report>(&bytes) {
                if !old.demo
                    && old
                        .projects
                        .iter()
                        .map(|x| &x.name)
                        .eq(p.project.iter().map(|x| &x.name))
                {
                    views.write().await.previous = Some(old);
                }
            }
        }
        tokio::spawn(poll(opts, p, collect::Collector::new()?, views.clone()));
    }
    eprintln!("Xero Ops listening at {}", listener.local_addr()?);
    axum::serve(listener, routes(views, token))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;
    #[tokio::test]
    async fn all_endpoints_require_auth() {
        let key = credentials("demo", &"a".repeat(44)).unwrap();
        let app = routes(Shared::default(), key.clone());
        for path in [
            "/",
            "/app.css",
            "/app.js",
            "/health",
            "/api/report",
            "/api/last-good",
            "/report.md",
        ] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), 401);
            assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
        }
        let req = Request::builder()
            .uri("/")
            .header(header::AUTHORIZATION, key.as_str())
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.oneshot(req).await.unwrap().status(), 200);
    }
    #[test]
    fn short_or_ambiguous_credentials_are_rejected() {
        assert!(credentials("alice", "short").is_err());
        assert!(credentials("a:b", &"z".repeat(48)).is_err());
    }
}
