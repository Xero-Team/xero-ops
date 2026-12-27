//! A read-only collector and a separate, authenticated planning workspace.
use super::*;
use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
mod planning;
mod session;
mod spaces;
use std::{path::Path, sync::Arc, time::Duration as Delay};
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
    #[arg(
        long,
        conflicts_with = "github_config",
        required_unless_present = "github_config"
    )]
    password_file: Option<PathBuf>,
    /// GitHub App sign-in only. This disables local password login.
    #[arg(long, conflicts_with = "password_file")]
    github_config: Option<PathBuf>,
    /// Durable planning data. Defaults to data/workspace.json, or memory in demo mode.
    #[arg(long)]
    workspace: Option<PathBuf>,
    /// Maximum lifetime of remembered terminals, in days. Use 0 to disable.
    #[arg(long,default_value_t=30,value_parser=clap::value_parser!(u16).range(0..=90))]
    device_days: u16,
    /// Optional, dated same-repository GitHub closing-link evidence
    #[arg(long)]
    link_evidence: Option<PathBuf>,
    /// Do not collect public GitHub issues and PRs
    #[arg(long)]
    no_board_sync: bool,
    /// Additional trusted browser origin. Repeat for multiple addresses.
    #[arg(long = "origin", value_name = "URL")]
    origins: Vec<String>,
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
    feed: relations::Feed,
    current: Option<report::Report>,
    previous: Option<report::Report>,
    github_at: Option<Time>,
    error: bool,
}
type Shared = Arc<RwLock<Views>>;

async fn json_view(
    State(s): State<Shared>,
    Extension(actor): Extension<session::Actor>,
) -> Response {
    let d = s.read().await;
    match &d.current {
        Some(view) => Json(
            serde_json::json!({"report":spaces::report_for(&actor,view),"github_at":d.github_at,
            "last_good":d.previous.as_ref().map(|x|x.as_of),"refresh_failed":d.error}),
        )
        .into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"waiting":true,"refresh_failed":d.error})),
        )
            .into_response(),
    }
}
async fn last_good(
    State(s): State<Shared>,
    Extension(actor): Extension<session::Actor>,
) -> Response {
    let d = s.read().await;
    if let Some(view) = &d.previous {
        Json(spaces::report_for(&actor, view)).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}
async fn markdown(
    State(s): State<Shared>,
    Extension(actor): Extension<session::Actor>,
) -> Response {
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
            format!(
                "{note}{github}{}",
                spaces::report_for(&actor, view).markdown()
            ),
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

fn versioned(html: &str) -> String {
    html.replace("{{version}}", env!("CARGO_PKG_VERSION"))
}

fn routes(s: Shared, auth: Arc<session::Auth>, plans: planning::Plans) -> Router {
    let protected = Router::new()
        .route(
            "/",
            get(|| async { Html(versioned(include_str!("../assets/index.html"))) }),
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
        .route(
            "/session.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../assets/session.js"),
                )
            }),
        )
        .route("/api/report", get(json_view))
        .route("/api/last-good", get(last_good))
        .route("/report.md", get(markdown))
        .route("/health", get(readiness))
        .with_state(s.clone());
    session::routes(protected.merge(planning::routes(plans, s)), auth)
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

fn private_file(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && meta.len() <= 1024,
        "expected a small regular secret file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "secret file must be owner-only"
        );
    }
    Ok(fs::read_to_string(path)?.trim_end().to_owned())
}

pub async fn serve(opts: Options) -> Result<()> {
    let listener =
        tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, opts.port)).await?;
    let port = listener.local_addr()?.port();
    let mut auth = match (&opts.password_file, &opts.github_config) {
        (Some(p), None) => session::Auth::new(&opts.user, &private_file(p)?, port, &opts.origins)?,
        (None, Some(p)) => session::Auth::github(p, port, &opts.origins)?,
        _ => anyhow::bail!("choose exactly one authentication provider"),
    };
    let views = Shared::default();
    let (p, offline) = if opts.demo {
        let (p, s) = demo()?;
        (p, Some(s))
    } else {
        (policy(&opts.config)?, None)
    };
    let initial = plan::Workspace::new(p.project.iter().map(|r| r.name.as_str()));
    let initial = if opts.demo {
        initial.example(Utc::now().date_naive())?
    } else {
        initial
    };
    let path = opts
        .workspace
        .clone()
        .or_else(|| (!opts.demo).then(|| PathBuf::from("data/workspace.json")));
    if let Some(file) = &path {
        ensure!(
            file != &opts.cache && file != &opts.config,
            "choose separate files for planning, configuration and CI cache"
        );
    }
    let plans = Arc::new(RwLock::new(plan::Store::open(
        path.clone(),
        initial,
        auth.org_ids(),
    )?));
    Arc::get_mut(&mut auth)
        .context("auth already in use")?
        .device_store(path.as_deref(), opts.device_days)?;
    if offline.is_some() {
        views.write().await.feed = relations::Feed::demo();
    } else if !opts.no_board_sync {
        let mut repos = Vec::new();
        for pr in &p.project {
            if collect::repo_name(&pr.name) && !repos.contains(&pr.name) {
                repos.push(pr.name.clone());
            }
        }
        if let Some(path) = &opts.link_evidence {
            views.write().await.feed.evidence = relations::Evidence::read(path)?;
        }
        tokio::spawn(planning::refresh(
            views.clone(),
            plans.clone(),
            repos,
            opts.interval.max(1800),
            opts.link_evidence.clone(),
            relations::fetch::client()?,
        ));
    }
    if let Some(s) = offline {
        views.write().await.current = Some(report::Report::new(&p, &s, true));
    } else {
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
    axum::serve(listener, routes(views, auth, plans))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
