//! Thin, same-origin CLI for the same workspace the browser edits.
mod api;
use crate::{
    collect,
    plan::{self, document, Edit, Item, Mutation, ProjectInput, Status, Task, Workspace},
};
use anyhow::{bail, ensure, Context, Result};
use chrono::{NaiveDate, Utc};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Args)]
pub struct Connection {
    /// HTTPS dashboard origin. Also read from XERO_OPS_URL or the saved login.
    #[arg(long, global = true)]
    server: Option<String>,
    /// Owner-only Xero Ops session file
    #[arg(long, global = true)]
    session_file: Option<PathBuf>,
    /// Select a board by organization login or use personal (XERO_OPS_SPACE)
    #[arg(long, global = true)]
    space: Option<String>,
    /// Return machine-readable results
    #[arg(long, global = true)]
    pub json: bool,
}
#[derive(Subcommand)]
pub enum Commands {
    /// Pair this terminal with a signed-in browser
    Login {
        #[arg(long)]
        open: bool,
        /// Request a persistent, revocable device login. Requires browser confirmation.
        #[arg(long)]
        remember: bool,
        /// Friendly device name shown in the browser, e.g. "Office Mac"
        #[arg(long, requires = "remember")]
        device: Option<String>,
    },
    /// Save a verified board as the default for this login, or remove the default
    Use {
        /// An organization login, "personal" or an explicit org:NAME
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        workspace: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    /// Show the server, effective workspace, saved default and expiry
    Current,
    /// Print your current identity and session lifetime
    Whoami,
    /// List your available personal and organization boards
    Spaces,
    /// Revoke this terminal session
    Logout,
    /// Show GitHub issues, related PRs and roadmap statuses
    Board {
        project: Option<String>,
        /// Show only issues and PRs without a roadmap link
        #[arg(long)]
        unlinked: bool,
        /// Filter by same-repository ticket number
        #[arg(long)]
        number: Option<u64>,
    },
    /// List and edit planning projects
    #[command(subcommand)]
    Project(Projects),
    /// Manage tasks, milestones, document imports and Gantt views
    #[command(subcommand)]
    Plan(Plans),
    /// Prepare an offline document preview or local AI prompt without signing in
    Draft {
        /// Local UTF-8 path, '-' for stdin, or a public GitHub blob URL
        input: String,
        #[command(flatten)]
        options: ReadOptions,
    },
}
#[derive(Subcommand)]
pub enum Projects {
    List,
    /// Add a project to planning. This never creates a GitHub repository.
    #[command(alias = "create")]
    Add {
        name: String,
        #[arg(long, default_value = "")]
        repo: String,
        #[arg(long, default_value = "")]
        document: String,
        #[arg(long, default_value = "")]
        summary: String,
    },
    Edit {
        project: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        document: Option<String>,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long,action=clap::ArgAction::Set)]
        archived: Option<bool>,
    },
}
#[derive(Args)]
pub struct ReadOptions {
    /// Restrict Markdown to a heading matching this text
    #[arg(long)]
    section: Option<String>,
    /// Also accept numbered lists as work items
    #[arg(long)]
    numbered: bool,
    /// Read roadmap tables headed by ID and Work, such as S1, M1 or L1
    #[arg(long, conflicts_with_all=["numbered","prompt","from_json"])]
    table: bool,
    /// Override the provenance for an imported suggestion
    #[arg(long)]
    source: Option<String>,
    /// Suggested start for undated items
    #[arg(long)]
    start: Option<NaiveDate>,
    /// Calendar days per undated task
    #[arg(long, default_value_t = 2)]
    days: i64,
    /// Print the document and scheduling instructions for your own AI tool
    #[arg(long, conflicts_with = "from_json")]
    prompt: bool,
    /// Read an array of proposed tasks, for example from a local AI tool
    #[arg(long,conflicts_with_all=["section","numbered"])]
    from_json: bool,
}
#[derive(Args, Default)]
pub struct Changes {
    #[arg(long)]
    start: Option<NaiveDate>,
    #[arg(long)]
    end: Option<NaiveDate>,
    #[arg(long)]
    owner: Option<String>,
    #[arg(long, value_enum)]
    status: Option<Status>,
    #[arg(long)]
    progress: Option<u8>,
    #[arg(long)]
    note: Option<String>,
    /// Comma-separated task IDs or 'none' to clear
    #[arg(long)]
    after: Option<String>,
    /// Same-repository issue or PR numbers, comma separated or 'none'
    #[arg(long)]
    github: Option<String>,
    /// Provenance, such as a link to the roadmap section
    #[arg(long)]
    source: Option<String>,
    #[arg(long, num_args=0..=1, default_missing_value="true", require_equals=true)]
    milestone: Option<bool>,
    #[arg(long,num_args=0..=1,default_missing_value="true",require_equals=true)]
    tentative: Option<bool>,
}
#[derive(Subcommand)]
pub enum Plans {
    List {
        project: Option<String>,
    },
    /// Print a weekly timeline
    Gantt {
        project: Option<String>,
        #[arg(long)]
        start: Option<NaiveDate>,
        #[arg(long,default_value_t=12,value_parser=clap::value_parser!(u8).range(1..=52))]
        weeks: u8,
    },
    #[command(alias = "create")]
    Add {
        project: String,
        title: String,
        #[command(flatten)]
        fields: Changes,
    },
    Edit {
        id: u64,
        #[arg(long)]
        title: Option<String>,
        #[command(flatten)]
        fields: Changes,
    },
    /// Remove a task that has no dependents
    Remove {
        id: u64,
        #[arg(long)]
        yes: bool,
    },
    /// Preview document import. Pass --apply to commit the full batch.
    Import {
        project: String,
        /// Defaults to the project's configured public document
        input: Option<String>,
        #[command(flatten)]
        options: ReadOptions,
        #[arg(long, conflicts_with = "prompt")]
        apply: bool,
        /// Reject stale previews when committing
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Show recent changes, newest first
    History,
    /// Export a complete JSON snapshot
    Export,
}

fn print_json<T: Serialize>(data: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(data)?);
    Ok(())
}
fn resolve(w: &Workspace, project: &str) -> Result<u64> {
    if let Ok(n) = project.parse::<u64>() {
        if w.project(n).is_ok() {
            return Ok(n);
        }
    }
    let mut found = w.projects.iter().filter(|p| {
        plan::key(&p.fields.name) == plan::key(project)
            || (!p.fields.repo.is_empty() && p.fields.repo.eq_ignore_ascii_case(project))
    });
    let id = found.next().context("no such project")?.id;
    ensure!(found.next().is_none(), "ambiguous project, use numeric ID");
    Ok(id)
}
fn change(mut task: Item, fields: Changes) -> Result<Item> {
    if let Some(v) = fields.start {
        task.start = v
    }
    if let Some(v) = fields.milestone {
        task.milestone = v
    }
    if let Some(v) = fields.end {
        task.end = v
    } else if task.milestone {
        task.end = task.start
    }
    if let Some(v) = fields.owner {
        task.owner = v
    }
    if let Some(v) = fields.note {
        task.note = v
    }
    if let Some(v) = fields.tentative {
        task.tentative = v
    }
    if let Some(v) = fields.after {
        task.depends_on = if v == "none" {
            vec![]
        } else {
            v.split(',')
                .map(|s| s.trim().parse())
                .collect::<Result<Vec<u64>, _>>()
                .context("invalid --after list")?
        };
    }
    if let Some(v) = fields.source {
        task.source = v;
    }
    if let Some(v) = fields.github {
        task.github = if v == "none" {
            vec![]
        } else {
            v.split(',')
                .map(|s| s.trim().trim_start_matches('#').parse())
                .collect::<Result<Vec<u64>, _>>()
                .context("invalid --github list")?
        };
    }
    if let Some(v) = fields.status {
        task.status = v;
        if v == Status::Done {
            task.progress = 100
        } else if v == Status::Planned || task.progress == 100 {
            task.progress = 0
        }
    }
    if let Some(v) = fields.progress {
        task.progress = v;
        if fields.status.is_none() {
            if v == 100 {
                task.status = Status::Done
            } else if task.status == Status::Done || (v > 0 && task.status == Status::Planned) {
                task.status = Status::Active
            }
        }
    }
    task.validate()?;
    Ok(task)
}
fn today() -> NaiveDate {
    Utc::now().date_naive()
}

async fn draft(path: &str, opts: ReadOptions) -> Result<Option<Vec<Item>>> {
    if opts.from_json {
        let mut items = document::parse_items(&document::local(path)?)?;
        if let Some(source) = opts.source {
            for item in &mut items {
                item.source = source.clone();
                item.validate()?;
            }
        }
        return Ok(Some(items));
    }
    let (text, source) = document::read(path).await?;
    let source = opts.source.unwrap_or(source);
    let section = document::section(&text, opts.section.as_deref())?;
    let first = opts.start.unwrap_or_else(today);
    if opts.table {
        return Ok(Some(document::table(&section, &source, first, opts.days)?));
    }
    if opts.prompt {
        println!("{}", document::prompt(&section, &source, first)?);
        return Ok(None);
    }
    Ok(Some(document::extract(
        &section,
        &source,
        first,
        opts.days,
        opts.numbered,
    )?))
}

fn tasks<'a>(w: &'a Workspace, project: Option<&str>) -> Result<Vec<&'a Task>> {
    let id = project.map(|p| resolve(w, p)).transpose()?;
    let mut rows = w
        .tasks
        .iter()
        .filter(|t| id.is_none_or(|v| v == t.project))
        .collect::<Vec<_>>();
    rows.sort_by_key(|t| (t.project, t.item.start, t.id));
    Ok(rows)
}

fn list(
    w: &Workspace,
    project: Option<&str>,
    gantt: Option<(NaiveDate, u8)>,
    machine: bool,
) -> Result<()> {
    let rows = tasks(w, project)?;
    if machine {
        return print_json(&rows);
    }
    if let Some((start, weeks)) = gantt {
        print!("Week of    ");
        for n in 0..weeks {
            let d = start
                .checked_add_days(chrono::Days::new(u64::from(n) * 7))
                .context("date overflow")?;
            print!("{} ", d.format("%m/%d"));
        }
        println!();
    }
    for task in rows {
        let it = &task.item;
        print!("#{:<5}    ", task.id);
        if let Some((start, weeks)) = gantt {
            for n in 0..i64::from(weeks) {
                let a = (it.start - start).num_days();
                let b = (it.end - start).num_days();
                print!(
                    "{} ",
                    if b < n * 7 || a > n * 7 + 6 {
                        "     "
                    } else if it.milestone {
                        "  ◆  "
                    } else if it.tentative {
                        "░░░░░"
                    } else {
                        "━━━━━"
                    }
                );
            }
        }
        println!(
            "{}  {} → {}  {:>3}%  {:<8} {}{}  {}",
            w.project(task.project)?.fields.name,
            it.start,
            it.end,
            it.progress,
            it.status.label(),
            if it.tentative { "~ " } else { "" },
            it.title,
            it.owner
        );
    }
    Ok(())
}
pub async fn run(command: Commands, opt: Connection) -> Result<()> {
    let machine = opt.json;
    if let Commands::Draft { input, options } = command {
        if let Some(items) = draft(&input, options).await? {
            print_json(&items)?;
        }
        return Ok(());
    }
    let mut api = api::Api::open(opt, matches!(command, Commands::Login { .. }))?;
    let cmd = match command {
        Commands::Login {
            open,
            remember,
            device,
        } => return api.login(open, remember, device).await,
        Commands::Use { workspace, .. } => return api.set_default(workspace, machine).await,
        Commands::Current => return api.current(machine).await,
        Commands::Board {
            project,
            unlinked,
            number,
        } => {
            let mut board = api.relations().await?;
            if let Some(name) = project {
                board.projects.retain(|p| {
                    p.name.eq_ignore_ascii_case(&name)
                        || p.repo.eq_ignore_ascii_case(&name)
                        || p.id.to_string() == name
                });
                ensure!(board.projects.len() == 1, "no such or ambiguous project");
            }
            for p in &mut board.projects {
                p.cards.retain(|c| {
                    (!unlinked || c.plans.is_empty())
                        && number.is_none_or(|n| c.issue == Some(n) || c.pulls.contains_key(&n))
                });
            }
            if machine {
                return print_json(&board);
            }
            if board.demo {
                println!("Simulated data");
            }
            for p in board.projects {
                println!(
                    "{} · {} · {}{}",
                    p.name,
                    p.repo,
                    p.synced_at
                        .map(|t| t.to_rfc3339())
                        .unwrap_or_else(|| "not synced".into()),
                    if p.partial || p.failed {
                        " · incomplete"
                    } else {
                        ""
                    }
                );
                for c in &p.cards {
                    let mut parts = Vec::new();
                    if let Some(id) = c.issue {
                        let i = &p.entries[&id];
                        parts.push(format!("#{} [{}] {}", id, i.state.label(), i.title));
                    }
                    for (id, why) in &c.pulls {
                        let r = &p.entries[id];
                        parts.push(format!(
                            "PR #{} [{}{}] {}",
                            id,
                            r.state.label(),
                            if c.issue.is_some() {
                                format!(", {why:?}")
                            } else {
                                String::new()
                            },
                            r.title
                        ));
                    }
                    for id in c.plans.keys() {
                        let plan = &p.plans[id];
                        parts.push(format!(
                            "plan #{} [{} {}%] {}",
                            id,
                            plan.status.label(),
                            plan.progress,
                            plan.title
                        ));
                    }
                    println!("  {:<8}  {}", c.lane, parts.join("  ↔  "));
                }
            }
            return Ok(());
        }
        Commands::Whoami => return print_json(&api.whoami().await?),
        Commands::Spaces => {
            let identity = api.whoami().await?;
            let spaces = identity["spaces"]
                .as_array()
                .context("server does not support separate boards")?;
            if machine {
                return print_json(&spaces);
            }
            for s in spaces {
                println!(
                    "{}  {}  {}{}",
                    s["key"].as_str().unwrap_or(""),
                    s["kind"].as_str().unwrap_or(""),
                    s["name"].as_str().unwrap_or(""),
                    if api.is_default(s) { "  [default]" } else { "" }
                );
            }
            return Ok(());
        }
        Commands::Logout => return api.logout().await,
        other => other,
    };
    let w = api.board().await?;
    let edit = match cmd {
        Commands::Project(Projects::List) => {
            if machine {
                return print_json(&w.projects);
            }
            for p in &w.projects {
                let count = w.tasks.iter().filter(|t| t.project == p.id).count();
                println!(
                    "#{:<5} {}  {}  {} tasks{}",
                    p.id,
                    p.fields.name,
                    p.fields.repo,
                    count,
                    if p.fields.archived {
                        "  [archived]"
                    } else {
                        ""
                    }
                );
            }
            return Ok(());
        }
        Commands::Project(Projects::Add {
            name,
            repo,
            document,
            summary,
        }) => Edit::CreateProject {
            fields: ProjectInput {
                name,
                repo,
                document,
                summary,
                archived: false,
            },
        },
        Commands::Project(Projects::Edit {
            project,
            name,
            repo,
            document,
            summary,
            archived,
        }) => {
            let id = resolve(&w, &project)?;
            let old = w.project(id)?.fields.clone();
            Edit::UpdateProject {
                id,
                fields: ProjectInput {
                    name: name.unwrap_or(old.name),
                    repo: repo.unwrap_or(old.repo),
                    document: document.unwrap_or(old.document),
                    summary: summary.unwrap_or(old.summary),
                    archived: archived.unwrap_or(old.archived),
                },
            }
        }
        Commands::Plan(Plans::Export) => return print_json(&w),
        Commands::Plan(Plans::History) => return print_json(&w.changes),
        Commands::Plan(Plans::List { project }) => {
            return list(&w, project.as_deref(), None, machine)
        }
        Commands::Plan(Plans::Gantt {
            project,
            start,
            weeks,
        }) => {
            return list(
                &w,
                project.as_deref(),
                Some((start.unwrap_or_else(today), weeks)),
                machine,
            )
        }
        Commands::Plan(Plans::Add {
            project,
            title,
            fields,
        }) => {
            let day = fields.start.unwrap_or_else(today);
            let item = Item {
                title,
                start: day,
                end: day,
                owner: String::new(),
                status: Status::Planned,
                progress: 0,
                note: String::new(),
                depends_on: vec![],
                milestone: false,
                tentative: false,
                source: String::new(),
                github: vec![],
            };
            Edit::CreateTask {
                project: resolve(&w, &project)?,
                item: change(item, fields)?,
            }
        }
        Commands::Plan(Plans::Edit { id, title, fields }) => {
            let mut item = w
                .tasks
                .iter()
                .find(|t| t.id == id)
                .context("unknown task")?
                .item
                .clone();
            if let Some(title) = title {
                item.title = title;
            }
            Edit::UpdateTask {
                id,
                item: change(item, fields)?,
            }
        }
        Commands::Plan(Plans::Remove { id, yes }) => {
            ensure!(yes, "review the task, then repeat with --yes");
            Edit::RemoveTask { id }
        }
        Commands::Plan(Plans::Import {
            project,
            input,
            options,
            apply,
            revision,
        }) => {
            let id = resolve(&w, &project)?;
            ensure!(
                revision.is_none_or(|v| v == w.revision),
                "revision_conflict"
            );
            let path = input.unwrap_or_else(|| w.project(id).unwrap().fields.document.clone());
            ensure!(
                !path.is_empty(),
                "provide a document or set one on the project"
            );
            let Some(items) = draft(&path, options).await? else {
                return Ok(());
            };
            if items.is_empty() {
                if apply {
                    bail!("nothing to import")
                }
                eprintln!("No outstanding items found. Nothing was changed.");
                return print_json(&items);
            }
            let op = Edit::Import {
                project: id,
                items: items.clone(),
            };
            if !apply {
                w.edit(
                    Mutation {
                        revision: w.revision,
                        command: op,
                    },
                    "preview",
                )?;
                eprintln!("Preview only · {} new tasks · project #{id} · revision {}. Review before --apply.",items.len(),w.revision);
                return print_json(&items);
            }
            op
        }
        _ => unreachable!(),
    };
    let current = api
        .save(Mutation {
            revision: w.revision,
            command: edit,
        })
        .await?;
    if machine {
        return print_json(&current);
    }
    if let Some(event) = current.changes.front() {
        println!(
            "Saved revision {} · {} · project #{} · {}",
            current.revision, event.action, event.project, event.title
        );
        for task in current.tasks.iter().filter(|t| t.id >= w.next_id) {
            println!("#{} {}", task.id, task.item.title);
        }
    }
    Ok(())
}
