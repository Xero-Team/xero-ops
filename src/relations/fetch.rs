//! Public metadata only. The board never uses the OAuth grant or a Bot credential.
use super::*;
use crate::collect::json;
use reqwest::Client;
use std::time::Duration;

#[derive(Deserialize)]
struct Raw {
    number: u64,
    title: String,
    body: Option<String>,
    repository_url: String,
    state: String,
    updated_at: Time,
    draft: Option<bool>,
    pull_request: Option<Pull>,
}
#[derive(Deserialize)]
struct Pull {
    merged_at: Option<Time>,
}

fn number(s: &str) -> Option<u64> {
    let len = s.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=9).contains(&len)
        || s.starts_with('0')
        || s[len..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    s[..len].parse().ok()
}
/// Extract only same-repository references. Do not interpret arbitrary words as matches.
pub(super) fn numbers(text: &str, repo: &str) -> BTreeSet<u64> {
    let mut found = BTreeSet::new();
    let name = repo.to_ascii_lowercase();
    let base = format!("https://github.com/{name}/");
    let mut fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence || trimmed.starts_with('>') {
            continue;
        }
        for piece in line.split('`').step_by(2) {
            let s = piece.to_ascii_lowercase();
            for (i, _) in s.match_indices('#') {
                let before = &s[..i];
                let raw = before
                    .rsplit(|c: char| !c.is_ascii_alphanumeric() && !"/._-".contains(c))
                    .next()
                    .unwrap_or("");
                if !raw.is_empty() && raw != name {
                    continue;
                }
                if before.ends_with(['\\', '&', '#']) {
                    continue;
                }
                if let Some(n) = number(&s[i + 1..]) {
                    found.insert(n);
                }
            }
            for (idx, _) in s.match_indices(&base) {
                if s[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || "/?=&.".contains(c))
                {
                    continue;
                }
                let tail = &s[idx + base.len()..];
                if let Some(n) = tail
                    .strip_prefix("issues/")
                    .or_else(|| tail.strip_prefix("pull/"))
                    .and_then(number)
                {
                    found.insert(n);
                }
            }
        }
        if found.len() > 32 {
            break;
        }
    }
    found.into_iter().take(32).collect()
}
impl Raw {
    fn ticket(self, repo: &str) -> Result<Ticket> {
        ensure!(
            self.repository_url
                .eq_ignore_ascii_case(&format!("https://api.github.com/repos/{repo}"))
                && self.number > 0
                && self.number < 1_000_000_000,
            "repository mismatch"
        );
        let kind = if self.pull_request.is_some() {
            Kind::Pull
        } else {
            Kind::Issue
        };
        let state = match self.state.as_str() {
            "open" if kind == Kind::Pull && self.draft == Some(true) => State::Draft,
            "open" => State::Open,
            "closed" if self.pull_request.is_some_and(|pr| pr.merged_at.is_some()) => State::Merged,
            "closed" => State::Closed,
            _ => State::Unknown,
        };
        let references = if kind == Kind::Pull {
            numbers(
                &format!("{}\n{}", self.title, self.body.unwrap_or_default()),
                repo,
            )
        } else {
            BTreeSet::new()
        };
        Ok(Ticket {
            number: self.number,
            title: self
                .title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(256)
                .collect(),
            kind,
            state,
            updated_at: Some(self.updated_at),
            references,
        })
    }
}

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!("xero-ops-board/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()?)
}
pub async fn repository(http: &Client, repo: &str) -> Result<Snapshot> {
    ensure!(collect::repo_name(repo), "invalid repository");
    let mut out = Snapshot::default();
    for state in ["open", "closed"] {
        // Bound the cost of anonymous public collection independently of the release gate.
        let max = if state == "open" { 2 } else { 1 };
        for page in 1..=max {
            let url=format!("https://api.github.com/repos/{repo}/issues?state={state}&sort=updated&direction=desc&per_page=100&page={page}");
            let rows: Vec<Raw> = match json(
                http.get(url)
                    .header("Accept", "application/vnd.github+json"),
            )
            .await
            {
                Ok(rows) => rows,
                Err(e) if state == "open" && page == 1 => return Err(e),
                Err(_) => {
                    out.partial = true;
                    break;
                }
            };
            let count = rows.len();
            for raw in rows {
                let ticket = raw.ticket(repo)?;
                out.entries.insert(ticket.number, ticket);
            }
            if count < 100 {
                break;
            }
            if page == max && state == "open" {
                out.partial = true;
            }
        }
    }
    out.synced_at = Some(Utc::now());
    Ok(out)
}
