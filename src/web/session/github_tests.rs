use super::*;
use axum::{
    body::{to_bytes, Body},
    extract::Form,
    http::request::Builder,
};
use reqwest::Url;
use serde_json::{json, Value};
use tower::ServiceExt;
const SITE: &str = "https://ops.example.test";
const LOCAL: &str = "http://127.0.0.1:9843";

async fn exchange(Form(data): Form<BTreeMap<String, String>>) -> Json<Value> {
    assert_eq!(data["redirect_uri"], format!("{SITE}/auth/github/callback"));
    assert_eq!(data["client_id"], "client");
    assert_eq!(data["code_verifier"].len(), 43);
    assert!(!data.contains_key("scope"));
    Json(json!({"access_token":data["code"]}))
}
async fn memberships(headers: HeaderMap) -> Response {
    let test_case = headers[header::AUTHORIZATION].to_str().unwrap();
    let (state, name, id) = match test_case {
        "Bearer alpha" => ("active", "Alpha", 41),
        "Bearer beta" => ("active", "BETA", 42),
        "Bearer invited" => ("pending", "Alpha", 41),
        "Bearer renamed" => ("active", "Elsewhere", 41),
        "Bearer duplicate" => ("active", "Alpha", 98),
        "Bearer unavailable" => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        _ => return Json(json!([])).into_response(),
    };
    Json(json!([{"state":state,"organization":{"login":name,"id":id}}])).into_response()
}
async fn mock() -> (Router, tokio::task::JoinHandle<()>) {
    let api = Router::new()
        .route("/login/oauth/access_token", post(exchange))
        .route(
            "/user",
            get(|| async { Json(json!({"id":11,"login":"tester"})) }),
        )
        .route("/user/memberships/orgs", get(memberships));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
    let dir = std::env::temp_dir().join(format!("xero-test-{}", random().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    crate::plan::atomic_write(&dir.join("client"), &[b'x'; 40]).unwrap();
    std::fs::write(dir.join("github.toml"),format!("client_id=\"client\"\norigin=\"{SITE}\"\nclient_secret_file=\"client\"\n[organizations]\nAlpha=41\nBeta=42\n")).unwrap();
    assert!(Auth::github(&dir.join("github.toml"), 9843, &[]).is_err());
    let mut gh = github::GitHub::new(&dir.join("github.toml")).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    gh.mock = Some(base);
    let auth = Auth::build(None, Some(gh), 9843, &[SITE.into()]).unwrap();
    (
        routes(
            Router::new().route("/board", get(|| async { "demo" })),
            auth,
        ),
        task,
    )
}
fn target(path: &str, base: &str) -> Builder {
    Request::get(path).header(header::HOST, base.split_once("://").unwrap().1)
}
fn post_at(path: &str, base: &str) -> Builder {
    target(path, base)
        .method("POST")
        .header(header::ORIGIN, base)
        .header(header::CONTENT_TYPE, "application/json")
}
async fn send(app: &Router, b: Builder, payload: &str) -> Response {
    app.clone()
        .oneshot(b.body(Body::from(payload.to_owned())).unwrap())
        .await
        .unwrap()
}
async fn body(r: Response) -> Value {
    serde_json::from_slice(&to_bytes(r.into_body(), 4096).await.unwrap()).unwrap()
}
fn cookie(r: &Response) -> String {
    r.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}
async fn begin(app: &Router, base: &str) -> (String, String) {
    let r = send(
        app,
        post_at("/auth/github/start", base),
        r#"{"view":"board","next":"project/1"}"#,
    )
    .await;
    assert_eq!(r.status(), 200);
    let bind = cookie(&r);
    let json = body(r).await;
    let url = Url::parse(json["url"].as_str().unwrap()).unwrap();
    assert_eq!(url.origin().ascii_serialization(), "https://github.com");
    let args = url.query_pairs().collect::<BTreeMap<_, _>>();
    assert_eq!(args["code_challenge_method"], "S256");
    assert_eq!(args["code_challenge"].len(), 43);
    assert!(!args.contains_key("scope") && !args.contains_key("client_secret"));
    (args["state"].to_string(), bind)
}
#[tokio::test]
async fn both_memberships_allowed_outsiders_and_failures_denied() {
    let (app, job) = mock().await;
    let config = body(send(&app, target("/api/auth/config", SITE), "").await).await;
    assert_eq!(config["organizations"], json!(["Alpha", "Beta"]));
    assert_eq!(config["lifetime"], 3600);
    let fallback = send(
        &app,
        post_at("/api/login", SITE),
        r#"{"username":"demo","password":"example"}"#,
    )
    .await;
    assert_eq!(fallback.status(), 403);
    for (code, next) in [
        ("alpha", "/board#project/1"),
        ("beta", "/board#project/1"),
        ("invited", "/login?error=membership"),
        ("renamed", "/login?error=membership"),
        ("duplicate", "/login?error=membership"),
        ("outsider", "/login?error=membership"),
        ("unavailable", "/login?error=unavailable"),
    ] {
        let (state, bind) = begin(&app, SITE).await;
        let path = format!("/auth/github/callback?state={state}&code={code}");
        let call = || send(&app, target(&path, SITE).header(header::COOKIE, &bind), "");
        let res = call().await;
        assert_eq!(res.status(), 303);
        assert_eq!(res.headers()[header::LOCATION], next);
        assert_eq!(res.headers()[header::REFERRER_POLICY], "no-referrer");
        let key = cookie(&res);
        if next.starts_with("/board") {
            assert!(key.starts_with("__Host-xero_ops="));
            let actor = body(
                send(
                    &app,
                    target("/api/session", SITE).header(header::COOKIE, key),
                    "",
                )
                .await,
            )
            .await;
            assert_eq!(actor["github_id"], 11);
            assert_eq!(actor["username"], "tester");
            assert_eq!(actor["cli"], false);
            assert!(actor.get("access_token").is_none());
        } else {
            assert_eq!(key, "__Host-xero_login=");
        }
        assert_eq!(
            call().await.headers()[header::LOCATION],
            "/login?error=invalid"
        );
    }
    job.abort();
}
#[tokio::test]
async fn private_return_is_one_use_and_bound_to_the_original_browser() {
    let (app, job) = mock().await;
    let (state, _) = begin(&app, SITE).await;
    let callback = format!("/auth/github/callback?state={state}&code=alpha");
    let unbound = send(&app, target(&callback, SITE), "").await;
    assert_eq!(unbound.headers()[header::LOCATION], "/login?error=invalid");
    for same_browser in [false, true] {
        let (state, bind) = begin(&app, LOCAL).await;
        let path = format!("/auth/github/callback?state={state}&code=beta");
        let res = send(&app, target(&path, SITE), "").await;
        let location = res.headers()[header::LOCATION].to_str().unwrap();
        assert!(location.starts_with(&format!("{LOCAL}/auth/github/complete?handle=")));
        assert!(!location.contains("code=") && !location.contains("beta"));
        let finish = || {
            send(
                &app,
                target(&location[LOCAL.len()..], LOCAL)
                    .header(header::COOKIE, if same_browser { &bind } else { "" }),
                "",
            )
        };
        let done = finish().await;
        if same_browser {
            assert_eq!(done.headers()[header::LOCATION], "/board#project/1");
            assert!(cookie(&done).starts_with("xero_ops_session="));
        } else {
            assert_eq!(done.headers()[header::LOCATION], "/login?error=invalid");
        }
        assert_eq!(
            finish().await.headers()[header::LOCATION],
            "/login?error=invalid"
        );
    }
    job.abort();
}
