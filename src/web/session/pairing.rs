//! Browser-approved CLI login. The CLI independently generates a private polling secret.
use super::*;
use serde_json::json;

#[derive(Default)]
pub(super) struct Pairs(VecDeque<Pair>);
struct Pair {
    code: String,
    secret: Fingerprint,
    origin: String,
    expires: Instant,
    device: Option<String>,
    grant: Option<(Actor, Instant)>,
}
impl Pairs {
    fn purge(&mut self) {
        self.0.retain(|p| p.expires > Instant::now())
    }
}
#[derive(Deserialize)]
pub(super) struct RequestKey {
    secret: String,
    #[serde(default)]
    device: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Approval {
    code: String,
    #[serde(default)]
    remember: bool,
}
pub(super) async fn start(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    Json(key): Json<RequestKey>,
) -> Response {
    let device_days = if let Some(label) = &key.device {
        if !plan::text(label, 1, 48, false)
            || label.trim() != label
            || label.contains(['\u{2028}', '\u{2029}'])
            || label
                .chars()
                .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        {
            return error(StatusCode::BAD_REQUEST, "invalid_device_name");
        }
        if auth.devices.days == 0 || !origin.device_allowed() {
            return error(StatusCode::FORBIDDEN, "device_login_disabled");
        }
        auth.devices.days
    } else {
        0
    };
    let mut list = auth.pairs.lock().await;
    list.purge();
    if list.0.len() >= 128 {
        return error(StatusCode::TOO_MANY_REQUESTS, "try_later");
    }
    if key.secret.len() != 43 {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    }
    let mut raw = [0u8; 8];
    if SystemRandom::new().fill(&mut raw).is_err() {
        return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    }
    const LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let code: String = raw
        .into_iter()
        .map(|n| LETTERS[n as usize % 32] as char)
        .collect();
    let secret = fingerprint(key.secret.as_bytes());
    if list.0.iter().any(|r| r.code == code || r.secret == secret) {
        return error(StatusCode::CONFLICT, "try_again");
    }
    list.0.push_back(Pair {
        code: code.clone(),
        origin: origin.base.clone(),
        secret,
        expires: Instant::now() + Delay::from_secs(300),
        device: key.device,
        grant: None,
    });
    Json(json!({"code":format!("{}-{}",&code[..4],&code[4..]),"expires_in":300,"device_days":device_days})).into_response()
}
fn normalize(input: &str) -> String {
    input.trim().to_ascii_uppercase().replace('-', "")
}
pub(super) async fn preview(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
    Json(input): Json<Approval>,
) -> Response {
    if let Err(e) = auth.browser_actor(&origin, &headers).await {
        return e;
    }
    let mut list = auth.pairs.lock().await;
    list.purge();
    let code = normalize(&input.code);
    let Some(pair) = list
        .0
        .iter()
        .find(|p| p.code == code && p.origin == origin.base && p.grant.is_none())
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_code");
    };
    Json(json!({"device":pair.device,"days":if pair.device.is_some(){auth.devices.days}else{0}}))
        .into_response()
}

pub(super) async fn approve(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
    Json(input): Json<Approval>,
) -> Response {
    let now = Instant::now();
    let (mut actor, left) = match auth.browser_actor(&origin, &headers).await {
        Ok(user) => user,
        Err(e) => return e,
    };
    if left < Delay::from_secs(30) {
        return error(StatusCode::FORBIDDEN, "browser_required");
    }
    let mut list = auth.pairs.lock().await;
    list.purge();
    let code = normalize(&input.code);
    let Some(pair) = list
        .0
        .iter_mut()
        .find(|p| p.origin == origin.base && p.code == code && p.grant.is_none())
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_code");
    };
    if input.remember != pair.device.is_some() {
        return error(StatusCode::BAD_REQUEST, "confirm_login_duration");
    }
    actor.cli = true;
    pair.grant = Some((actor, now + left));
    StatusCode::NO_CONTENT.into_response()
}
pub(super) async fn finish(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
    Json(key): Json<RequestKey>,
) -> Response {
    let secret = fingerprint(key.secret.as_bytes());
    let mut list = auth.pairs.lock().await;
    list.purge();
    let Some(idx) = list
        .0
        .iter()
        .position(|p| p.origin == origin.base && p.secret == secret)
    else {
        return error(StatusCode::GONE, "pairing_expired");
    };
    if list.0[idx].grant.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let Some(Pair {
        grant: Some((actor, end)),
        device,
        ..
    }) = list.0.remove(idx)
    else {
        return error(StatusCode::GONE, "pairing_expired");
    };
    drop(list);
    let ttl = end.saturating_duration_since(Instant::now());
    if ttl.as_secs() == 0 {
        return error(StatusCode::GONE, "pairing_expired");
    }
    if let Some(name) = device {
        return auth.devices.issue(&origin, actor, name, ttl).await;
    }
    match auth.issue(&origin, &headers, actor, ttl).await {
        Ok(cookie) => (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response(),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
