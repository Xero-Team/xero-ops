//! Offline policy replay. Input is a frozen, pre-normalized fixture, never a live service.
use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    env,
    error::Error,
    fs,
};

type Time = DateTime<Utc>;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    #[serde(default)]
    candidates: BTreeMap<String, String>,
    project: Vec<Project>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    name: String,
    check: Vec<Check>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    source: String,
    area: String,
    kind: Kind,
    #[serde(default)]
    branch: String,
    #[serde(default)]
    event: String,
    goal: Option<i64>,
    due_hour_utc: Option<u32>,
    max_age_minutes: Option<i64>,
}
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Candidate,
    Daily,
    Weekly,
    Fresh,
}
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Pass,
    Fail,
    Unknown,
    Pending,
    Stale,
}
impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Unknown => "UNKNOWN",
            Self::Pending => "PENDING",
            Self::Stale => "STALE",
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    as_of: Time,
    records: Vec<Record>,
}
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Record {
    project: String,
    source: String,
    at: Time,
    outcome: Outcome,
    #[serde(default)]
    event: String,
    #[serde(default)]
    branch: String,
    sha: Option<String>,
    run: Option<u64>,
    attempt: Option<u32>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    synthetic: bool,
}
type Decision = (Outcome, String);
fn valid_sha(v: &str) -> bool {
    v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())
}
fn validate(p: &Policy, s: &Snapshot) -> Result<(), String> {
    let mut names = HashSet::new();
    if p.project.is_empty() {
        return Err("no projects".into());
    }
    for project in &p.project {
        if project.name.trim().is_empty()
            || !names.insert(&project.name)
            || project.check.is_empty()
        {
            return Err(format!(
                "empty, duplicate or unchecked project {}",
                project.name
            ));
        }
        let mut keys = HashSet::new();
        for c in &project.check {
            let good = match c.kind {
                Kind::Candidate => {
                    (c.event == "receipt" && c.branch.is_empty())
                        || (matches!(c.event.as_str(), "push" | "workflow_dispatch")
                            && !c.branch.is_empty())
                }
                Kind::Daily | Kind::Weekly => {
                    !c.branch.is_empty()
                        && matches!(c.goal, Some(1..=366))
                        && matches!(c.due_hour_utc, Some(0..=23))
                }
                Kind::Fresh => matches!(c.max_age_minutes, Some(1..=5256000)),
            };
            if !good
                || !matches!(
                    c.area.as_str(),
                    "release" | "runtime" | "recovery" | "context"
                )
                || c.source.trim().is_empty()
                || !keys.insert(&c.source)
            {
                return Err(format!(
                    "invalid or duplicate rule {} / {}",
                    project.name, c.source
                ));
            }
        }
    }
    for (name, sha) in &p.candidates {
        if !names.contains(name) || !valid_sha(sha) {
            return Err(format!("bad candidate for {name}"));
        }
    }
    let mut ids = HashSet::new();
    for r in &s.records {
        if r.at > s.as_of
            || r.sha.as_deref().is_some_and(|h| !valid_sha(h))
            || !ids.insert((&r.project, &r.source, r.at, r.run, r.attempt))
        {
            return Err(format!(
                "future, malformed or duplicate record for {}",
                r.source
            ));
        }
    }
    Ok(())
}
fn detail(r: &Record) -> String {
    let mut text = format!("{} · {}", r.at.format("%Y-%m-%d %H:%M UTC"), r.note);
    if let Some(run) = r.run {
        text += &format!(
            " · [run {run}](https://github.com/{}/actions/runs/{run})",
            r.project
        );
    }
    if r.synthetic {
        text.insert_str(0, "SIMULATED · ");
    }
    text
}
fn latest<'a>(rows: impl Iterator<Item = &'a Record>) -> Option<&'a Record> {
    rows.max_by_key(|r| (r.at, r.run, r.attempt))
}
fn evaluate(c: &Check, project: &str, p: &Policy, s: &Snapshot) -> Decision {
    let rows = s
        .records
        .iter()
        .filter(|r| r.project == project && r.source == c.source);
    let missing = || (Outcome::Unknown, "No matching evidence".to_string());
    match c.kind {
        Kind::Candidate => {
            let Some(sha) = p.candidates.get(project) else {
                return (Outcome::Unknown, "No release candidate selected".into());
            };
            let row = latest(rows.filter(|r| {
                r.sha.as_ref() == Some(sha) && r.branch == c.branch && r.event == c.event
            }));
            row.map(|r| (r.outcome, detail(r))).unwrap_or_else(missing)
        }
        Kind::Fresh => {
            let Some(r) = latest(rows) else {
                return missing();
            };
            let age = s.as_of - r.at;
            if age > Duration::minutes(c.max_age_minutes.unwrap()) {
                (
                    Outcome::Stale,
                    format!("Last {} · {}", r.outcome.word(), detail(r)),
                )
            } else {
                (r.outcome, detail(r))
            }
        }
        Kind::Daily | Kind::Weekly => {
            let weekly = c.kind == Kind::Weekly;
            let step = if weekly { 7 } else { 1 };
            let goal = c.goal.unwrap();
            // Sunday and daily are UTC calendar buckets. Ignore the not-yet-due bucket.
            let mut due = s.as_of.date_naive();
            if s.as_of.hour() < c.due_hour_utc.unwrap() {
                due -= Duration::days(1);
            }
            if weekly {
                due -= Duration::days(due.weekday().num_days_from_sunday().into());
            }
            let schedule = rows.filter(|r| r.event == "schedule" && r.branch == c.branch);
            for n in 0..goal {
                let date = due - Duration::days(n * step);
                let Some(r) = latest(schedule.clone().filter(|r| r.at.date_naive() == date)) else {
                    return (Outcome::Unknown, format!("{n}/{goal} · missing {date}"));
                };
                if r.outcome != Outcome::Pass {
                    return (r.outcome, format!("{n}/{goal} · {}", detail(r)));
                }
            }
            (Outcome::Pass, format!("{goal}/{goal} through {due}"))
        }
    }
}
fn summary(rows: &[(&str, Decision)]) -> &'static str {
    if rows.iter().any(|(_, d)| d.0 == Outcome::Fail) {
        "BLOCKED"
    } else if rows.is_empty() || rows.iter().any(|(_, d)| d.0 != Outcome::Pass) {
        "UNVERIFIED"
    } else {
        "PASS"
    }
}
fn report(p: &Policy, s: &Snapshot) -> String {
    let mut out = format!(
        "# Xero Ops · offline replay\n\nFrozen at {} · demo-* records are simulated.\n",
        s.as_of
    );
    for project in &p.project {
        out += &format!("\n## {}\n", project.name);
        if let Some(sha) = p.candidates.get(&project.name) {
            out += &format!("\nExample candidate {sha}\n");
        }
        for area in ["release", "runtime", "recovery", "context"] {
            let rows: Vec<_> = project
                .check
                .iter()
                .filter(|c| c.area == area)
                .map(|c| (c.source.as_str(), evaluate(c, &project.name, p, s)))
                .collect();
            if rows.is_empty() {
                continue;
            }
            let verdict = if area == "context" {
                "INFORMATION ONLY"
            } else {
                summary(&rows)
            };
            out += &format!("\n### {area} · {verdict}\n\n");
            for (key, (result, why)) in rows {
                out += &format!("- **{}** · {key} · {why}\n", result.word());
            }
        }
    }
    out
}
fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let (rules, facts) = match args.as_slice() {
        [] => (
            include_str!("../examples/policy.toml").to_string(),
            include_str!("../examples/observations.json").to_string(),
        ),
        [a, b] => (fs::read_to_string(a)?, fs::read_to_string(b)?),
        _ => return Err("usage: xero-ops [policy.toml observations.json]".into()),
    };
    let p: Policy = toml::from_str(&rules)?;
    let s: Snapshot = serde_json::from_str(&facts)?;
    validate(&p, &s)?;
    print!("{}", report(&p, &s));
    Ok(())
}

#[cfg(test)]
mod tests;
