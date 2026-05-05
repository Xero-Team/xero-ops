//! Network locations are local operator settings. Never follow endpoints in repository data.
use super::*;
use serde_json::Value;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    project: String,
    source: String,
    at: Time,
    outcome: Outcome,
    note: String,
    sha: Option<String>,
}

fn verdict(body: &Value, queue: Option<&str>) -> Decision {
    if let Some(wanted) = queue {
        let Some(repo) = body["repositories"].as_array().and_then(|rows| {
            rows.iter().find(|x| {
                x["repository"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(wanted))
            })
        }) else {
            return (
                Outcome::Unknown,
                "Repository missing from public queue".into(),
            );
        };
        return match (repo["entries"].as_array(), repo["batches"].as_array()) {
            (Some(entries), Some(batches)) => (
                Outcome::Pass,
                format!(
                    "Visible · {} entries · {} batches",
                    entries.len(),
                    batches.len()
                ),
            ),
            _ => (Outcome::Unknown, "Incomplete queue data".into()),
        };
    }
    match body["status"].as_str() {
        Some("ok") => (Outcome::Pass, "HTTP success · status ok".into()),
        Some(_) => (Outcome::Fail, "HTTP success · unexpected status".into()),
        None => (Outcome::Unknown, "Missing status".into()),
    }
}

async fn probe(client: &reqwest::Client, key: &str, queue: Option<&str>) -> Result<Decision> {
    let url = reqwest::Url::parse(&std::env::var(key).context("missing endpoint setting")?)
        .context("invalid endpoint setting")?;
    let localhost = url
        .host_str()
        .is_some_and(|h| matches!(h, "localhost" | "127.0.0.1" | "[::1]"));
    ensure!(
        (url.scheme() == "https" || (localhost && url.scheme() == "http"))
            && url.password().is_none()
            && url.username().is_empty()
            && url.query().is_none(),
        "expected HTTPS or local HTTP without credentials or query"
    );
    let body: Value = collect::json(client.get(url)).await?;
    Ok(verdict(&body, queue))
}

fn parse_receipts(bytes: &[u8], p: &Policy, now: Time) -> Result<Vec<Record>> {
    let rows: Vec<Receipt> = serde_json::from_slice(bytes).context("invalid receipts")?;
    let mut out = Vec::new();
    for r in rows {
        let check = p
            .project
            .iter()
            .find(|x| x.name == r.project)
            .and_then(|x| x.check.iter().find(|c| c.source == r.source))
            .context("undeclared receipt")?;
        let manual = check.kind == Kind::Candidate && check.event == "receipt";
        ensure!(
            manual || (check.kind == Kind::Fresh && check.endpoint_env.is_none()),
            "receipts cannot replace automated checks"
        );
        ensure!(
            r.at <= now
                && !r.note.trim().is_empty()
                && r.note.len() <= 500
                && !r.note.contains(['\r', '\n']),
            "invalid receipt time or note"
        );
        ensure!(
            !manual || r.sha.as_deref().is_some_and(valid_sha),
            "manual release evidence needs a full commit SHA"
        );
        if manual && p.candidates.get(&r.project) != r.sha.as_ref() {
            continue;
        }
        out.push(Record {
            project: r.project,
            source: r.source,
            at: r.at,
            outcome: r.outcome,
            event: "receipt".into(),
            branch: String::new(),
            sha: r.sha,
            run: None,
            attempt: None,
            note: r.note,
            synthetic: false,
        });
    }
    Ok(out)
}

pub async fn update(
    collector: &collect::Collector,
    p: &Policy,
    s: &mut Snapshot,
    file: Option<&Path>,
) -> Result<()> {
    s.as_of = Utc::now();
    s.records
        .retain(|r| !matches!(r.event.as_str(), "http" | "receipt"));
    for item in &p.project {
        for c in &item.check {
            if let Some(key) = &c.endpoint_env {
                let key_id = format!("{}:{}", item.name, c.source);
                s.errors.remove(&key_id);
                match probe(&collector.http, key, c.queue_for.as_deref()).await {
                    Ok((outcome, note)) => s.records.push(Record {
                        project: item.name.clone(),
                        source: c.source.clone(),
                        at: Utc::now(),
                        outcome,
                        event: "http".into(),
                        branch: String::new(),
                        sha: None,
                        run: None,
                        attempt: None,
                        note,
                        synthetic: false,
                    }),
                    Err(e) => {
                        s.errors.insert(key_id, e.to_string());
                    }
                }
            }
        }
    }
    s.as_of = Utc::now();
    if let Some(path) = file {
        ensure!(
            fs::metadata(path)?.len() < 1024 * 1024,
            "receipts file too large"
        );
        s.records
            .extend(parse_receipts(&fs::read(path)?, p, s.as_of)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn visible_empty_is_different_from_missing() {
        let v = json!({"repositories":[{"repository":"org/repo","entries":[],"batches":[]}]});
        assert_eq!(verdict(&v, Some("org/repo")).0, Outcome::Pass);
        assert_eq!(verdict(&v, Some("org/other")).0, Outcome::Unknown);
        assert_eq!(verdict(&json!({"status":"error"}), None).0, Outcome::Fail);
        assert_eq!(verdict(&json!({"status":"ok"}), None).0, Outcome::Pass);
    }
    #[test]
    fn receipts_cannot_supply_github_results() {
        let (mut p, s) = demo().unwrap();
        let h = "a".repeat(40);
        p.candidates.insert("Zero-kernel/Nilix".into(), h.clone());
        let sample = |name: &str, sha: &str| {
            serde_json::to_vec(&json!([{"project":"Zero-kernel/Nilix","at":s.as_of,"source":name,"note":"Reviewed in log 17","sha":sha,"outcome":"pass"}])).unwrap()
        };
        assert!(parse_receipts(&sample("fuzz.yml", &h), &p, s.as_of).is_err());
        assert!(
            parse_receipts(&sample("scope-reviewed", &"b".repeat(40)), &p, s.as_of)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            parse_receipts(&sample("scope-reviewed", &h), &p, s.as_of)
                .unwrap()
                .len(),
            1
        );
    }
}
