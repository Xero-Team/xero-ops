//! A revisioned, single-writer project workspace, independent of the CI collector.
use crate::{collect, Time};
use anyhow::{ensure, Context, Result};
use chrono::{Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub mod document;
#[cfg(test)]
mod tests;

const LIMIT: usize = 128;
const MAX_TASKS: usize = 4000;
pub const BATCH: usize = 64;
const MAX_FILE: usize = 16 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct ProjectInput {
    pub name: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub document: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Project {
    pub id: u64,
    #[serde(flatten)]
    pub fields: ProjectInput,
}

#[derive(Debug, Copy, Clone, Serialize, Deserialize, Default, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Planned,
    Active,
    Blocked,
    Done,
}
impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Active => "active",
            Self::Blocked => "blocked",
            Self::Done => "done",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub title: String,
    pub start: NaiveDate,
    pub end: NaiveDate,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub progress: u8,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub milestone: bool,
    #[serde(default)]
    pub tentative: bool,
    #[serde(default)]
    pub depends_on: Vec<u64>,
    #[serde(default)]
    pub source: String,
    /// Explicit issue and PR links, always scoped to the project's repository.
    #[serde(default)]
    pub github: Vec<u64>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Task {
    pub id: u64,
    pub project: u64,
    #[serde(flatten)]
    pub item: Item,
    pub updated_at: Time,
    pub updated_by: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Activity {
    pub at: Time,
    pub actor: String,
    pub action: String,
    pub project: u64,
    pub title: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub revision: u64,
    pub next_id: u64,
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    pub changes: VecDeque<Activity>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mutation {
    pub revision: u64,
    pub command: Edit,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    CreateProject { fields: ProjectInput },
    UpdateProject { id: u64, fields: ProjectInput },
    CreateTask { project: u64, item: Item },
    UpdateTask { id: u64, item: Item },
    RemoveTask { id: u64 },
    Import { project: u64, items: Vec<Item> },
}

pub fn text(value: &str, min: usize, max: usize, block: bool) -> bool {
    let n = value.trim().chars().count();
    (min..=max).contains(&n)
        && value.chars().count() <= max
        && value
            .chars()
            .all(|c| !c.is_control() || (block && matches!(c, '\n' | '\r' | '\t')))
}
pub fn key(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl ProjectInput {
    pub fn validate(&self) -> Result<()> {
        ensure!(text(&self.name, 1, 72, false), "invalid_project_name");
        ensure!(text(&self.summary, 0, 500, true), "invalid_summary");
        ensure!(
            self.repo.is_empty() || collect::repo_name(&self.repo),
            "invalid_repo"
        );
        if !self.document.is_empty() {
            document::github_url(&self.document)?;
        }
        Ok(())
    }
}
impl Item {
    pub fn validate(&self) -> Result<()> {
        ensure!(text(&self.title, 1, 144, false), "invalid_title");
        ensure!(
            text(&self.note, 0, 1400, true) && text(&self.owner, 0, 64, false),
            "invalid_detail"
        );
        ensure!(text(&self.source, 0, 500, false), "invalid_source");
        ensure!(
            self.github.len() <= 32
                && self.github.iter().all(|n| (1..=999_999_999).contains(n))
                && self.github.iter().collect::<HashSet<_>>().len() == self.github.len(),
            "invalid_github"
        );
        ensure!(
            (2000..=2100).contains(&self.start.year())
                && self.end.year() <= 2100
                && self.start <= self.end
                && (self.end - self.start).num_days() <= 3660,
            "invalid_dates"
        );
        ensure!(
            !self.milestone || self.start == self.end,
            "milestone_one_day"
        );
        ensure!(
            self.progress <= 100
                && (self.progress == 100) == (self.status == Status::Done)
                && (self.status != Status::Planned || self.progress == 0),
            "invalid_progress"
        );
        ensure!(
            self.depends_on.len() <= 32
                && self.depends_on.iter().collect::<HashSet<_>>().len() == self.depends_on.len(),
            "invalid_dependency"
        );
        Ok(())
    }
}

impl Workspace {
    pub fn new<'a>(repos: impl IntoIterator<Item = &'a str>) -> Self {
        let mut board = Self {
            revision: 0,
            next_id: 1,
            projects: vec![],
            tasks: vec![],
            changes: VecDeque::new(),
        };
        for repo in repos {
            let Some((_, name)) = repo.split_once('/') else {
                continue;
            };
            if !collect::repo_name(repo) {
                continue;
            }
            let name = if board
                .projects
                .iter()
                .any(|p| key(&p.fields.name) == key(name))
            {
                repo
            } else {
                name
            };
            let path = match repo {
                "Zero-kernel/Nilix" => concat!(
                    "https://github.com/Zero-kernel/",
                    "Nilix-docs/blob/main/future-roadmap-2026-12-22.md"
                ),
                "Xero-Team/zpdf" => {
                    "https://github.com/Xero-Team/zpdf/blob/main/docs/planning/ROADMAP.md"
                }
                _ => "",
            };
            board.projects.push(Project {
                id: board.next_id,
                fields: ProjectInput {
                    name: name.into(),
                    repo: repo.into(),
                    document: path.into(),
                    ..Default::default()
                },
            });
            board.next_id += 1;
        }
        board
    }

    pub fn example(mut self, today: NaiveDate) -> Result<Self> {
        for (i, p) in self.projects.clone().iter().take(2).enumerate() {
            let specs = if i == 0 {
                vec![
                    (
                        "核对候选提交与主分支 CI",
                        -12,
                        -2,
                        "done",
                        100,
                        false,
                        vec![12],
                    ),
                    ("修复回归并补充验证", -3, 14, "active", 45, false, vec![16]),
                    ("连续四周扩展测试", 15, 42, "planned", 0, false, vec![]),
                    ("签名与发行说明", 43, 56, "planned", 0, false, vec![]),
                    ("版本发布评审", 60, 60, "planned", 0, true, vec![]),
                ]
            } else {
                vec![
                    ("核对平台兼容性", -6, 9, "blocked", 30, false, vec![18]),
                    ("完成导出回归测试", 10, 30, "planned", 0, false, vec![]),
                    ("候选版本复核", 32, 32, "planned", 0, true, vec![]),
                ]
            };
            let items=specs.into_iter().enumerate().map(|(index,(title,a,b,status,progress,milestone,github))| {
                let dep=if index>0 {vec![index]} else {vec![]};
                serde_json::from_value(serde_json::json!({
                    "title": title,"start": today+chrono::Duration::days(a),
                    "end":today+chrono::Duration::days(b),"status": status,"progress":progress,
                    "milestone":milestone,"tentative":a>0,"github":github,"depends_on":dep,
                    "note":"离线演示 · Simulated data"
                }))
            }).collect::<Result<Vec<Item>,_>>()?;
            self = self.edit(
                Mutation {
                    revision: self.revision,
                    command: Edit::Import {
                        project: p.id,
                        items,
                    },
                },
                "demo",
            )?;
        }
        Ok(self)
    }
    pub fn project(&self, id: u64) -> Result<&Project> {
        self.projects
            .iter()
            .find(|p| p.id == id)
            .context("unknown_project")
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.projects.len() <= LIMIT
                && self.tasks.len() <= MAX_TASKS
                && self.changes.len() <= 100,
            "workspace_limit"
        );
        let mut names = HashSet::new();
        let mut ids = HashSet::new();
        let mut repos = HashSet::new();
        for p in &self.projects {
            p.fields.validate()?;
            ensure!(
                ids.insert(p.id) && names.insert(key(&p.fields.name)),
                "duplicate_project"
            );
            ensure!(
                p.fields.repo.is_empty() || repos.insert(key(&p.fields.repo)),
                "duplicate_repo"
            );
        }
        let mut entries = BTreeMap::new();
        for t in &self.tasks {
            t.item.validate()?;
            let project = self.project(t.project)?;
            ensure!(
                t.item.github.is_empty() || !project.fields.repo.is_empty(),
                "invalid_github"
            );
            ensure!(ids.insert(t.id), "duplicate_id");
            entries.insert(t.id, t);
        }
        ensure!(
            self.next_id > 0
                && self.next_id < 9_000_000_000_000_000
                && ids.iter().all(|&id| id > 0 && id < self.next_id),
            "invalid_id"
        );
        // Kahn's algorithm keeps validation stack usage bounded on long task chains.
        let mut incoming = BTreeMap::new();
        let mut outgoing: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        let mut queue = VecDeque::new();
        for t in &self.tasks {
            if t.item.depends_on.is_empty() {
                queue.push_back(t.id);
            }
            incoming.insert(t.id, t.item.depends_on.len());
            for dep in &t.item.depends_on {
                ensure!(
                    entries.get(dep).is_some_and(|x| x.project == t.project),
                    "invalid_dependency"
                );
                outgoing.entry(*dep).or_default().push(t.id);
            }
        }
        let mut visited = 0;
        while let Some(id) = queue.pop_front() {
            visited += 1;
            if let Some(children) = outgoing.get(&id) {
                for child in children {
                    let n = incoming.get_mut(child).context("invalid_dependency")?;
                    *n -= 1;
                    if *n == 0 {
                        queue.push_back(*child);
                    }
                }
            }
        }
        ensure!(visited == self.tasks.len(), "cyclic_dependency");
        Ok(())
    }

    pub fn edit(&self, change: Mutation, actor: &str) -> Result<Self> {
        ensure!(change.revision == self.revision, "revision_conflict");
        let mut next = self.clone();
        let now = Utc::now();
        let (action, project, title) = match change.command {
            Edit::CreateProject { mut fields } => {
                fields.name = fields.name.trim().to_owned();
                let id = next.next_id;
                next.next_id += 1;
                let title = fields.name.clone();
                next.projects.push(Project { id, fields });
                ("project_created", id, title)
            }
            Edit::UpdateProject { id, mut fields } => {
                fields.name = fields.name.trim().to_owned();
                let p = next
                    .projects
                    .iter_mut()
                    .find(|p| p.id == id)
                    .context("unknown_project")?;
                let title = fields.name.clone();
                ensure!(
                    p.fields.repo.eq_ignore_ascii_case(&fields.repo)
                        || !self
                            .tasks
                            .iter()
                            .any(|t| t.project == id && !t.item.github.is_empty()),
                    "repo_has_links"
                );
                p.fields = fields;
                ("project_changed", id, title)
            }
            Edit::CreateTask { project, item } => {
                let name = item.title.clone();
                next.add(project, item, actor, now)?;
                ("task_created", project, name)
            }
            Edit::UpdateTask { id, mut item } => {
                let task = next
                    .tasks
                    .iter_mut()
                    .find(|t| t.id == id)
                    .context("unknown_task")?;
                ensure!(!self.project(task.project)?.fields.archived, "archived");
                item.title = item.title.trim().to_owned();
                task.item = item;
                task.updated_by = actor.to_owned();
                task.updated_at = now;
                ("task_changed", task.project, task.item.title.clone())
            }
            Edit::RemoveTask { id } => {
                ensure!(
                    !self.tasks.iter().any(|t| t.item.depends_on.contains(&id)),
                    "task_has_dependents"
                );
                let pos = next
                    .tasks
                    .iter()
                    .position(|t| t.id == id)
                    .context("unknown_task")?;
                let task = next.tasks.remove(pos);
                ensure!(!self.project(task.project)?.fields.archived, "archived");
                ("task_removed", task.project, task.item.title)
            }
            Edit::Import { project, items } => {
                let n = items.len();
                ensure!((1..=BATCH).contains(&n), "invalid_batch");
                let mut titles: HashSet<String> = self
                    .tasks
                    .iter()
                    .filter(|t| t.project == project)
                    .map(|t| key(&t.item.title))
                    .collect();
                let first_id = next.next_id;
                for mut item in items {
                    ensure!(titles.insert(key(&item.title)), "duplicate_task");
                    // Import dependencies refer to 1-based rows of this batch, never database IDs.
                    for dep in &mut item.depends_on {
                        ensure!(*dep > 0 && *dep <= n as u64, "invalid_dependency");
                        *dep = first_id + *dep - 1;
                    }
                    next.add(project, item, actor, now)?;
                }
                ("tasks_imported", project, n.to_string())
            }
        };
        next.changes.push_front(Activity {
            at: now,
            actor: actor.into(),
            action: action.into(),
            project,
            title,
        });
        next.changes.truncate(100);
        next.revision = self.revision.checked_add(1).context("workspace_limit")?;
        next.validate()?;
        Ok(next)
    }

    fn add(&mut self, project: u64, mut item: Item, actor: &str, at: Time) -> Result<()> {
        ensure!(!self.project(project)?.fields.archived, "archived");
        item.title = item.title.trim().to_owned();
        self.tasks.push(Task {
            id: self.next_id,
            project,
            item,
            updated_at: at,
            updated_by: actor.into(),
        });
        self.next_id += 1;
        Ok(())
    }
}

// Only one process owns the file. An acknowledged revision is visible after rename.
pub struct Store {
    pub board: Workspace,
    path: Option<PathBuf>,
    _lock: Option<File>,
}
impl Store {
    pub fn open(path: Option<PathBuf>, initial: Workspace) -> Result<Self> {
        let Some(path) = path else {
            initial.validate()?;
            return Ok(Self {
                board: initial,
                path: None,
                _lock: None,
            });
        };
        let parent = directory(&path);
        fs::create_dir_all(parent)?;
        let mut opts = OpenOptions::new();
        opts.create(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let lock = opts.open(path.with_extension("ops-lock"))?;
        lock.try_lock().context("workspace already open")?;
        let board = if path.try_exists()? {
            ensure!(
                path.symlink_metadata()?.is_file() && path.metadata()?.len() <= MAX_FILE as u64,
                "invalid workspace file"
            );
            serde_json::from_slice(&fs::read(&path)?).context("read workspace")?
        } else {
            initial
        };
        board.validate()?;
        if !path.try_exists()? {
            atomic_write(&path, &serde_json::to_vec(&board)?)?;
        }
        Ok(Self {
            board,
            path: Some(path),
            _lock: Some(lock),
        })
    }
    pub fn commit(&mut self, next: Workspace) -> Result<()> {
        ensure!(
            self.board.revision.checked_add(1) == Some(next.revision),
            "revision_conflict"
        );
        if let Some(path) = &self.path {
            let bytes = serde_json::to_vec(&next)?;
            ensure!(bytes.len() <= MAX_FILE, "workspace_limit");
            atomic_write(path, &bytes)?;
        }
        self.board = next;
        Ok(())
    }
}
fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = directory(path);
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".xero-write-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let written = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}
