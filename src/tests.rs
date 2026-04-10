use super::*;
fn data() -> (Policy, Snapshot) {
    let p = toml::from_str(include_str!("../examples/policy.toml")).unwrap();
    let s = serde_json::from_str(include_str!("../examples/observations.json")).unwrap();
    validate(&p, &s).unwrap();
    (p, s)
}
fn rule(p: &Policy, s: &Snapshot, source: &str) -> Decision {
    let (name, c) = p
        .project
        .iter()
        .find_map(|x| {
            x.check
                .iter()
                .find(|c| c.source == source)
                .map(|c| (&x.name, c))
        })
        .unwrap();
    evaluate(c, name, p, s)
}
#[test]
fn real_weekly_and_daily() {
    let (p, s) = data();
    let daily = rule(&p, &s, "fuzz.yml");
    assert!(daily.1.starts_with("4/14") && daily.0 == Outcome::Fail);
    let weekly = rule(&p, &s, "extended.yml");
    assert!(weekly.1.starts_with("0/4") && weekly.0 == Outcome::Fail);
}
#[test]
fn a_gap_is_not_a_win_or_an_explicit_failure() {
    let (p, mut s) = data();
    s.records.retain(|x| x.run != Some(51756900246));
    let d = rule(&p, &s, "fuzz.yml");
    assert!(d.1.starts_with("1/14") && d.0 == Outcome::Unknown);
}
#[test]
fn manual_run_does_not_replace_scheduled_run() {
    let (p, mut s) = data();
    let r = s
        .records
        .iter_mut()
        .find(|x| x.run == Some(51920530471))
        .unwrap();
    r.event = "workflow_dispatch".into();
    assert_eq!(rule(&p, &s, "fuzz.yml").0, Outcome::Unknown);
}
#[test]
fn another_branch_does_not_match() {
    let (p, mut s) = data();
    s.records
        .iter_mut()
        .find(|x| x.source == "save-acl.yml")
        .unwrap()
        .branch = "staging".into();
    assert_eq!(rule(&p, &s, "save-acl.yml").0, Outcome::Unknown);
}
#[test]
fn candidate_is_bound_to_full_sha() {
    let (mut p, s) = data();
    p.candidates.insert("Xero-Team/zpdf".into(), "b".repeat(40));
    assert_eq!(rule(&p, &s, "save-acl.yml").0, Outcome::Unknown);
    assert_eq!(
        evaluate(&p.project[1].check[0], "Xero-Team/zpdf", &p, &s).0,
        Outcome::Unknown
    );
}
#[test]
fn same_sha_other_workflow_blocks() {
    let (p, s) = data();
    let values: Vec<_> = p.project[1]
        .check
        .iter()
        .map(|c| (c.source.as_str(), evaluate(c, "Xero-Team/zpdf", &p, &s)))
        .collect();
    assert_eq!(values[0].1 .0, Outcome::Pass);
    assert_eq!(summary(&values), "BLOCKED");
}
#[test]
fn newer_attempt_overrides_success_regardless_of_order() {
    let (p, mut s) = data();
    let mut r = s
        .records
        .iter()
        .find(|x| x.run == Some(51920530471))
        .unwrap()
        .clone();
    r.attempt = Some(2);
    r.outcome = Outcome::Pending;
    s.records.insert(0, r);
    assert_eq!(rule(&p, &s, "fuzz.yml").0, Outcome::Pending);
}
#[test]
fn duplicate_rejected() {
    let (p, mut s) = data();
    s.records.push(s.records[0].clone());
    assert!(validate(&p, &s).is_err());
}
#[test]
fn no_future_data() {
    let (p, mut s) = data();
    s.records[0].at = s.as_of + Duration::seconds(1);
    assert!(validate(&p, &s).is_err());
}
#[test]
fn recovery_requires_recent_restore() {
    let (p, s) = data();
    assert_eq!(rule(&p, &s, "backup").0, Outcome::Pass);
    assert_eq!(rule(&p, &s, "restore").0, Outcome::Stale);
    assert_eq!(
        summary(&[
            ("backup", rule(&p, &s, "backup")),
            ("restore", rule(&p, &s, "restore"))
        ]),
        "UNVERIFIED"
    );
}
#[test]
fn simulated_failures_and_empty_queue() {
    let (p, s) = data();
    assert_eq!(rule(&p, &s, "queue.public").0, Outcome::Unknown);
    assert_eq!(rule(&p, &s, "http.home").0, Outcome::Pass);
    assert_eq!(rule(&p, &s, "canary").0, Outcome::Fail);
    assert_eq!(summary(&[]), "UNVERIFIED");
}
#[test]
fn sunday_before_and_after_deadline() {
    let (p, mut s) = data();
    s.as_of = "2026-12-27T17:59:59Z".parse().unwrap();
    assert_eq!(rule(&p, &s, "extended.yml").0, Outcome::Fail);
    s.as_of += Duration::seconds(1);
    assert_eq!(rule(&p, &s, "extended.yml").0, Outcome::Unknown);
}
#[test]
fn goal_reached() {
    let (mut p, s) = data();
    p.project[0].check[1].goal = Some(4);
    assert_eq!(rule(&p, &s, "fuzz.yml").0, Outcome::Pass);
    p.project[0].check[1].goal = Some(0);
    assert!(validate(&p, &s).is_err());
}
