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
    "/app.css",
    "/app.js",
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
    routes(Arc::new(RwLock::new(views)), auth)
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
