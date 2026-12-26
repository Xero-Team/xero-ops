use super::*;
fn workspace() -> Workspace {
    Workspace::new(["Zero-kernel/Nilix", "Xero-Team/zpdf"])
        .example(Utc::now().date_naive())
        .unwrap()
}
#[test]
fn reference_detection_ignores_foreign_repos_and_code() {
    let input="review #12, x/R#13, someone/r#14, `#15`\n```\n#16\n```\n> #17\nhttps://github.com/X/r/issues/18 and https://github.com/X/r/pull/19\n[issue #24](https://github.com/x/r/issues/24)\nx/r2#21 #12foo ##123 #0";
    assert_eq!(
        fetch::numbers(input, "x/r"),
        BTreeSet::from([12, 13, 18, 19, 24])
    );
}
#[test]
fn links_keep_provenance_and_status_independent() {
    let mut feed = Feed::demo();
    let mut workspace = workspace();
    workspace.tasks[1].item.github.clear();
    workspace.tasks[1].item.source = "roadmap.md".into();
    workspace.tasks[1].item.note = "See #16".into();
    let snapshot = feed.samples.get_mut("zero-kernel/nilix").unwrap();
    snapshot.entries.get_mut(&17).unwrap().state = State::Merged;
    let data = Board::build(&workspace, &feed);
    let p = &data.projects[0];
    let closed = p.cards.iter().find(|c| c.issue == Some(12)).unwrap();
    assert_eq!(closed.pulls[&13], Basis::Github);
    assert_eq!(closed.lane, "closed");
    let open = p.cards.iter().find(|c| c.issue == Some(16)).unwrap();
    assert_eq!(open.pulls[&17], Basis::Reference);
    assert_eq!(open.plans[&workspace.tasks[1].id], Basis::Document);
    assert_eq!(open.lane, "working");
    assert_eq!(p.entries[&16].state, State::Open);
    assert!(p
        .cards
        .iter()
        .any(|c| c.issue == Some(19) && c.plans.is_empty()));
    assert!(!p.entries.contains_key(&18));
    let bytes = serde_json::to_vec(&data).unwrap();
    let roundtrip: Board = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(roundtrip.revision, workspace.revision);
    assert_eq!(roundtrip.projects[0].entries[&17].state, State::Merged);
}
#[test]
fn unknown_ids_are_never_marked_closed() {
    let w = workspace();
    let b = Board::build(&w, &Feed::default());
    assert_eq!(b.projects[0].entries[&12].state, State::Unknown);
    assert!(b.projects[0]
        .cards
        .iter()
        .all(|c| c.issue != Some(12) || c.lane != "closed"));
}
