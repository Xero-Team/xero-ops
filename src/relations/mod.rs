//! Join public GitHub metadata to a private, independently editable roadmap.
//! The release gate never reads this data.
use crate::{
    collect,
    plan::{Status, Workspace},
    Time,
};
use anyhow::{ensure, Result};
use chrono::{NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub mod fetch;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Issue,
    Pull,
    Unknown,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    Draft,
    Closed,
    Merged,
    Unknown,
}
impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Closed => "closed",
            Self::Merged => "merged",
            Self::Unknown => "unknown",
        }
    }
    fn live(self) -> bool {
        matches!(self, Self::Open | Self::Draft)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ticket {
    pub number: u64,
    pub title: String,
    pub kind: Kind,
    pub state: State,
    pub updated_at: Option<Time>,
    #[serde(skip)]
    pub references: BTreeSet<u64>,
}
#[derive(Clone, Default)]
pub struct Snapshot {
    pub entries: BTreeMap<u64, Ticket>,
    pub synced_at: Option<Time>,
    pub partial: bool,
    pub failed: bool,
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub at: Option<Time>,
    pub links: BTreeMap<String, Vec<(u64, u64)>>,
}
impl Evidence {
    pub fn read(path: &Path) -> Result<Self> {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= 1_048_576,
            "invalid link evidence file"
        );
        let evidence: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        ensure!(
            evidence
                .at
                .is_some_and(|at| at <= Utc::now() + chrono::Duration::minutes(5))
                && evidence
                    .links
                    .iter()
                    .all(|(repo, edges)| collect::repo_name(repo)
                        && edges.len() <= 5000
                        && edges.iter().all(|&(i, p)| i != p
                            && i > 0
                            && p > 0
                            && i < 1_000_000_000
                            && p < 1_000_000_000)),
            "invalid link evidence"
        );
        Ok(evidence)
    }
}
#[derive(Default, Clone)]
pub struct Feed {
    pub samples: BTreeMap<String, Snapshot>,
    pub evidence: Evidence,
    pub demo: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Reference,
    Document,
    Manual,
    Github,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub id: u64,
    pub title: String,
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub status: Status,
    pub progress: u8,
    pub tentative: bool,
    pub milestone: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Card {
    pub issue: Option<u64>,
    pub pulls: BTreeMap<u64, Basis>,
    pub plans: BTreeMap<u64, Basis>,
    pub lane: String,
}
#[derive(Serialize, Deserialize)]
pub struct Project {
    pub id: u64,
    pub name: String,
    pub repo: String,
    pub document: String,
    pub archived: bool,
    pub synced_at: Option<Time>,
    pub links_at: Option<Time>,
    pub partial: bool,
    pub failed: bool,
    pub entries: BTreeMap<u64, Ticket>,
    pub plans: BTreeMap<u64, Plan>,
    pub cards: Vec<Card>,
}
#[derive(Serialize, Deserialize)]
pub struct Board {
    pub revision: u64,
    pub demo: bool,
    pub projects: Vec<Project>,
}
impl Board {
    pub fn build(w: &Workspace, feed: &Feed) -> Self {
        let projects = w
            .projects
            .iter()
            .map(|p| {
                let repo = &p.fields.repo;
                let key = repo.to_ascii_lowercase();
                let mut snap = feed.samples.get(&key).cloned().unwrap_or_default();
                let edges = feed
                    .evidence
                    .links
                    .iter()
                    .find(|(r, _)| r.eq_ignore_ascii_case(repo))
                    .map(|(_, v)| v);
                let mut plans = BTreeMap::new();
                let mut direct: BTreeMap<u64, BTreeMap<u64, Basis>> = BTreeMap::new();
                let mut orphan = Vec::new();
                for t in w.tasks.iter().filter(|t| t.project == p.id) {
                    let it = &t.item;
                    plans.insert(
                        t.id,
                        Plan {
                            id: t.id,
                            title: it.title.clone(),
                            start: it.start,
                            end: it.end,
                            status: it.status,
                            progress: it.progress,
                            tentative: it.tentative,
                            milestone: it.milestone,
                        },
                    );
                    let mut linked = false;
                    if !repo.is_empty() {
                        for n in fetch::numbers(&format!("{}\n{}", it.title, it.note), repo) {
                            if snap.entries.contains_key(&n) {
                                linked = true;
                                direct.entry(n).or_default().insert(
                                    t.id,
                                    if it.source.is_empty() {
                                        Basis::Reference
                                    } else {
                                        Basis::Document
                                    },
                                );
                            }
                        }
                    }
                    for &n in &it.github {
                        linked = true;
                        snap.entries.entry(n).or_insert_with(|| Ticket {
                            number: n,
                            title: String::new(),
                            kind: Kind::Unknown,
                            state: State::Unknown,
                            updated_at: None,
                            references: BTreeSet::new(),
                        });
                        direct.entry(n).or_default().insert(t.id, Basis::Manual);
                    }
                    if !linked {
                        orphan.push(t.id);
                    }
                }
                let mut by_issue: BTreeMap<u64, BTreeMap<u64, Basis>> = BTreeMap::new();
                for ticket in snap.entries.values() {
                    if ticket.kind == Kind::Pull {
                        for &n in &ticket.references {
                            if snap.entries.get(&n).is_some_and(|e| e.kind == Kind::Issue) {
                                by_issue
                                    .entry(n)
                                    .or_default()
                                    .insert(ticket.number, Basis::Reference);
                            }
                        }
                    }
                }
                for &(i, pull) in edges.into_iter().flatten() {
                    if snap.entries.get(&i).is_some_and(|e| e.kind == Kind::Issue)
                        && snap
                            .entries
                            .get(&pull)
                            .is_some_and(|e| e.kind == Kind::Pull)
                    {
                        by_issue.entry(i).or_default().insert(pull, Basis::Github);
                    }
                }
                let mut cards = Vec::new();
                let mut used = BTreeSet::new();
                let mut ordered = snap.entries.values().collect::<Vec<_>>();
                ordered
                    .sort_by_key(|e| std::cmp::Reverse((e.state.live(), e.updated_at, e.number)));
                for e in &ordered {
                    let id = e.number;
                    if e.kind == Kind::Pull {
                        continue;
                    }
                    let prs = by_issue.remove(&id).unwrap_or_default();
                    let mut linked = direct.get(&id).cloned().unwrap_or_default();
                    for pr in prs.keys() {
                        used.insert(*pr);
                        if let Some(other) = direct.get(pr) {
                            for (&k, &v) in other {
                                let slot = linked.entry(k).or_insert(v);
                                *slot = (*slot).max(v);
                            }
                        }
                    }
                    if !e.state.live()
                        && linked.is_empty()
                        && !prs.keys().any(|p| snap.entries[p].state.live())
                    {
                        continue;
                    }
                    cards.push(Card {
                        issue: Some(id),
                        pulls: prs,
                        plans: linked,
                        lane: String::new(),
                    });
                }
                for e in ordered {
                    if e.kind != Kind::Pull || used.contains(&e.number) {
                        continue;
                    }
                    let linked = direct.get(&e.number).cloned().unwrap_or_default();
                    if !e.state.live() && linked.is_empty() {
                        continue;
                    }
                    cards.push(Card {
                        issue: None,
                        pulls: BTreeMap::from([(e.number, Basis::Reference)]),
                        plans: linked,
                        lane: String::new(),
                    });
                }
                for id in orphan {
                    cards.push(Card {
                        issue: None,
                        pulls: BTreeMap::new(),
                        plans: BTreeMap::from([(id, Basis::Manual)]),
                        lane: String::new(),
                    });
                }
                let mut visible = BTreeSet::new();
                for c in &mut cards {
                    visible.extend(c.issue);
                    visible.extend(c.pulls.keys().copied());
                    let issue = c.issue.map(|n| snap.entries[&n].state);
                    let open_pr = c.pulls.keys().any(|n| snap.entries[n].state.live());
                    let merged = c
                        .pulls
                        .keys()
                        .any(|n| snap.entries[n].state == State::Merged);
                    let active = c
                        .plans
                        .keys()
                        .any(|n| matches!(plans[n].status, Status::Active | Status::Blocked));
                    let done = !c.plans.is_empty()
                        && c.plans.keys().all(|n| plans[n].status == Status::Done);
                    c.lane = if issue == Some(State::Closed)
                        || (issue.is_none() && !open_pr && (!c.pulls.is_empty() || done))
                    {
                        "closed"
                    } else if open_pr || merged || active {
                        "working"
                    } else if !c.plans.is_empty() {
                        "planned"
                    } else {
                        "inbox"
                    }
                    .into();
                }
                snap.entries.retain(|id, _| visible.contains(id));
                Project {
                    id: p.id,
                    name: p.fields.name.clone(),
                    repo: repo.clone(),
                    archived: p.fields.archived,
                    document: p.fields.document.clone(),
                    partial: snap.partial,
                    failed: snap.failed,
                    synced_at: snap.synced_at,
                    links_at: edges.and(feed.evidence.at),
                    entries: snap.entries,
                    plans,
                    cards,
                }
            })
            .collect();
        Self {
            revision: w.revision,
            demo: feed.demo,
            projects,
        }
    }
}
impl Feed {
    pub fn demo() -> Self {
        let mut feed = Self {
            demo: true,
            ..Default::default()
        };
        for (repo, rows) in [
            (
                "zero-kernel/nilix",
                vec![
                    (12, Kind::Issue, State::Closed, "主分支结果检查", 0),
                    (13, Kind::Pull, State::Merged, "核对 CI 提交号", 12),
                    (16, Kind::Issue, State::Open, "补充回归测试", 0),
                    (17, Kind::Pull, State::Draft, "添加回归测试用例", 16),
                    (19, Kind::Issue, State::Open, "完善开发文档", 0),
                ],
            ),
            (
                "xero-team/zpdf",
                vec![
                    (18, Kind::Issue, State::Open, "复核平台差异", 0),
                    (22, Kind::Pull, State::Open, "更新验证流程", 18),
                ],
            ),
        ] {
            let mut snap = Snapshot {
                synced_at: Some(Utc::now()),
                ..Default::default()
            };
            for (n, kind, state, title, reference) in rows {
                let references = if reference > 0 {
                    BTreeSet::from([reference])
                } else {
                    BTreeSet::new()
                };
                snap.entries.insert(
                    n,
                    Ticket {
                        number: n,
                        title: title.into(),
                        kind,
                        state,
                        updated_at: Some(Utc::now()),
                        references,
                    },
                );
            }
            feed.samples.insert(repo.into(), snap);
        }
        feed.evidence = Evidence {
            at: Some(Utc::now()),
            links: BTreeMap::from([("zero-kernel/nilix".into(), vec![(12, 13)])]),
        };
        feed
    }
}
