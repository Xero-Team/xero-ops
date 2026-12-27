//! Remembered CLI logins. The server keeps only a digest of each random Ops
//! credential. A device can never approve another device or enter a browser.
use super::*;
use serde_json::{json, Value};

const LIMIT_PER_USER: usize = 12;
const MAX_DEVICES: usize = 1024;
const DAY: i64 = 86_400;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Device {
    id: String,
    name: String,
    digest: Fingerprint,
    origin: String,
    actor: Actor,
    // No subsequent membership check can expand this approval.
    approved: Vec<String>,
    created: i64,
    expires: i64,
    verified_until: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    version: u8,
    realm: Fingerprint,
    devices: Vec<Device>,
}

pub(super) struct Registry {
    pub(super) days: u16,
    realm: Fingerprint,
    file: Option<PathBuf>,
    entries: Mutex<Vec<Device>>,
}

pub(super) struct Access {
    pub actor: Actor,
    pub left: Delay,
    pub device: Option<Value>,
}

fn storage_error() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "device_store_unavailable")
}

fn date(seconds: i64) -> String {
    DateTime::from_timestamp(seconds, 0)
        .expect("validated device time")
        .to_rfc3339()
}

impl Device {
    fn owner(&self, actor: &Actor) -> bool {
        match actor.github_id {
            Some(uid) => self.actor.github_id == Some(uid),
            None => self.actor.github_id.is_none() && self.actor.username == actor.username,
        }
    }

    fn matches(&self, origin: &Origin, id: &Fingerprint) -> bool {
        self.origin == origin.base && bool::from(self.digest.ct_eq(id))
    }

    fn public(&self) -> Value {
        json!({"id":self.id,"name":self.name,"created_at":date(self.created),
               "expires_at":date(self.expires),"origin":self.origin})
    }

    fn apply_evidence(&mut self, verified: &[String], until: i64) {
        self.actor.organizations = self
            .approved
            .iter()
            .filter(|name| {
                verified
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(name))
            })
            .cloned()
            .collect();
        self.verified_until = until.min(self.expires);
    }
}

impl Registry {
    pub(super) fn new(realm: Fingerprint) -> Self {
        Self {
            days: 30,
            realm,
            file: None,
            entries: Mutex::default(),
        }
    }

    pub(super) fn open(&mut self, workspace: Option<&Path>, days: u16) -> Result<()> {
        self.days = days;
        let Some(workspace) = workspace else {
            return Ok(());
        };
        let mut filename = workspace.as_os_str().to_os_string();
        filename.push(".devices.json");
        let path = PathBuf::from(filename);
        self.file = Some(path.clone());
        if path.try_exists()? {
            let meta = fs::symlink_metadata(&path)?;
            ensure!(
                meta.is_file() && meta.len() < 16 * 1024 * 1024,
                "invalid device registry"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    meta.permissions().mode() & 0o077 == 0,
                    "device registry must be owner-only"
                );
            }
            let state: FileData = serde_json::from_slice(&fs::read(&path)?)
                .map_err(|_| anyhow::anyhow!("invalid device registry"))?;
            ensure!(
                state.version == 1 && state.devices.len() <= MAX_DEVICES,
                "invalid device registry"
            );
            // A different provider, password or organization mapping invalidates old grants.
            let mut records = Vec::new();
            let mut changed = state.realm != self.realm || (days == 0 && !state.devices.is_empty());
            if state.realm == self.realm && days > 0 {
                let now = Utc::now().timestamp();
                for mut entry in state.devices {
                    ensure!(
                        entry.actor.cli
                            && entry.created > 0
                            && entry
                                .created
                                .checked_add(90 * DAY)
                                .is_some_and(|limit| entry.expires <= limit)
                            && DateTime::from_timestamp(entry.created, 0).is_some()
                            && DateTime::from_timestamp(entry.expires, 0).is_some(),
                        "invalid device record"
                    );
                    let cap = entry.created + i64::from(days) * DAY;
                    changed |= entry.expires > cap;
                    entry.expires = entry.expires.min(cap);
                    if entry.created <= now && entry.expires > now {
                        records.push(entry);
                    } else {
                        changed = true;
                    }
                }
            }
            // Never resurrect revoked or shortened grants on a later restart.
            if changed {
                self.persist(&records)?;
            }
            *self.entries.get_mut() = records;
        }
        Ok(())
    }

    // Persist before publishing a new set. The workspace already has one
    // exclusive process lock. The sidecar never enters a plan export.
    fn commit(&self, current: &mut Vec<Device>, mut next: Vec<Device>) -> Result<()> {
        next.retain(|d| d.expires > Utc::now().timestamp());
        self.persist(&next)?;
        *current = next;
        Ok(())
    }

    fn persist(&self, records: &[Device]) -> Result<()> {
        if let Some(file) = &self.file {
            let data = FileData {
                version: 1,
                realm: self.realm,
                devices: records.to_vec(),
            };
            let bytes = serde_json::to_vec(&data)?;
            ensure!(bytes.len() < 16 * 1024 * 1024, "device registry is full");
            plan::atomic_write(file, &bytes)?;
        }
        Ok(())
    }

    pub(super) async fn issue(
        &self,
        origin: &Origin,
        actor: Actor,
        name: String,
        left: Delay,
    ) -> Response {
        if self.days == 0 || !actor.cli {
            return error(StatusCode::FORBIDDEN, "device_login_disabled");
        }
        let Ok(token) = random() else {
            return storage_error();
        };
        let Ok(id) = random() else {
            return storage_error();
        };
        let mut entries = self.entries.lock().await;
        let now = Utc::now().timestamp();
        let expires = now + i64::from(self.days) * DAY;
        let mut next: Vec<_> = entries
            .iter()
            .filter(|d| d.expires > now)
            .cloned()
            .collect();
        if next.len() >= MAX_DEVICES
            || next.iter().filter(|d| d.owner(&actor)).count() >= LIMIT_PER_USER
        {
            return error(StatusCode::CONFLICT, "device_limit");
        }
        let verified_until = if actor.github_id.is_some() {
            now + left.as_secs().min(3600) as i64
        } else {
            expires
        };
        next.push(Device {
            id: id[..16].into(),
            name,
            origin: origin.base.clone(),
            digest: fingerprint(token.as_bytes()),
            approved: actor.organizations.clone(),
            actor,
            created: now,
            expires,
            verified_until,
        });
        if self.commit(&mut entries, next).is_err() {
            return storage_error();
        }
        (
            StatusCode::NO_CONTENT,
            [(
                header::SET_COOKIE,
                origin.set_cookie(
                    origin.name(),
                    &token,
                    Delay::from_secs((expires - now) as u64),
                ),
            )],
        )
            .into_response()
    }

    pub(super) async fn sign_out(&self, origin: &Origin, id: Option<Fingerprint>) -> Result<()> {
        let Some(id) = id else { return Ok(()) };
        let mut entries = self.entries.lock().await;
        let mut next = entries.clone();
        next.retain(|d| !d.matches(origin, &id));
        if entries.len() != next.len() {
            self.commit(&mut entries, next)?;
        }
        Ok(())
    }

    // A fresh GitHub sign-in also refreshes proof of private membership. No
    // GitHub user token, refresh token or App key is stored with the device.
    pub(super) async fn verified(&self, uid: u64, actor: Option<&Actor>) -> Result<()> {
        let mut entries = self.entries.lock().await;
        if !entries.iter().any(|d| d.actor.github_id == Some(uid)) {
            return Ok(());
        }
        let mut next = entries.clone();
        let until = Utc::now().timestamp() + 3600;
        for device in next.iter_mut().filter(|d| d.actor.github_id == Some(uid)) {
            if let Some(a) = actor {
                device.actor.username.clone_from(&a.username);
                device.apply_evidence(&a.organizations, until);
            } else {
                device.actor.organizations.clear();
            }
        }
        next.retain(|d| d.actor.github_id != Some(uid) || !d.actor.organizations.is_empty());
        self.commit(&mut entries, next)
    }
}

impl Auth {
    pub(super) async fn access(
        &self,
        origin: &Origin,
        headers: &HeaderMap,
        allow_device: bool,
    ) -> Result<Option<Access>, Response> {
        let Some(id) = origin.read(headers) else {
            return Ok(None);
        };
        if let Some((actor, left)) =
            self.tokens
                .lock()
                .await
                .lookup(origin, Some(id), Instant::now())
        {
            return Ok(Some(Access {
                actor,
                left,
                device: None,
            }));
        }
        if !allow_device || self.devices.days == 0 {
            return Ok(None);
        }
        let now = Utc::now().timestamp();
        let mut entries = self.devices.entries.lock().await;
        let Some(entry) = entries
            .iter()
            .find(|d| d.matches(origin, &id) && d.created <= now && d.expires > now)
        else {
            return Ok(None);
        };
        if entry.verified_until <= now {
            let Some(gh) = &self.github else {
                return Ok(None);
            };
            let pending = entry.clone();
            // No registry lock is held over the network. Recheck that the
            // device still exists and no newer browser verification won.
            drop(entries);
            let verified = tokio::time::timeout(
                Delay::from_secs(16),
                gh.device_memberships(&pending.actor, &pending.approved),
            )
            .await;
            entries = self.devices.entries.lock().await;
            let Some(idx) = entries
                .iter()
                .position(|d| d.matches(origin, &id) && d.id == pending.id)
            else {
                return Ok(None);
            };
            if entries[idx].verified_until == pending.verified_until {
                let Ok(Ok(names)) = verified else {
                    return Err(error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "membership_unavailable",
                    ));
                };
                let mut next = entries.clone();
                // Empty public evidence may also mean private memberships.
                // A browser sign-in can update the proof before the next retry.
                next[idx].apply_evidence(&names, now + if names.is_empty() { 60 } else { 3600 });
                self.devices
                    .commit(&mut entries, next)
                    .map_err(|_| storage_error())?;
            }
        }
        let now = Utc::now().timestamp();
        let Some(device) = entries
            .iter()
            .find(|d| d.matches(origin, &id) && d.created <= now && d.expires > now)
        else {
            return Ok(None);
        };
        if device.verified_until <= now
            || (device.actor.github_id.is_some() && device.actor.organizations.is_empty())
        {
            return Err(error(StatusCode::FORBIDDEN, "device_verification_required"));
        }
        Ok(Some(Access {
            actor: device.actor.clone(),
            left: Delay::from_secs((device.expires - now) as u64),
            device: Some(device.public()),
        }))
    }

    pub(super) async fn browser_actor(
        &self,
        origin: &Origin,
        headers: &HeaderMap,
    ) -> Result<(Actor, Delay), Response> {
        let Some((actor, left)) =
            self.tokens
                .lock()
                .await
                .lookup(origin, origin.read(headers), Instant::now())
        else {
            return Err(error(StatusCode::UNAUTHORIZED, "sign_in_required"));
        };
        if actor.cli {
            return Err(error(StatusCode::FORBIDDEN, "browser_required"));
        }
        Ok((actor, left))
    }
}

pub(super) async fn list(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
) -> Response {
    let (actor, _) = match auth.browser_actor(&origin, &headers).await {
        Ok(user) => user,
        Err(e) => return e,
    };
    let now = Utc::now().timestamp();
    let entries = auth.devices.entries.lock().await;
    let devices = entries
        .iter()
        .filter(|d| d.owner(&actor) && d.expires > now)
        .map(Device::public)
        .collect::<Vec<_>>();
    Json(json!({"devices":devices,"device_days":auth.devices.days})).into_response()
}

#[derive(Deserialize)]
pub(super) struct Revoke {
    id: String,
}

pub(super) async fn revoke(
    State(auth): State<Arc<Auth>>,
    Extension(origin): Extension<Origin>,
    headers: HeaderMap,
    Json(input): Json<Revoke>,
) -> Response {
    let (actor, _) = match auth.browser_actor(&origin, &headers).await {
        Ok(user) => user,
        Err(e) => return e,
    };
    let mut entries = auth.devices.entries.lock().await;
    let mut next = entries.clone();
    next.retain(|d| !(d.owner(&actor) && d.id == input.id));
    if next.len() == entries.len() {
        return error(StatusCode::NOT_FOUND, "device_unavailable");
    }
    match auth.devices.commit(&mut entries, next) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => storage_error(),
    }
}

#[cfg(test)]
mod tests;
