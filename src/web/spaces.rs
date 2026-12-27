//! Resolve each request from the authenticated actor. Browser state is just a selector.
use super::session::Actor;
use super::*;
use crate::plan::Space;
use axum::extract::Query;
use axum::http::{HeaderMap, Uri};

pub(super) const HEADER: &str = "x-xero-space";

#[derive(Serialize, Debug, Clone)]
pub(super) struct Choice {
    pub key: String,
    pub kind: &'static str,
    pub name: String,
    pub binding: String,
    #[serde(skip)]
    pub space: Space,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selector {
    space: Option<String>,
}

pub(super) fn available(actor: &Actor, orgs: Option<&BTreeMap<String, u64>>) -> Vec<Choice> {
    match (actor.github_id, orgs) {
        (None, None) => vec![Choice {
            key: "local".into(),
            name: actor.username.clone(),
            kind: "local",
            binding: "local".into(),
            space: Space::Local,
        }],
        (Some(uid), Some(orgs)) if uid > 0 => {
            let mut choices = Vec::new();
            for (name, &id) in orgs {
                if actor
                    .organizations
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name))
                {
                    choices.push(Choice {
                        key: format!("org:{name}"),
                        kind: "organization",
                        name: name.clone(),
                        binding: format!("user-{uid}.org-{id}"),
                        space: Space::Organization(id),
                    });
                }
            }
            if !choices.is_empty() {
                choices.push(Choice {
                    key: "personal".into(),
                    kind: "personal",
                    name: actor.username.clone(),
                    binding: format!("user-{uid}"),
                    space: Space::Personal(uid),
                });
            }
            choices
        }
        _ => Vec::new(),
    }
}

// Only canonical selectors from configured organization names may appear in
// pre-login redirects. This does not authorize a request.
pub(super) fn login_key(input: &str, orgs: Option<&BTreeMap<String, u64>>) -> Option<String> {
    let orgs = orgs?;
    if input.eq_ignore_ascii_case("personal") {
        return Some("personal".to_owned());
    }
    orgs.keys()
        .map(|n| format!("org:{n}"))
        .find(|k| k.eq_ignore_ascii_case(input))
}

pub(super) fn login_query(uri: &Uri, orgs: Option<&BTreeMap<String, u64>>) -> Option<String> {
    let Query(input) = Query::<Selector>::try_from_uri(uri).ok()?;
    login_key(input.space.as_deref()?, orgs)
}

pub(super) fn select(
    actor: &Actor,
    orgs: Option<&BTreeMap<String, u64>>,
    uri: &Uri,
    headers: &HeaderMap,
    writing: bool,
) -> std::result::Result<Choice, (StatusCode, &'static str)> {
    let Query(input) = Query::<Selector>::try_from_uri(uri)
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid_space"))?;
    let item = available(actor, orgs)
        .into_iter()
        .find(|s| {
            input
                .space
                .as_ref()
                .is_none_or(|key| s.key.eq_ignore_ascii_case(key))
        })
        .ok_or((StatusCode::FORBIDDEN, "space_not_available"))?;
    // A stale tab or changed login must not submit a previous board's command
    // to another board with the same task IDs and revision.
    let mut bindings = headers.get_all(HEADER).iter();
    if let Some(given) = bindings.next() {
        if bindings.next().is_some() || given.as_bytes() != item.binding.as_bytes() {
            return Err((StatusCode::CONFLICT, "space_changed"));
        }
    } else if writing && item.space != Space::Local {
        return Err((StatusCode::PRECONDITION_REQUIRED, "space_binding_required"));
    }
    Ok(item)
}

pub(super) fn report_for(actor: &Actor, view: &report::Report) -> report::Report {
    let mut result = view.clone();
    if actor.github_id.is_some() {
        result.projects.retain(|p| {
            p.name.split_once('/').is_some_and(|(owner, _)| {
                actor
                    .organizations
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(owner))
            })
        });
    }
    result
}
