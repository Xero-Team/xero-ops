//! GET-only GitHub adapter. Only completed job lists are reused across refreshes.
use super::*;
use anyhow::bail;
use reqwest::{Client, RequestBuilder};
use serde::de::DeserializeOwned;
use std::collections::HashMap;

pub struct Collector {
    pub(crate) http: Client,
    token: Option<String>,
    jobs: HashMap<(String, u64, u32), Vec<Job>>,
}
#[derive(Deserialize)]
struct Branch {
    commit: Commit,
}
#[derive(Deserialize)]
struct Commit {
    sha: String,
}
#[derive(Deserialize)]
struct Property {
    property_name: String,
    value: serde_json::Value,
}
#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
    total_count: usize,
}
#[derive(Deserialize, Debug, Clone)]
struct Run {
    id: u64,
    run_attempt: u32,
    created_at: Time,
    head_sha: String,
    head_branch: Option<String>,
    path: String,
    status: String,
    conclusion: Option<String>,
    event: String,
}
#[derive(Deserialize)]
struct Jobs {
    jobs: Vec<Job>,
    total_count: usize,
}
#[derive(Deserialize, Clone, Debug)]
struct Job {
    name: String,
    conclusion: Option<String>,
}

pub(crate) fn segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 150
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub(crate) fn repo_name(s: &str) -> bool {
    s.split_once('/')
        .is_some_and(|(o, r)| segment(o) && segment(r))
}

pub(crate) async fn json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T> {
    let response = request
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("request failed or timed out"))?;
    response_json(response).await
}

pub(crate) async fn response_json<T: DeserializeOwned>(
    mut response: reqwest::Response,
) -> Result<T> {
    ensure!(
        response.status().is_success(),
        "HTTP {}",
        response.status().as_u16()
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("incomplete response"))?
    {
        ensure!(
            bytes.len() + chunk.len() <= 8 * 1024 * 1024,
            "response too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("unexpected response format"))
}

impl Collector {
    pub fn new() -> Result<Self> {
        Ok(Self {
            http: Client::builder()
                .user_agent(concat!("xero-ops/", env!("CARGO_PKG_VERSION")))
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(18))
                .connect_timeout(std::time::Duration::from_secs(7))
                .build()?,
            token: std::env::var("XERO_GITHUB_TOKEN")
                .ok()
                .filter(|s| !s.is_empty()),
            jobs: HashMap::new(),
        })
    }
    fn request(&self, repo: &str, path: &str) -> RequestBuilder {
        let req = self
            .http
            .get(format!("https://api.github.com/repos/{repo}/{path}"))
            .header("Accept", "application/vnd.github+json");
        if let Some(t) = &self.token {
            req.bearer_auth(t)
        } else {
            req
        }
    }
    async fn project(&self, p: &Project, s: &mut Snapshot) -> Result<()> {
        let repo = &p.name;
        ensure!(repo_name(repo), "invalid GitHub owner/repository");
        if let Some(profile) = &p.profile {
            let props: Vec<Property> = json(self.request(repo, "properties/values")).await?;
            ensure!(
                props
                    .iter()
                    .any(|x| x.property_name == "xero_ops_profile"
                        && x.value.as_str() == Some(profile)),
                "repository profile mismatch"
            );
        }
        let mut branches = p
            .check
            .iter()
            .filter(|c| c.kind == Kind::Head)
            .map(|c| &c.branch);
        if let Some(branch) = branches.next() {
            ensure!(
                branches.all(|b| b == branch) && segment(branch),
                "head rules must use one branch"
            );
            let head: Branch = json(self.request(repo, &format!("branches/{branch}"))).await?;
            ensure!(valid_sha(&head.commit.sha), "invalid branch head");
            s.heads.insert(repo.clone(), head.commit.sha);
        }
        Ok(())
    }
    async fn latest(
        &self,
        repo: &str,
        c: &Check,
        sha: Option<&String>,
        now: Time,
    ) -> Result<Vec<Run>> {
        let file = c.workflow.as_deref().unwrap_or(&c.source);
        ensure!(
            segment(file) && (file.ends_with(".yml") || file.ends_with(".yaml")),
            "invalid workflow filename"
        );
        let event = if sha.is_some() {
            c.event.as_str()
        } else {
            "schedule"
        };
        let mut results = vec![];
        let limit = if c.kind == Kind::Weekly { 7 } else { 1 };
        for page in 1..=10 {
            let mut q = self
                .request(repo, &format!("actions/workflows/{file}/runs"))
                .query(&[("branch", c.branch.as_str()), ("event", event)])
                .query(&[("per_page", 100), ("page", page)]);
            if let Some(sha) = sha {
                q = q.query(&[("head_sha", sha)]);
            }
            let list: Runs = json(q).await?;
            let len = list.workflow_runs.len();
            let complete = page as usize * 100 >= list.total_count;
            ensure!(complete || len == 100, "incomplete runs page");
            for run in list.workflow_runs {
                if run.head_branch.as_deref() != Some(c.branch.as_str())
                    || run.event != event
                    || run.path != format!(".github/workflows/{file}")
                    || sha.is_some_and(|h| *h != run.head_sha)
                {
                    continue;
                }
                ensure!(
                    valid_sha(&run.head_sha) && run.created_at <= now,
                    "invalid run identity or time"
                );
                results.push(run);
            }
            if complete {
                break;
            }
            if sha.is_none()
                && results.last().is_some_and(|r| {
                    r.created_at < now - Duration::days(limit * c.goal.unwrap_or(1) + 7)
                })
            {
                break;
            }
            if page == 10 {
                bail!("run history exceeds GitHub pagination limit")
            }
        }
        results.sort_by_key(|r| std::cmp::Reverse((r.created_at, r.id, r.run_attempt)));
        Ok(results)
    }

    async fn jobs(&mut self, repo: &str, r: &Run) -> Result<Vec<Job>> {
        let key = (repo.to_owned(), r.id, r.run_attempt);
        if let Some(j) = self.jobs.get(&key) {
            return Ok(j.clone());
        }
        let mut rows = vec![];
        for page in 1..=10 {
            let list: Jobs = json(
                self.request(
                    repo,
                    &format!("actions/runs/{}/attempts/{}/jobs", r.id, r.run_attempt),
                )
                .query(&[("per_page", 100), ("page", page)]),
            )
            .await?;
            let n = list.jobs.len();
            rows.extend(list.jobs);
            if rows.len() == list.total_count {
                if self.jobs.len() >= 512 {
                    self.jobs.clear()
                }
                self.jobs.insert(key, rows.clone());
                return Ok(rows);
            }
            ensure!(
                n == 100 && rows.len() < list.total_count,
                "incomplete job list"
            );
        }
        bail!("job list truncated")
    }

    async fn check(&mut self, repo: &str, c: &Check, p: &Policy, s: &mut Snapshot) -> Result<()> {
        let sha = match c.kind {
            Kind::Candidate => match p.candidates.get(repo) {
                Some(h) => Some(h),
                None => return Ok(()),
            },
            Kind::Head => Some(s.heads.get(repo).context("missing head")?),
            _ => None,
        };
        let runs = self.latest(repo, c, sha, s.as_of).await?;
        let mut day = due_date(c, s.as_of);
        for _ in 0..c.goal.unwrap_or(1) {
            let row = if sha.is_some() {
                runs.first()
            } else {
                runs.iter().find(|r| r.created_at.date_naive() == day)
            };
            let Some(r) = row else { break };
            let (outcome, note) = match (r.status.as_str(), r.conclusion.as_deref()) {
                ("completed", Some("success")) => assess_jobs(&c.jobs, &self.jobs(repo, r).await?),
                ("completed", Some("failure" | "timed_out")) => {
                    (Outcome::Fail, "Workflow failed".to_string())
                }
                ("completed", _) => (
                    Outcome::Unknown,
                    "Cancelled, skipped or inconclusive".to_string(),
                ),
                _ => (Outcome::Pending, "Run in progress".to_string()),
            };
            s.records.push(Record {
                project: repo.into(),
                source: c.source.clone(),
                at: r.created_at,
                outcome,
                event: r.event.clone(),
                branch: c.branch.clone(),
                sha: Some(r.head_sha.clone()),
                run: Some(r.id),
                attempt: Some(r.run_attempt),
                note,
                synthetic: false,
            });
            if outcome != Outcome::Pass || sha.is_some() {
                break;
            }
            day -= Duration::days(if c.kind == Kind::Weekly { 7 } else { 1 });
        }
        Ok(())
    }
    pub async fn fetch(&mut self, p: &Policy) -> Snapshot {
        let mut s = Snapshot::empty();
        for item in &p.project {
            let repo = &item.name;
            let has_workflows = item
                .check
                .iter()
                .any(|c| c.kind != Kind::Fresh && c.event != "receipt");
            if has_workflows {
                if let Err(e) = self.project(item, &mut s).await {
                    s.errors.insert(repo.clone(), e.to_string());
                    continue;
                }
            }
            for c in &item.check {
                if c.event == "receipt" || c.kind == Kind::Fresh {
                    continue;
                }
                if let Err(e) = self.check(repo, c, p, &mut s).await {
                    s.errors
                        .insert(format!("{repo}:{}", c.source), e.to_string());
                }
            }
        }
        s
    }
}

fn assess_jobs(required: &[String], jobs: &[Job]) -> Decision {
    if jobs.is_empty()
        || !jobs
            .iter()
            .any(|j| j.conclusion.as_deref() == Some("success"))
    {
        return (Outcome::Unknown, "No successful jobs".into());
    }
    for name in required {
        let mut matching = jobs.iter().filter(|j| &j.name == name);
        if matching.next().and_then(|j| j.conclusion.as_deref()) != Some("success")
            || matching.next().is_some()
        {
            return (
                Outcome::Unknown,
                format!("Required job missing or not successful · {name}"),
            );
        }
    }
    let skipped = jobs
        .iter()
        .filter(|j| j.conclusion.as_deref() == Some("skipped"))
        .count();
    (
        Outcome::Pass,
        format!("Workflow passed · {skipped} skipped"),
    )
}

#[test]
fn required_job_must_actually_run() {
    let jobs = [
        Job {
            name: "summary".into(),
            conclusion: Some("success".into()),
        },
        Job {
            name: "stress".into(),
            conclusion: Some("skipped".into()),
        },
    ];
    assert_eq!(assess_jobs(&["summary".into()], &jobs).0, Outcome::Pass);
    assert_eq!(assess_jobs(&["stress".into()], &jobs).0, Outcome::Unknown);
    assert_eq!(assess_jobs(&["absent".into()], &jobs).0, Outcome::Unknown);
    assert!(!repo_name("org/../repo"));
    assert!(!segment(".."));
}
