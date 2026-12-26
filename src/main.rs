//! All modes use the same clock-aware evaluator.
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
mod cli;
mod collect;
mod plan;
mod relations;
mod report;
mod services;
mod web;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

type Time = DateTime<Utc>;
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Policy {
    #[serde(default)]
    candidates: BTreeMap<String, String>,
    project: Vec<Project>,
}
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Project {
    name: String,
    #[serde(default)]
    profile: Option<String>,
    check: Vec<Check>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Check {
    source: String,
    workflow: Option<String>,
    endpoint_env: Option<String>,
    queue_for: Option<String>,
    #[serde(default)]
    jobs: Vec<String>,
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
#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Candidate,
    Head,
    Daily,
    Weekly,
    Fresh,
}
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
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
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    #[serde(default)]
    heads: BTreeMap<String, String>,
    #[serde(default)]
    errors: BTreeMap<String, String>,
    as_of: Time,
    records: Vec<Record>,
}
#[derive(Serialize, Deserialize, Clone)]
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
fn validate(p: &Policy, s: &Snapshot) -> std::result::Result<(), String> {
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
                Kind::Head => c.event == "push" && !c.branch.is_empty(),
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
                || !collect::segment(&c.source)
                || c.jobs.iter().any(|name| name.trim().is_empty())
                || (c.event == "receipt" && c.kind != Kind::Candidate)
                || (c.kind != Kind::Fresh && (c.endpoint_env.is_some() || c.queue_for.is_some()))
                || (c.kind == Kind::Fresh
                    && c.queue_for.is_some()
                    && (c.endpoint_env.is_none()
                        || !collect::repo_name(c.queue_for.as_deref().unwrap())))
                || c.endpoint_env.as_ref().is_some_and(|name| {
                    !name.starts_with("XERO_URL_")
                        || !name
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                })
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
    if r.synthetic {
        text.insert_str(0, "SIMULATED · ");
    }
    text
}
fn latest<'a>(rows: impl Iterator<Item = &'a Record>) -> Option<&'a Record> {
    rows.max_by_key(|r| (r.at, r.run, r.attempt))
}
fn due_date(c: &Check, now: Time) -> chrono::NaiveDate {
    let mut due = now.date_naive();
    if now.hour() < c.due_hour_utc.unwrap_or(0) {
        due -= Duration::days(1)
    }
    if c.kind == Kind::Weekly {
        due -= Duration::days(due.weekday().num_days_from_sunday().into())
    }
    due
}
fn evaluate(c: &Check, project: &str, p: &Policy, s: &Snapshot) -> Decision {
    let rows = s
        .records
        .iter()
        .filter(|r| r.project == project && r.source == c.source);
    let missing = || (Outcome::Unknown, "No matching evidence".to_string());
    if let Some(reason) = s
        .errors
        .get(&format!("{project}:{}", c.source))
        .or_else(|| {
            if c.kind == Kind::Fresh || c.event == "receipt" {
                None
            } else {
                s.errors.get(project)
            }
        })
    {
        return (Outcome::Unknown, reason.clone());
    }
    match c.kind {
        Kind::Candidate | Kind::Head => {
            let targets = if c.kind == Kind::Head {
                &s.heads
            } else {
                &p.candidates
            };
            let Some(sha) = targets.get(project) else {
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
            let due = due_date(c, s.as_of);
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

#[derive(Parser)]
#[command(version, about = "Project plans, Gantt charts and release checks")]
struct Cli {
    #[command(flatten)]
    connection: cli::Connection,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    #[command(flatten)]
    Workspace(cli::Commands),
    /// Serve the authenticated dashboard on loopback
    Serve(web::Options),
    /// Replay a fixed example without network access
    Demo,
    /// Collect live evidence. 0 pass, 1 blocked, 2 unverified/error
    Check {
        #[arg(short, long, default_value = "examples/projects.toml")]
        config: PathBuf,
        #[arg(long)]
        receipts: Option<PathBuf>,
    },
}

fn policy(path: &PathBuf) -> Result<Policy> {
    let p: Policy = toml::from_str(&fs::read_to_string(path).context("read project rules")?)?;
    let empty = Snapshot::empty();
    validate(&p, &empty).map_err(anyhow::Error::msg)?;
    Ok(p)
}
impl Snapshot {
    fn empty() -> Self {
        Self {
            as_of: Utc::now(),
            heads: BTreeMap::new(),
            errors: BTreeMap::new(),
            records: Vec::new(),
        }
    }
}

fn demo() -> Result<(Policy, Snapshot)> {
    Ok((
        toml::from_str(include_str!("../examples/policy.toml"))?,
        serde_json::from_str(include_str!("../examples/observations.json"))?,
    ))
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(exit) => exit,
        Err(e) => {
            eprintln!("xero-ops · {e:#}");
            std::process::ExitCode::from(2)
        }
    }
}
async fn run() -> Result<std::process::ExitCode> {
    let args = Cli::parse();
    let json = args.connection.json;
    let (p, s, replay) = match args.command {
        Command::Workspace(command) => {
            cli::run(command, args.connection).await?;
            return Ok(std::process::ExitCode::SUCCESS);
        }
        Command::Serve(opts) => {
            web::serve(opts).await?;
            return Ok(std::process::ExitCode::SUCCESS);
        }
        Command::Demo => {
            let (p, s) = demo()?;
            (p, s, true)
        }
        Command::Check { config, receipts } => {
            let p = policy(&config)?;
            let mut collector = collect::Collector::new()?;
            let mut s = collector.fetch(&p).await;
            services::update(&collector, &p, &mut s, receipts.as_deref()).await?;
            (p, s, false)
        }
    };
    validate(&p, &s).map_err(anyhow::Error::msg)?;
    let view = report::Report::new(&p, &s, replay);
    if json {
        println!("{}", serde_json::to_string_pretty(&view)?)
    } else {
        print!("{}", view.markdown())
    }
    Ok(std::process::ExitCode::from(if replay {
        0
    } else {
        view.exit_code()
    }))
}
#[cfg(test)]
mod tests;
