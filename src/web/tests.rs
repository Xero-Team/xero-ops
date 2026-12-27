use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{request::Builder, Request},
};
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:9843";
const LOCAL: &str = "http://127.0.0.1:9843";
const TLS: &str = "https://ops.example.test";
const PROTECTED: &[&str] = &[
    "/session.js",
    "/api/board",
    "/board.js",
    "/board.css",
    "/app.css",
    "/app.js",
    "/api/workspace",
    "/plans.js",
    "/plans.css",
    "/cli.js",
    "/health",
    "/api/report",
    "/api/last-good",
    "/report.md",
    "/api/session",
];

fn dashboard() -> Router {
    let auth = session::Auth::new("demo", &"a".repeat(44), 9843, &[TLS.to_owned()]).unwrap();
    let (policy, records) = demo().unwrap();
    let view = report::Report::new(&policy, &records, true);
    let views = Views {
        current: Some(view.clone()),
        previous: Some(view),
        ..Default::default()
    };
    routes(
        Arc::new(RwLock::new(views)),
        auth,
        Arc::new(RwLock::new(
            plan::Store::open(
                None,
                plan::Workspace::new(["Zero-kernel/Nilix", "Xero-Team/zpdf"]),
                None,
            )
            .unwrap(),
        )),
    )
}

fn get_page(path: &str) -> Builder {
    Request::get(path).header(header::HOST, HOST)
}
fn post_to(path: &str, base: &str) -> Builder {
    Request::post(path)
        .header(header::HOST, base.split_once("://").unwrap().1)
        .header(header::ORIGIN, base)
        .header(header::CONTENT_TYPE, "application/json")
}
fn credentials() -> String {
    serde_json::json!({"username":"demo","password":"a".repeat(44)}).to_string()
}
async fn request(app: &Router, req: Builder, body: impl Into<Body>) -> Response {
    let res = app
        .clone()
        .oneshot(req.body(body.into()).unwrap())
        .await
        .unwrap();
    assert!(!res.headers().contains_key(header::WWW_AUTHENTICATE));
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    res
}
async fn text(res: Response) -> String {
    String::from_utf8(to_bytes(res.into_body(), 1_000_000).await.unwrap().to_vec()).unwrap()
}
async fn sign_in(app: &Router, builder: Builder) -> String {
    let res = request(app, builder, credentials()).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let raw = res.headers()[header::SET_COOKIE].to_str().unwrap();
    for flag in ["Path=/", "HttpOnly", "SameSite=Lax", "Max-Age=43200"] {
        assert!(raw.split("; ").any(|s| s == flag));
    }
    assert!(!raw.contains("Domain="));
    raw.to_owned()
}
fn cookie(raw: &str) -> &str {
    raw.split_once(';').unwrap().0
}

#[tokio::test]
async fn only_the_form_and_its_assets_are_public() {
    let app = dashboard();
    let res = request(&app, get_page("/"), "").await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(res.headers()[header::LOCATION], "/login");
    let form = request(&app, get_page("/login"), "").await;
    assert_eq!(form.status(), StatusCode::OK);
    assert!(form.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .contains("frame-ancestors 'none'"));
    let content = text(form).await;
    assert!(content.contains("autocomplete=\"current-password\""));
    assert!(!content.contains("Nilix") && !content.contains("zpdf"));
    for path in ["/login.css", "/login.js", "/artwork.svg"] {
        assert_eq!(request(&app, get_page(path), "").await.status(), 200);
    }
    for path in PROTECTED {
        let res = request(&app, get_page(path), "").await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(text(res).await, r#"{"error":"sign_in_required"}"#);
    }
}

#[tokio::test]
async fn form_login_loads_dashboard_and_logout_revokes_the_session() {
    let app = dashboard();
    let raw = sign_in(&app, post_to("/api/login", LOCAL)).await;
    assert!(raw.starts_with("xero_ops_session=") && !raw.contains("; Secure"));
    let session = cookie(&raw);
    let signed = |path: &str| get_page(path).header(header::COOKIE, session);
    let redirect = request(&app, signed("/login"), "").await;
    assert_eq!(redirect.status(), StatusCode::SEE_OTHER);
    assert_eq!(redirect.headers()[header::LOCATION], "/");
    for path in PROTECTED.iter().copied().chain(["/"]) {
        let res = request(&app, signed(path), "").await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let body = text(res).await;
        assert!(!body.contains(session.split_once('=').unwrap().1));
        if path == "/api/session" {
            let info: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(info["username"], "demo");
            assert!((43190..=43200).contains(&info["expires_in"].as_u64().unwrap()));
        }
        if path == "/api/report" || path == "/report.md" {
            assert!(body.contains("Zero-kernel/Nilix") && body.contains("Xero-Team/zpdf"));
        }
    }
    let logout = post_to("/api/logout", LOCAL).header(header::COOKIE, session);
    let res = request(&app, logout, "").await;
    assert_eq!(res.status(), 204);
    assert!(res.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .contains("Max-Age=0"));
    for path in PROTECTED {
        assert_eq!(request(&app, signed(path), "").await.status(), 401);
    }
    assert_eq!(
        request(&app, post_to("/api/logout", LOCAL), "")
            .await
            .status(),
        204
    );
}

#[tokio::test]
async fn separate_devices_can_sign_in_and_rotate_independently() {
    let app = dashboard();
    let one = sign_in(&app, post_to("/api/login", LOCAL)).await;
    let two = sign_in(&app, post_to("/api/login", LOCAL)).await;
    let new_one = sign_in(
        &app,
        post_to("/api/login", LOCAL).header(header::COOKIE, cookie(&one)),
    )
    .await;
    assert_ne!(one, two);
    assert_ne!(one, new_one);
    for (raw, expected) in [(&one, 401), (&two, 200), (&new_one, 200)] {
        let req = get_page("/api/session").header(header::COOKIE, cookie(raw));
        assert_eq!(request(&app, req, "").await.status(), expected);
    }
}

#[tokio::test]
async fn http_and_https_have_explicit_separate_origins() {
    let app = dashboard();
    let raw = sign_in(&app, post_to("/api/login", TLS)).await;
    assert!(raw.starts_with("__Host-xero_ops=") && raw.contains("; Secure"));
    let req = Request::get("/api/session")
        .header(header::HOST, "ops.example.test")
        .header(header::COOKIE, cookie(&raw));
    assert_eq!(request(&app, req, "").await.status(), 200);
    let req = get_page("/api/session").header(header::COOKIE, cookie(&raw));
    assert_eq!(request(&app, req, "").await.status(), 401);

    let req = Request::get("/login").header(header::HOST, "other.example.test");
    assert_eq!(request(&app, req, "").await.status(), 403);
    for path in ["/api/login", "/api/logout"] {
        for origin in [None, Some(TLS)] {
            let mut req = Request::post(path)
                .header(header::HOST, HOST)
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(base) = origin {
                req = req.header(header::ORIGIN, base);
            }
            assert_eq!(request(&app, req, credentials()).await.status(), 403);
        }
    }
}

#[tokio::test]
async fn invalid_login_is_generic_and_throttled() {
    let app = dashboard();
    for i in 0..5 {
        let body =
            serde_json::json!({"username":if i%2==0 {"demo"} else {"unknown"},"password":"wrong"});
        let res = request(&app, post_to("/api/login", LOCAL), body.to_string()).await;
        assert_eq!(res.status(), 401);
        assert!(!res.headers().contains_key(header::SET_COOKIE));
        assert_eq!(text(res).await, r#"{"error":"invalid_credentials"}"#);
    }
    let busy = request(&app, post_to("/api/login", LOCAL), credentials()).await;
    assert_eq!(busy.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(busy.headers().contains_key(header::RETRY_AFTER));
    assert!(!busy.headers().contains_key(header::SET_COOKIE));
}
#[tokio::test]
async fn malformed_or_oversize_credentials_do_not_issue_sessions() {
    let app = dashboard();
    for (payload, status) in [("{}".to_string(), 422), ("a".repeat(2049), 413)] {
        let res = request(&app, post_to("/api/login", LOCAL), payload).await;
        assert_eq!(res.status(), status);
        assert!(!res.headers().contains_key(header::SET_COOKIE));
    }
}

#[test]
fn validate_server_credentials_and_origin_settings() {
    let pw = "a".repeat(44);
    assert!(session::Auth::new("alice", "short", 9843, &[]).is_err());
    assert!(session::Auth::new("a:b", &pw, 9843, &[]).is_err());
    for raw in [
        "http://ops.example.test",
        "https://example.test/path",
        "https://example.test?a=1",
        "https://user@example.test",
        "https://localhost:9843",
    ] {
        assert!(session::Auth::new("ops", &pw, 9843, &[raw.to_owned()]).is_err());
    }
    for raw in [
        "http://100.64.0.1:9843",
        "http://127.0.0.1:19843",
        "https://ops.example.test",
    ] {
        assert!(session::Auth::new("ops", &pw, 9843, &[raw.to_owned()]).is_ok());
    }
}

#[tokio::test]
async fn page_targets_and_versioned_workspace_api() {
    let app = dashboard();
    for (path, target) in [
        ("/plans", "/login?view=plans"),
        ("/board", "/login?view=board"),
        ("/cli", "/login?view=cli"),
    ] {
        let res = request(&app, get_page(path), "").await;
        assert_eq!(res.status(), 303);
        assert_eq!(res.headers()[header::LOCATION], target);
    }
    let raw = sign_in(&app, post_to("/api/login", LOCAL)).await;
    let signed = || post_to("/api/workspace", LOCAL).header(header::COOKIE, cookie(&raw));
    let edit = serde_json::json!({"revision":0,"command":{"op":"create_project","fields":{"name":"Feature","summary":"A".repeat(500)}}});
    assert_eq!(
        request(&app, post_to("/api/workspace", LOCAL), edit.to_string())
            .await
            .status(),
        401
    );
    assert_eq!(
        request(&app, signed(), edit.to_string()).await.status(),
        200
    );
    assert_eq!(
        request(&app, signed(), edit.to_string()).await.status(),
        409
    );
    let bad = serde_json::json!({"revision":1,"command":{"op":"create_project","fields":{"name":"Feature"}}});
    assert_eq!(request(&app, signed(), bad.to_string()).await.status(), 422);
    let items=(1..=3).map(|i|serde_json::json!({"title":i.to_string(),"note":"A".repeat(1200),"start":"2027-01-01","end":"2027-01-02"})).collect::<Vec<_>>();
    let import =
        serde_json::json!({"revision":1,"command":{"op":"import","project":1,"items":items}});
    let (a, b) = tokio::join!(
        request(&app, signed(), import.to_string()),
        request(&app, signed(), import.to_string())
    );
    assert!(matches!(
        (a.status().as_u16(), b.status().as_u16()),
        (200, 409) | (409, 200)
    ));
    let response = request(
        &app,
        get_page("/api/workspace").header(header::COOKIE, cookie(&raw)),
        "",
    )
    .await;
    let w: plan::Workspace = serde_json::from_str(&text(response).await).unwrap();
    assert_eq!(w.revision, 2);
    assert_eq!(w.tasks.len(), 3);
    assert_eq!(w.tasks[0].updated_by, "demo");
}
#[tokio::test]
async fn cli_grants_are_bound_to_browser_identity_origin_and_one_exchange() {
    let app = dashboard();
    let secret = serde_json::json!({"secret":"t".repeat(43)}).to_string();
    let start = request(&app, post_to("/api/cli/start", LOCAL), secret.clone()).await;
    let info: serde_json::Value = serde_json::from_str(&text(start).await).unwrap();
    let approve = serde_json::json!({"code":info["code"]}).to_string();
    let poll = || request(&app, post_to("/api/cli/finish", LOCAL), secret.clone());
    assert_eq!(poll().await.status(), 202);
    assert_eq!(
        request(&app, post_to("/api/cli/approve", LOCAL), approve.clone())
            .await
            .status(),
        401
    );
    let raw = sign_in(&app, post_to("/api/login", LOCAL)).await;
    let grant = || {
        request(
            &app,
            post_to("/api/cli/approve", LOCAL).header(header::COOKIE, cookie(&raw)),
            approve.clone(),
        )
    };
    assert_eq!(grant().await.status(), 204);
    assert_eq!(grant().await.status(), 400);
    assert_eq!(
        request(&app, post_to("/api/cli/finish", TLS), secret.clone())
            .await
            .status(),
        410
    );
    let session = poll().await;
    assert_eq!(session.status(), 204);
    let cli = cookie(session.headers()[header::SET_COOKIE].to_str().unwrap());
    let check = request(
        &app,
        get_page("/api/session").header(header::COOKIE, cli),
        "",
    )
    .await;
    let actor: serde_json::Value = serde_json::from_str(&text(check).await).unwrap();
    assert_eq!(actor["cli"], true);
    assert_eq!(actor["username"], "demo");
    assert_eq!(
        request(
            &app,
            post_to("/api/cli/approve", LOCAL).header(header::COOKIE, cli),
            approve.clone()
        )
        .await
        .status(),
        403
    );
    assert_eq!(poll().await.status(), 410);
}
