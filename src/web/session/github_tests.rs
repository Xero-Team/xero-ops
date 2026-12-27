use super::*;
use axum::{
    body::{to_bytes, Body},
    extract::{Form, Query},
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
        "Bearer limited" => ("active", "Other", 100),
        "Bearer capped" => {
            return Json(json!(vec![
                json!({"state":"active","organization":{"login":"Other","id":100}});
                100
            ]))
            .into_response()
        }
        "Bearer unavailable" => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        _ => return Json(json!([])).into_response(),
    };
    Json(json!([{"state":state,"organization":{"login":name,"id":id}}])).into_response()
}
async fn profile(headers: HeaderMap) -> Json<Value> {
    let kind = match headers[header::AUTHORIZATION].to_str().unwrap() {
        "Bearer bot" => "Bot",
        "Bearer team" => "Organization",
        _ => "User",
    };
    Json(json!({"id":11,"login":"tester","type":kind}))
}
async fn public_memberships(
    headers: HeaderMap,
    Query(query): Query<BTreeMap<String, String>>,
) -> Response {
    assert_eq!(query["per_page"], "100");
    let orgs = match headers[header::AUTHORIZATION].to_str().unwrap() {
        "Bearer outsider" => json!([]),
        "Bearer wrong-id" => json!([{"login":"Alpha","id":88}]),
        "Bearer wrong-name" => json!([{"login":"Other","id":41}]),
        "Bearer error" => return StatusCode::FORBIDDEN.into_response(),
        "Bearer malformed" => json!([{"id":41}]),
        "Bearer later" if query["page"] == "1" => {
            json!(vec![json!({"login":"Other","id":50}); 100])
        }
        "Bearer later" => {
            assert_eq!(query["page"], "2");
            json!([{"login":"BETA","id":42}])
        }
        "Bearer alpha" | "Bearer beta" => return StatusCode::BAD_REQUEST.into_response(),
        // Contradictory or failed private checks must never be overridden by this result.
        _ => json!([{"login":"alpha","id":41},{"login":"Beta","id":42}]),
    };
    Json(orgs).into_response()
}
async fn recheck(headers: HeaderMap) -> Response {
    let (id, login, kind) = match headers[header::AUTHORIZATION].to_str().unwrap() {
        "Bearer recycled" => (10, "tester", "User"),
        "Bearer changed" => (11, "different", "User"),
        "Bearer nonuser" => (11, "tester", "Bot"),
        "Bearer lost" => return StatusCode::NOT_FOUND.into_response(),
        _ => (11, "Tester", "User"),
    };
    Json(json!({"id":id,"login":login,"type":kind})).into_response()
}
async fn mock() -> (Router, tokio::task::JoinHandle<()>) {
    let api = Router::new()
        .route("/login/oauth/access_token", post(exchange))
        .route("/user", get(profile))
        .route("/users/tester/orgs", get(public_memberships))
        .route("/users/tester", get(recheck))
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
    assert_eq!(args["prompt"], "select_account");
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
        ("bot", "/login?error=personal"),
        ("team", "/login?error=personal"),
        ("capped", "/login?error=membership"),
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
async fn missing_app_memberships_use_public_orgs_bound_to_the_same_person() {
    let (app, job) = mock().await;
    for (code, expected) in [
        ("empty", json!(["alpha", "Beta"])),
        ("limited", json!(["alpha", "Beta"])),
        ("later", json!(["BETA"])),
    ] {
        let (state, bind) = begin(&app, SITE).await;
        let path = format!("/auth/github/callback?state={state}&code={code}");
        let res = send(&app, target(&path, SITE).header(header::COOKIE, bind), "").await;
        assert_eq!(res.headers()[header::LOCATION], "/board#project/1");
        let info = send(
            &app,
            target("/api/session", SITE).header(header::COOKIE, cookie(&res)),
            "",
        )
        .await;
        let actor = body(info).await;
        assert_eq!(actor["github_id"], 11);
        assert_eq!(actor["username"], "tester");
        assert_eq!(actor["organizations"], expected);
    }
    job.abort();
}
#[tokio::test]
async fn mismatches_and_lookup_failures_do_not_grant_a_session() {
    let (app, job) = mock().await;
    for (code, reason) in [
        ("wrong-id", "membership"),
        ("wrong-name", "membership"),
        ("recycled", "unavailable"),
        ("changed", "unavailable"),
        ("nonuser", "unavailable"),
        ("lost", "unavailable"),
        ("malformed", "unavailable"),
        ("error", "unavailable"),
    ] {
        let (state, bind) = begin(&app, SITE).await;
        let path = format!("/auth/github/callback?state={state}&code={code}");
        let res = send(&app, target(&path, SITE).header(header::COOKIE, bind), "").await;
        assert_eq!(
            res.headers()[header::LOCATION],
            format!("/login?error={reason}")
        );
        assert_eq!(res.headers().get_all(header::SET_COOKIE).iter().count(), 1);
        assert_eq!(cookie(&res), "__Host-xero_login=");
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
