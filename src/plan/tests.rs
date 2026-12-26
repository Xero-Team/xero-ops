use super::*;
use serde_json::json;

fn item(title: &str, dependencies: &[u64]) -> Item {
    serde_json::from_value(
        json!({"title":title,"start":"2027-01-01","end":"2027-01-02","depends_on":dependencies}),
    )
    .unwrap()
}
fn apply(w: &Workspace, command: Edit) -> Result<Workspace> {
    w.edit(
        Mutation {
            revision: w.revision,
            command,
        },
        "alex",
    )
}
fn board() -> Workspace {
    Workspace::new(["group/first", "org/second"])
}
fn batch(items: Vec<Item>) -> Edit {
    Edit::Import { project: 1, items }
}

#[test]
fn imports_are_atomic_and_resolve_dependencies_by_row() {
    let initial = board();
    for bad in [
        vec![item("a", &[2]), item("b", &[1])],
        vec![item("a", &[1])],
        vec![item("a", &[0])],
        vec![item("a", &[]), item(" a ", &[])],
        vec![item("a", &[]), item("b", &[3])],
        vec![item("a", &[]), item("b", &[1, 1])],
        vec![],
    ] {
        assert!(apply(&initial, batch(bad)).is_err());
        assert_eq!(initial.next_id, 3);
    }
    let next = apply(&initial, batch(vec![item("a", &[]), item("b", &[1])])).unwrap();
    assert_eq!(next.revision, 1);
    assert_eq!(next.tasks[1].item.depends_on, vec![next.tasks[0].id]);
    assert_eq!(next.changes[0].actor, "alex");
    assert!(apply(&next, batch(vec![item("A", &[])])).is_err());
    assert!(apply(&next, Edit::RemoveTask { id: 3 }).is_err());
    assert!(apply(
        &next,
        Edit::UpdateTask {
            id: 3,
            item: item("a", &[4])
        }
    )
    .is_err());
    assert!(apply(
        &next,
        Edit::CreateTask {
            project: 2,
            item: item("cross project", &[3])
        }
    )
    .is_err());
    assert!(next
        .edit(
            Mutation {
                revision: 0,
                command: Edit::RemoveTask { id: 4 }
            },
            "other"
        )
        .is_err());
    assert_eq!(
        apply(&next, Edit::RemoveTask { id: 4 })
            .unwrap()
            .tasks
            .len(),
        1
    );
}
#[test]
fn task_validation_matches_browser_and_cli() {
    let mut it = item("entry", &[]);
    it.milestone = true;
    assert!(it.validate().is_err());
    it.end = it.start;
    it.progress = 40;
    assert!(it.validate().is_err());
    it.status = Status::Active;
    it.validate().unwrap();
    it.progress = 100;
    assert!(it.validate().is_err());
    it.status = Status::Done;
    it.validate().unwrap();
    it.github = vec![12, 12];
    assert!(it.validate().is_err());
    it.github = vec![0];
    assert!(it.validate().is_err());
    it.github = vec![12];
    it.end = "1999-12-31".parse().unwrap();
    assert!(it.validate().is_err());
    let s = r#"{"title":"name","start":"2027-01-01","end":"2027-01-01","updated_by":"fake"}"#;
    assert!(serde_json::from_str::<Item>(s).is_err());
}
#[test]
fn archive_and_repository_links_have_invariants() {
    let mut row = item("A", &[]);
    row.github = vec![12];
    let w = apply(&board(), batch(vec![row])).unwrap();
    let mut fields = w.projects[0].fields.clone();
    let update = |fields| apply(&w, Edit::UpdateProject { id: 1, fields });
    fields.repo = "org/new".into();
    assert!(update(fields).is_err());
    let mut fields = w.projects[0].fields.clone();
    fields.archived = true;
    let archived = update(fields).unwrap();
    assert!(apply(&archived, batch(vec![item("New", &[])])).is_err());
    assert!(apply(&archived, Edit::RemoveTask { id: 3 }).is_err());
    assert!(apply(
        &archived,
        Edit::UpdateTask {
            id: 3,
            item: item("Archive", &[])
        }
    )
    .is_err());
    let new = |name: &str, repo: &str| {
        apply(
            &w,
            Edit::CreateProject {
                fields: ProjectInput {
                    name: name.into(),
                    repo: repo.into(),
                    ..Default::default()
                },
            },
        )
    };
    assert!(new("  FIRST", "").is_err());
    assert!(new("Third", "ORG/SECOND").is_err());
    assert!(new("Third", "https://example.org").is_err());
    assert!(new("Third", "").is_ok());
}
#[test]
fn restart_recovers_committed_data_and_blocks_second_writer() {
    let dir = std::env::temp_dir().join(format!(
        "xops-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let path = dir.join("board.json");
    let w = board();
    let mut db = Store::open(Some(path.clone()), w.clone()).unwrap();
    assert!(Store::open(Some(path.clone()), w.clone()).is_err());
    let next = apply(&w, batch(vec![item("Roadmap", &[])])).unwrap();
    db.commit(next.clone()).unwrap();
    assert!(db.commit(next).is_err());
    drop(db);
    let db = Store::open(Some(path.clone()), w).unwrap();
    assert_eq!(db.board.tasks[0].item.title, "Roadmap");
    assert_eq!(db.board.revision, 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    drop(db);
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn markdown_filters_checked_boxes_examples_and_scopes() {
    let input="# Plan\n```\n## Phase\n- [ ] Ignore\n```\n## Phase 1\n- [X] already done\n- [ ] new item\n### Step\n1. review\n- [ ] [里程碑] 确认 2027-02-01\n## Phase 2\n- [ ] not yet";
    let text = document::section(input, Some("phase")).unwrap();
    let first = "2027-01-01".parse().unwrap();
    let tasks = document::extract(&text, "test.md", first, 2, false).unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].end.to_string(), "2027-01-02");
    assert!(tasks[0].tentative && tasks[1].milestone && !tasks[1].tentative);
    let list = document::extract(&text, "test.md", first, 2, true).unwrap();
    assert_eq!(list[1].title, "review");
    assert_eq!(list.len(), 3);
    assert!(document::section(input, Some("unknown")).is_err());
}
#[test]
fn roadmap_table_ignores_completed_rows_and_estimates() {
    let text="| ID | Work | Status |\n|---|---|---|\n| **S1** | **Review.** Follow up #42 | Open |\n| S2 | Hidden | Done |\n| | subtotal | 5 |";
    let tasks = document::table(text, "doc", "2027-01-01".parse().unwrap(), 3).unwrap();
    assert_eq!(tasks.len(), 1);
    assert!(tasks[0].tentative);
    assert_eq!(tasks[0].title, "S1 · Review");
    assert!(tasks[0].note.contains("#42"));
    assert_eq!(tasks[0].end.to_string(), "2027-01-03");
}
#[test]
fn proposed_json_cannot_claim_confirmed_dates_or_skip_validation() {
    let json = r#"[{"title":"preview","start":"2027-05-01","end":"2027-05-04","tentative":false}]"#;
    assert!(document::parse_items(json).unwrap()[0].tentative);
    assert!(document::parse_items(&json.replace("false", "false,\"depends_on\":[1]")).is_err());
    assert!(document::parse_items(&json.replace("05-04", "04-01")).is_err());
    assert!(document::parse_items("{}").is_err());
    let wrapped = format!("```json\n{json}\n```");
    assert!(document::parse_items(&wrapped).is_ok());
}
#[test]
fn remote_sources_are_public_github_documents_only() {
    assert_eq!(
        document::github_url("https://github.com/a/b/blob/main/docs/plan.md")
            .unwrap()
            .as_str(),
        "https://raw.githubusercontent.com/a/b/main/docs/plan.md"
    );
    for candidate in [
        "http://github.com/a/b/blob/ref/file.md",
        "https://github.com/a/b/blob/x/../file.md",
        "https://github.com/a/b/blob/x/file.md?secret=true",
        "https://elsewhere.invalid/n",
        "https://github.com/a/b/blob/ref/file.zip",
    ] {
        assert!(document::github_url(candidate).is_err());
    }
}
