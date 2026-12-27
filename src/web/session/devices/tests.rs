use super::*;

const SITE: &str = "https://ops.example.test";

fn person() -> Actor {
    Actor {
        username: "tester".into(),
        github_id: Some(11),
        organizations: vec!["Alpha".into(), "Beta".into()],
        cli: true,
    }
}
async fn issue(registry: &Registry, origin: &Origin, actor: Actor) -> HeaderMap {
    let reply = registry
        .issue(origin, actor, "Home".into(), Delay::from_secs(300))
        .await;
    assert_eq!(reply.status(), 204);
    let mut headers = HeaderMap::new();
    let cookie = reply.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    headers.insert(header::COOKIE, HeaderValue::from_str(cookie).unwrap());
    headers
}

#[tokio::test]
async fn restart_cannot_restore_disabled_or_shortened_grants() {
    let dir = std::env::temp_dir().join(format!("xero-devices-{}", random().unwrap()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("workspace");
    let open = |realm, days| {
        let mut r = Registry::new([realm; 32]);
        r.open(Some(&path), days).unwrap();
        r
    };
    let origin = Origin::parse(SITE).unwrap().1;
    let mut registry = open(1, 30);
    let headers = issue(&registry, &origin, person()).await;
    let token = headers[header::COOKIE]
        .to_str()
        .unwrap()
        .split_once('=')
        .unwrap()
        .1;
    let json = fs::read_to_string(registry.file.as_ref().unwrap()).unwrap();
    assert!(!json.contains(token));
    let id = origin.read(&headers).unwrap();
    assert!(registry.entries.get_mut()[0].matches(&origin, &id));
    assert!(!registry.entries.get_mut()[0]
        .matches(&Origin::parse("https://other.example.test").unwrap().1, &id));
    assert_eq!(open(1, 7).entries.get_mut().len(), 1);
    let mut reopened = open(1, 30);
    let record = &reopened.entries.get_mut()[0];
    assert_eq!(record.expires - record.created, 7 * DAY);
    assert!(open(1, 0).entries.get_mut().is_empty());
    assert!(open(1, 30).entries.get_mut().is_empty());
    issue(&open(1, 30), &origin, person()).await;
    assert!(open(2, 30).entries.get_mut().is_empty());
    assert!(open(1, 30).entries.get_mut().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn renewal_rechecks_the_user_and_private_org_without_the_user_token() {
    let api = Router::new()
        .route(
            "/users/tester/orgs",
            get(|headers: HeaderMap| async move {
                assert!(!headers.contains_key(header::AUTHORIZATION));
                Json(json!([{"id":41,"login":"alpha"},{"id":42,"login":"Beta"}]))
            }),
        )
        .route(
            "/users/tester",
            get(|headers: HeaderMap| async move {
                assert!(!headers.contains_key(header::AUTHORIZATION));
                Json(json!({"id":11,"login":"Tester","type":"User"}))
            }),
        )
        .route(
            "/orgs/Beta/memberships/tester",
            get(|headers: HeaderMap| async move {
                let state = match headers[header::AUTHORIZATION].to_str().unwrap() {
                    "Bearer beta-reader" => "active",
                    "Bearer pending-reader" => "pending",
                    _ => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
                };
                Json(
                    json!({"state":state,"organization":{"id":42,"login":"Beta"},
                        "user":{"id":11,"login":"tester"}}),
                )
                .into_response()
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let job = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
    let dir = std::env::temp_dir().join(format!("xero-verify-{}", random().unwrap()));
    fs::create_dir(&dir).unwrap();
    let config = dir.join("github.toml");
    let reader = dir.join("reader");
    plan::atomic_write(&dir.join("client"), &[b'x'; 40]).unwrap();
    fs::write(&config,format!("client_id='client'\norigin='{SITE}'\nclient_secret_file='client'\n[organizations]\nAlpha=41\nBeta=42\n[membership_token_files]\nBeta='reader'\n")).unwrap();
    let mut github = github::GitHub::new(&config).unwrap();
    github.mock = Some(base);
    let auth = Auth::build(None, Some(github), 9843, &[SITE.into()]).unwrap();
    let origin = Origin::parse(SITE).unwrap().1;
    let headers = issue(&auth.devices, &origin, person()).await;
    let read = || auth.access(&origin, &headers, true);
    assert!(auth
        .access(&origin, &headers, false)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        read().await.unwrap().unwrap().actor.organizations,
        ["Alpha", "Beta"]
    );
    let expire_proof = || async {
        auth.devices.entries.lock().await[0].verified_until = 0;
    };
    expire_proof().await;
    assert_eq!(read().await.err().unwrap().status(), 503);
    plan::atomic_write(&reader, b"pending-reader").unwrap();
    assert_eq!(
        read().await.unwrap().unwrap().actor.organizations,
        ["Alpha"]
    );
    plan::atomic_write(&reader, b"beta-reader").unwrap();
    expire_proof().await;
    assert_eq!(
        read().await.unwrap().unwrap().actor.organizations,
        ["Alpha", "Beta"]
    );
    // The same handle with a different immutable ID cannot renew either grant.
    auth.devices.entries.lock().await[0].actor.github_id = Some(12);
    expire_proof().await;
    assert_eq!(read().await.err().unwrap().status(), 403);
    auth.devices.entries.lock().await[0].expires = Utc::now().timestamp();
    assert!(read().await.unwrap().is_none());
    fs::remove_dir_all(dir).unwrap();
    job.abort();
}

#[tokio::test]
async fn the_device_limit_does_not_evict_another_machine() {
    let origin = Origin::parse(SITE).unwrap().1;
    let registry = Registry::new([1; 32]);
    for _ in 0..LIMIT_PER_USER {
        issue(&registry, &origin, person()).await;
    }
    let reply = registry
        .issue(&origin, person(), "Extra".into(), Delay::from_secs(60))
        .await;
    assert_eq!(reply.status(), 409);
    assert_eq!(registry.entries.lock().await.len(), LIMIT_PER_USER);
    let mut other = person();
    other.github_id = Some(12);
    issue(&registry, &origin, other).await;
}
