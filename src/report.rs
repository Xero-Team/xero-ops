use super::*;
use std::fmt::Write;

#[derive(Serialize, Deserialize, Clone)]
pub struct Report {
    pub as_of: Time,
    pub demo: bool,
    pub projects: Vec<ProjectView>,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct ProjectView {
    pub name: String,
    pub head: Option<String>,
    pub candidate: Option<String>,
    pub groups: Vec<Group>,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Group {
    pub area: String,
    pub status: String,
    pub checks: Vec<Item>,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Item {
    pub source: String,
    pub state: Outcome,
    pub detail: String,
    pub evidence: Vec<Record>,
}

impl Report {
    pub fn new(p: &Policy, s: &Snapshot, demo: bool) -> Self {
        let mut projects = vec![];
        for proj in &p.project {
            let mut groups = vec![];
            for area in ["release", "runtime", "recovery", "context"] {
                let mut rows = vec![];
                let mut checks = vec![];
                for c in proj.check.iter().filter(|c| c.area == area) {
                    let d = evaluate(c, &proj.name, p, s);
                    let mut evidence: Vec<_> = s
                        .records
                        .iter()
                        .filter(|r| r.project == proj.name && r.source == c.source)
                        .cloned()
                        .collect();
                    evidence.sort_by_key(|r| std::cmp::Reverse((r.at, r.run, r.attempt)));
                    checks.push(Item {
                        source: c.source.clone(),
                        state: d.0,
                        detail: d.1.clone(),
                        evidence,
                    });
                    rows.push((c.source.as_str(), d));
                }
                if rows.is_empty() {
                    continue;
                }
                groups.push(Group {
                    area: area.into(),
                    status: if area == "context" {
                        "INFO"
                    } else {
                        summary(&rows)
                    }
                    .into(),
                    checks,
                });
            }
            projects.push(ProjectView {
                name: proj.name.clone(),
                candidate: p.candidates.get(&proj.name).cloned(),
                head: s.heads.get(&proj.name).cloned(),
                groups,
            });
        }
        Self {
            as_of: s.as_of,
            demo,
            projects,
        }
    }
    pub fn exit_code(&self) -> u8 {
        let mut required = self
            .projects
            .iter()
            .flat_map(|p| &p.groups)
            .filter(|g| g.area != "context")
            .peekable();
        if required.peek().is_none() {
            return 2;
        }
        if required.clone().any(|g| g.status == "BLOCKED") {
            return 1;
        }
        if required.any(|g| g.status != "PASS") {
            return 2;
        }
        0
    }
    pub fn markdown(&self) -> String {
        let mut out = format!(
            "# Xero Ops · {}\n\n{} UTC\n",
            if self.demo { "OFFLINE DEMO" } else { "Checks" },
            self.as_of.format("%Y-%m-%d %H:%M")
        );
        for p in &self.projects {
            writeln!(out, "\n## {}", p.name).unwrap();
            for (k, id) in [("Branch head", &p.head), ("Candidate", &p.candidate)] {
                if let Some(h) = id {
                    writeln!(out, "\n{k} {h}").unwrap();
                }
            }
            for g in &p.groups {
                writeln!(out, "\n### {} · {}\n", g.area, g.status).unwrap();
                for c in &g.checks {
                    write!(
                        out,
                        "- **{}** · {} · {}",
                        c.state.word(),
                        c.source,
                        c.detail
                    )
                    .unwrap();
                    for r in &c.evidence {
                        if let Some(id) = r.run {
                            write!(
                                out,
                                " · [#{}](https://github.com/{}/actions/runs/{})",
                                id, p.name, id
                            )
                            .unwrap();
                        }
                    }
                    out.push('\n');
                }
            }
        }
        out
    }
}
