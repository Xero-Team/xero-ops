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
    if headers[header::AUTHORIZATION] == "Bearer second" {
        return Json(json!({"id":12,"login":"teammate","type":kind}));
    }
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
async fn direct_membership(
    headers: HeaderMap,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Response {
    let code = headers[header::AUTHORIZATION].to_str().unwrap();
    let alpha = name == "Alpha";
    let id = if alpha { 41 } else { 42 };
    let (uid, login) = match code {
        "Bearer second" => (12, "teammate"),
        "Bearer different" => (19, "tester"),
        _ => (11, "tester"),
    };
    let state = match code {
        "Bearer alpha" | "Bearer second" if alpha => "active",
        "Bearer beta" if !alpha => "active",
        "Bearer both" | "Bearer different" | "Bearer wrong-org" => "active",
        "Bearer invited" => "pending",
        "Bearer partial" if alpha => "active",
        "Bearer partial" | "Bearer unavailable" => return StatusCode::FORBIDDEN.into_response(),
        "Bearer transient" => return StatusCode::BAD_GATEWAY.into_response(),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let org_id = if code == "Bearer wrong-org" { 77 } else { id };
    Json(
        json!({"state":state, "organization":{"login": name.to_uppercase(),"id":org_id},
         "user":{"id":uid,"login":login}}),
    )
    .into_response()
}
async fn mock() -> (Router, tokio::task::JoinHandle<()>) {
    mock_with(false).await
}
async fn mock_with(direct: bool) -> (Router, tokio::task::JoinHandle<()>) {
    let api = Router::new()
        .route("/login/oauth/access_token", post(exchange))
        .route("/user", get(profile))
        .route("/user/memberships/orgs/:name", get(direct_membership))
        .route("/users/tester/orgs", get(public_memberships))
        .route("/users/tester", get(recheck))
        .route("/user/memberships/orgs", get(memberships));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
    let dir = std::env::temp_dir().join(format!("xero-test-{}", random().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    crate::plan::atomic_write(&dir.join("client"), &[b'x'; 40]).unwrap();
    std::fs::write(dir.join("github.toml"),format!("direct_memberships={direct}\nclient_id=\"client\"\norigin=\"{SITE}\"\nclient_secret_file=\"client\"\n[organizations]\nAlpha=41\nBeta=42\n")).unwrap();
    assert!(Auth::github(&dir.join("github.toml"), 9843, &[]).is_err());
    let mut gh = github::GitHub::new(&dir.join("github.toml")).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    gh.mock = Some(base);
    let auth = Auth::build(None, Some(gh), 9843, &[SITE.into()]).unwrap();
    let (policy, records) = demo().unwrap();
    let mut report = report::Report::new(&policy, &records, true);
    let names = ["Alpha/first", "Beta/second"];
    for (project, name) in report.projects.iter_mut().zip(names) {
        project.name = name.into();
        project.groups.clear();
    }
    let views = Views {
        current: Some(report.clone()),
        previous: Some(report),
        ..Default::default()
    };
    let store = plan::Store::open(None, plan::Workspace::new(names), auth.org_ids()).unwrap();
    (
        crate::web::routes(
            Arc::new(RwLock::new(views)),
            auth,
            Arc::new(RwLock::new(store)),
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
    serde_json::from_slice(&to_bytes(r.into_body(), 65536).await.unwrap()).unwrap()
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

async fn direct_login(app: &Router, code: &str) -> Response {
    let (state, bind) = begin(app, SITE).await;
    let path = format!("/auth/github/callback?state={state}&code={code}");
    send(app, target(&path, SITE).header(header::COOKIE, bind), "").await
}

#[tokio::test]
async fn private_members_use_their_own_membership_and_only_active_organizations() {
    let (app, job) = mock_with(true).await;
    for (code, orgs) in [
        ("alpha", json!(["Alpha"])),
        ("beta", json!(["Beta"])),
        ("partial", json!(["Alpha"])),
        ("both", json!(["Alpha", "Beta"])),
    ] {
        let result = direct_login(&app, code).await;
        assert_eq!(result.headers()[header::LOCATION], "/board#project/1");
        let actor = body(
            send(
                &app,
                target("/api/session", SITE).header(header::COOKIE, cookie(&result)),
                "",
            )
            .await,
        )
        .await;
        assert_eq!(actor["organizations"], orgs);
        let choices = actor["spaces"].as_array().unwrap();
        assert_eq!(choices.len(), orgs.as_array().unwrap().len() + 1);
        assert_eq!(choices.last().unwrap()["key"], "personal");
        assert_eq!(choices.last().unwrap()["binding"], "user-11");
    }
    for (code, reason) in [
        ("outsider", "membership"),
        ("invited", "membership"),
        ("wrong-org", "membership"),
        ("different", "membership"),
        ("unavailable", "unavailable"),
        ("transient", "unavailable"),
        ("bot", "personal"),
        ("team", "personal"),
    ] {
        let result = direct_login(&app, code).await;
        assert_eq!(
            result.headers()[header::LOCATION],
            format!("/login?error={reason}")
        );
        assert_eq!(cookie(&result), "__Host-xero_login=");
    }
    job.abort();
}

#[tokio::test]
async fn board_selection_survives_login_and_is_checked_for_every_read_and_write() {
    let (app, job) = mock_with(true).await;
    let guest = send(&app, target("/plans?space=org%3ABeta", SITE), "").await;
    assert_eq!(
        guest.headers()[header::LOCATION],
        "/login?view=plans&space=org:Beta"
    );
    let start = send(
        &app,
        post_at("/auth/github/start", SITE),
        r#"{"view":"plans","next":"project/2","space":"org:Beta"}"#,
    )
    .await;
    let binding = cookie(&start);
    let url = Url::parse(body(start).await["url"].as_str().unwrap()).unwrap();
    let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1;
    let callback = format!("/auth/github/callback?state={state}&code=both");
    let signed = send(
        &app,
        target(&callback, SITE).header(header::COOKIE, binding),
        "",
    )
    .await;
    assert_eq!(
        signed.headers()[header::LOCATION],
        "/plans?space=org:Beta#project/2"
    );
    let both = cookie(&signed);
    let teammate = cookie(&direct_login(&app, "second").await);
    let mine = "/api/workspace?space=personal";
    let one = "/api/workspace?space=org:alpha";
    let two = "/api/workspace?space=org:Beta";
    let get_as = |path: &str, user: &str| target(path, SITE).header(header::COOKIE, user);
    let post_as = |path: &str, user: &str| post_at(path, SITE).header(header::COOKIE, user);
    for path in [
        two,
        "/api/board?space=org:Beta",
        "/api/workspace?space=user-11",
        "/api/workspace?space=local",
        "/api/workspace?space=org:Pending",
    ] {
        assert_eq!(send(&app, get_as(path, &teammate), "").await.status(), 403);
    }
    assert_eq!(
        send(
            &app,
            get_as("/api/workspace?space=personal&space=org:Alpha", &both),
            ""
        )
        .await
        .status(),
        400
    );
    assert_eq!(
        send(&app, get_as("/api/board?space=personal&user=12", &both), "")
            .await
            .status(),
        400
    );
    let write = |name: &str| {
        json!({"revision":0,"command":{"op":"create_project","fields":{"name":name}}}).to_string()
    };
    let personal = write("Private draft");
    assert_eq!(
        send(&app, post_as(mine, &both), &personal).await.status(),
        428
    );
    assert_eq!(
        send(
            &app,
            post_as(two, &teammate).header(spaces::HEADER, "user-12.org-42"),
            &personal
        )
        .await
        .status(),
        403
    );
    for (path, who, key) in [
        (mine, &teammate, "user-11"),
        (one, &both, "user-11"),
        (two, &both, "user-11.org-41"),
    ] {
        assert_eq!(
            send(
                &app,
                post_as(path, who).header(spaces::HEADER, key),
                &personal
            )
            .await
            .status(),
            409
        );
    }
    let post_mine = || {
        send(
            &app,
            post_as(mine, &both).header(spaces::HEADER, "user-11"),
            &personal,
        )
    };
    let result = post_mine().await;
    assert_eq!(result.status(), 200);
    assert_eq!(result.headers()[spaces::HEADER], "user-11");
    let own = body(result).await;
    assert_eq!(own["projects"][0]["name"], "Private draft");
    assert_eq!(own["changes"][0]["actor"], "tester");
    assert_eq!(post_mine().await.status(), 409);
    let shared = send(
        &app,
        post_as(one, &both).header(spaces::HEADER, "user-11.org-41"),
        &write("Team project"),
    )
    .await;
    assert_eq!(shared.status(), 200);
    let team = body(send(&app, get_as(one, &teammate), "").await).await;
    assert_eq!(team["projects"][1]["name"], "Team project");
    assert_eq!(team["revision"], 1);
    assert!(!team.to_string().contains("Private draft"));
    let other = body(send(&app, get_as(two, &both), "").await).await;
    assert_eq!(other["revision"], 0);
    assert_eq!(other["projects"][0]["repo"], "Beta/second");
    for path in [mine, "/api/board?space=personal"] {
        let theirs = body(send(&app, get_as(path, &teammate), "").await).await;
        assert_eq!(theirs["projects"], json!([]));
        assert!(!theirs.to_string().contains("Private draft"));
        let my_board = body(send(&app, get_as(path, &both), "").await).await;
        assert_eq!(my_board["projects"][0]["name"], "Private draft");
    }
    for path in ["/api/report", "/api/last-good", "/report.md"] {
        let response = send(&app, get_as(path, &teammate), "").await;
        let text = String::from_utf8(
            to_bytes(response.into_body(), 65536)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(text.contains("Alpha/first") && !text.contains("Beta/second"));
    }
    job.abort();
}

async fn initial_page(app: &Router, path: &str, user: &str) -> Value {
    let res = send(app, target(path, SITE).header(header::COOKIE, user), "").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    let html =
        String::from_utf8(to_bytes(res.into_body(), 512_000).await.unwrap().to_vec()).unwrap();
    assert!(!html.contains(user.split_once('=').unwrap().1));
    assert!(html.contains(concat!("/session.js?v=", env!("CARGO_PKG_VERSION"))));
    assert_eq!(html.matches("</template>").count(), 1);
    let (_, tail) = html.split_once(r#"<template id="initial-space">"#).unwrap();
    let (payload, _) = tail.split_once("</template>").unwrap();
    assert!(!payload.contains(['<', '>', '&']));
    serde_json::from_str(payload).unwrap()
}

#[tokio::test]
async fn first_paint_uses_the_same_board_and_identity_as_the_api() {
    let (app, job) = mock_with(true).await;
    let both = cookie(&direct_login(&app, "both").await);
    let teammate = cookie(&direct_login(&app, "second").await);
    let name = "Private draft </template> & <Q1> {{version}}";
    let edit = json!({"revision":0,"command":{"op":"create_project","fields":{"name":name}}});
    let saved = send(
        &app,
        post_at("/api/workspace?space=personal", SITE)
            .header(header::COOKIE, &both)
            .header(spaces::HEADER, "user-11"),
        &edit.to_string(),
    )
    .await;
    assert_eq!(saved.status(), 200);
    for (page, endpoint) in [("/plans", "/api/workspace"), ("/board", "/api/board")] {
        let mine = initial_page(&app, &format!("{page}?space=personal"), &both).await;
        let snapshot = send(
            &app,
            target(&format!("{endpoint}?space=personal"), SITE).header(header::COOKIE, &both),
            "",
        )
        .await;
        assert_eq!(mine["binding"], "user-11");
        assert_eq!(mine["session"]["username"], "tester");
        assert_eq!(mine["data"]["projects"][0]["name"], name);
        assert_eq!(mine["data"], body(snapshot).await);
        let other = initial_page(&app, &format!("{page}?space=personal"), &teammate).await;
        assert_eq!(other["binding"], "user-12");
        assert_eq!(other["data"]["projects"], json!([]));
        let team = initial_page(&app, &format!("{page}?space=org%3ABeta"), &both).await;
        assert_eq!(team["binding"], "user-11.org-42");
        assert_eq!(team["data"]["projects"][0]["repo"], "Beta/second");
        assert!(!team.to_string().contains("Private draft"));
        for query in [
            "space=org:Beta",
            "space=personal&space=org:Alpha",
            "space=unknown",
        ] {
            let denied = initial_page(&app, &format!("{page}?{query}"), &teammate).await;
            assert!(denied["binding"].is_null() && denied["data"].is_null());
            assert!(!denied.to_string().contains("Beta/second"));
        }
    }
    job.abort();
}

#[tokio::test]
async fn only_versioned_static_files_can_be_cached_after_login() {
    let (app, job) = mock_with(true).await;
    let user = cookie(&direct_login(&app, "both").await);
    let version = env!("CARGO_PKG_VERSION");
    for path in [
        "/app.css",
        "/session.js",
        "/plans.js",
        "/plans.css",
        "/board.js",
        "/board.css",
        "/app.js",
    ] {
        let url = format!("{path}?v={version}");
        let guest = send(&app, target(&url, SITE), "").await;
        assert_eq!(guest.status(), 401);
        assert_eq!(guest.headers()[header::CACHE_CONTROL], "no-store");
        let asset = send(&app, target(&url, SITE).header(header::COOKIE, &user), "").await;
        assert_eq!(asset.status(), 200);
        assert_eq!(
            asset.headers()[header::CACHE_CONTROL],
            "private, max-age=86400, immutable"
        );
    }
    for path in [
        "/",
        "/board",
        "/plans",
        "/api/board",
        "/api/workspace",
        "/api/session",
    ] {
        let url = format!("{path}?v={version}");
        let res = send(&app, target(&url, SITE).header(header::COOKIE, &user), "").await;
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    }
    job.abort();
}

async fn device_request(app: &Router, user: &str, name: &str) -> String {
    let payload = json!({"secret":random().unwrap(),"device":name});
    let started =
        body(send(app, post_at("/api/cli/start", SITE), &payload.to_string()).await).await;
    assert_eq!(started["device_days"], 30);
    let post = |path| post_at(path, SITE).header(header::COOKIE, user);
    let mut approval = json!({"code":started["code"]});
    let details = body(send(app, post("/api/cli/preview"), &approval.to_string()).await).await;
    assert_eq!(details, json!({"device":name,"days":30}));
    assert_eq!(
        send(app, post("/api/cli/approve"), &approval.to_string())
            .await
            .status(),
        400
    );
    approval["remember"] = json!(true);
    assert_eq!(
        send(app, post("/api/cli/approve"), &approval.to_string())
            .await
            .status(),
        204
    );
    let finish = json!({"secret":payload["secret"]}).to_string();
    let result = send(app, post_at("/api/cli/finish", SITE), &finish).await;
    assert_eq!(result.status(), 204);
    assert_eq!(
        send(app, post_at("/api/cli/finish", SITE), &finish)
            .await
            .status(),
        410
    );
    cookie(&result)
}

#[tokio::test]
async fn only_the_approving_user_can_view_or_revoke_a_remembered_terminal() {
    let (app, job) = mock_with(true).await;
    let owner = cookie(&direct_login(&app, "both").await);
    let other = cookie(&direct_login(&app, "second").await);
    let laptop = device_request(&app, &owner, "Laptop").await;
    let desktop = device_request(&app, &owner, "Desktop").await;
    let get = |path, login: &str| target(path, SITE).header(header::COOKIE, login);
    let list = |user| send(&app, get("/api/cli/devices", user), "");
    assert_eq!(body(list(&other).await).await["devices"], json!([]));
    let devices = body(list(&owner).await).await;
    let rows = devices["devices"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "Laptop");
    assert!(rows[0].get("digest").is_none() && rows[0].get("actor").is_none());
    let auth = body(send(&app, get("/api/session", &laptop), "").await).await;
    assert_eq!(auth["device"], rows[0]);
    assert_eq!(auth["cli"], true);
    assert_eq!(
        send(&app, get("/api/workspace?space=personal", &laptop), "")
            .await
            .status(),
        200
    );
    assert_eq!(send(&app, get("/cli", &laptop), "").await.status(), 303);
    assert_eq!(list(&laptop).await.status(), 401);
    let data = json!({"id":rows[0]["id"]}).to_string();
    let revoke = |user: &str| {
        send(
            &app,
            post_at("/api/cli/revoke", SITE).header(header::COOKIE, user),
            &data,
        )
    };
    assert_eq!(revoke(&other).await.status(), 404);
    assert_eq!(revoke(&desktop).await.status(), 401);
    assert_eq!(revoke(&owner).await.status(), 204);
    assert_eq!(
        send(&app, get("/api/session", &laptop), "").await.status(),
        401
    );
    assert_eq!(
        send(
            &app,
            post_at("/api/logout", SITE).header(header::COOKIE, &owner),
            "{}"
        )
        .await
        .status(),
        204
    );
    assert_eq!(
        send(&app, get("/api/session", &desktop), "").await.status(),
        200
    );
    job.abort();
}

#[tokio::test]
async fn fresh_sign_in_caps_existing_devices_at_their_original_grant() {
    let (app, job) = mock_with(true).await;
    let owner = cookie(&direct_login(&app, "alpha").await);
    let device = device_request(&app, &owner, "Mac").await;
    let req = |path| send(&app, target(path, SITE).header(header::COOKIE, &device), "");
    let expanded = cookie(&direct_login(&app, "both").await);
    assert_eq!(
        body(req("/api/session").await).await["organizations"],
        json!(["Alpha"])
    );
    assert_eq!(req("/api/workspace?space=org:Beta").await.status(), 403);
    let both = device_request(&app, &expanded, "Other Mac").await;
    direct_login(&app, "beta").await;
    assert_eq!(req("/api/session").await.status(), 401);
    let session = || {
        send(
            &app,
            target("/api/session", SITE).header(header::COOKIE, &both),
            "",
        )
    };
    assert_eq!(
        body(session().await).await["organizations"],
        json!(["Beta"])
    );
    direct_login(&app, "outsider").await;
    assert_eq!(session().await.status(), 401);
    job.abort();
}
