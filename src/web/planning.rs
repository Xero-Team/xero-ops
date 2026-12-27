//! Protected planning API. An update is accepted only against the revision the editor read.
use super::*;
use crate::plan::{Mutation, Space, Store, Workspace};
use axum::{extract::DefaultBodyLimit, routing::post, Extension};

pub(super) type Plans = Arc<RwLock<Store>>;

async fn snapshot(
    State(plans): State<Plans>,
    Extension(space): Extension<Space>,
) -> Json<Workspace> {
    Json(plans.read().await.read(&space))
}
fn problem(code: StatusCode, reason: &str) -> Response {
    (code, Json(serde_json::json!({"error":reason}))).into_response()
}
async fn mutate(
    State(plans): State<Plans>,
    Extension(actor): Extension<session::Actor>,
    Extension(space): Extension<Space>,
    Json(edit): Json<Mutation>,
) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        let mut db = plans.blocking_write();
        let board = db.read(&space);
        if edit.revision != board.revision {
            return problem(StatusCode::CONFLICT, "revision_conflict");
        }
        let next = match board.edit(edit, &actor.username) {
            Ok(w) => w,
            Err(e) => return problem(StatusCode::UNPROCESSABLE_ENTITY, &e.to_string()),
        };
        if db.commit(&space, next).is_err() {
            return problem(StatusCode::SERVICE_UNAVAILABLE, "could_not_save");
        }
        Json(db.read(&space)).into_response()
    })
    .await;
    result.unwrap_or_else(|_| problem(StatusCode::SERVICE_UNAVAILABLE, "could_not_save"))
}
pub(super) async fn refresh(
    views: Shared,
    plans: Plans,
    configured: Vec<String>,
    interval: u64,
    links: Option<PathBuf>,
    http: reqwest::Client,
) {
    let mut rotation = 0usize;
    loop {
        let mut repos = plans.read().await.repositories();
        repos.sort_by_key(|r| !configured.iter().any(|c| c.eq_ignore_ascii_case(r)));

        views
            .write()
            .await
            .feed
            .samples
            .retain(|key, _| repos.contains(key));
        // Keep two policy repositories warm, then rotate the other slots fairly.
        if repos.len() > 4 {
            let pinned = repos
                .iter()
                .take(2)
                .take_while(|r| configured.iter().any(|c| c.eq_ignore_ascii_case(r)))
                .count();
            let pool = &mut repos[pinned..];
            let n = pool.len();
            pool.rotate_left(rotation % n);
            rotation = (rotation + 4 - pinned) % n;
            repos.truncate(4);
        }
        for repo in repos {
            match relations::fetch::repository(&http, &repo).await {
                Ok(data) => {
                    views.write().await.feed.samples.insert(repo, data);
                }
                Err(_) => {
                    views
                        .write()
                        .await
                        .feed
                        .samples
                        .entry(repo)
                        .or_default()
                        .failed = true;
                }
            }
        }
        if let Some(path) = &links {
            if let Ok(e) = relations::Evidence::read(path) {
                views.write().await.feed.evidence = e;
            }
        }
        tokio::time::sleep(Delay::from_secs(interval)).await;
    }
}

async fn board(
    State((plans, views)): State<(Plans, Shared)>,
    Extension(space): Extension<Space>,
) -> Response {
    let workspace = plans.read().await.read(&space);
    let feed = views.read().await.feed.clone();
    match tokio::task::spawn_blocking(move || {
        Json(relations::Board::build(&workspace, &feed)).into_response()
    })
    .await
    {
        Ok(view) => view,
        Err(_) => problem(StatusCode::SERVICE_UNAVAILABLE, "could_not_read"),
    }
}
pub(super) fn routes(plans: Plans, views: Shared) -> Router {
    Router::new()
        .route("/api/workspace", post(mutate).get(snapshot))
        .route(
            "/plans",
            get(|| async { Html(include_str!("../../assets/plans.html")) }),
        )
        .route(
            "/plans.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../../assets/plans.js"),
                )
            }),
        )
        .route(
            "/plans.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../../assets/plans.css"),
                )
            }),
        )
        .route(
            "/cli",
            get(|| async { Html(include_str!("../../assets/cli.html")) }),
        )
        .route(
            "/cli.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../../assets/cli.js"),
                )
            }),
        )
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(plans.clone())
        .merge(
            Router::new()
                .route("/api/board", get(board))
                .route(
                    "/board",
                    get(|| async { Html(include_str!("../../assets/board.html")) }),
                )
                .route(
                    "/board.js",
                    get(|| async {
                        (
                            [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                            include_str!("../../assets/board.js"),
                        )
                    }),
                )
                .route(
                    "/board.css",
                    get(|| async {
                        (
                            [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                            include_str!("../../assets/board.css"),
                        )
                    }),
                )
                .with_state((plans, views)),
        )
}
