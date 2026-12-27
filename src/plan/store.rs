//! The server is the only writer. A GitHub workspace is partitioned by the immutable
//! account ID from the provider. No storage key is accepted from a request.
use super::*;

const MAX_LIBRARY: usize = 128 * 1024 * 1024;
const FORMAT: u8 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Space {
    Local,
    Personal(u64),
    Organization(u64),
}
impl Space {
    pub fn key(&self) -> String {
        match self {
            Self::Local => "local".into(),
            Self::Personal(id) => format!("user-{id}"),
            Self::Organization(id) => format!("org-{id}"),
        }
    }
}

#[derive(Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
struct Library {
    version: u8,
    boards: BTreeMap<String, Workspace>,
}
impl Library {
    fn split(source: Workspace, organizations: &BTreeMap<String, u64>) -> Result<Self> {
        source.validate()?;
        let mut data = Self {
            version: FORMAT,
            ..Self::default()
        };
        let mut owners = BTreeMap::new();
        for p in source.projects {
            let k = p
                .fields
                .repo
                .split_once('/')
                .and_then(|(owner, _)| {
                    organizations
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case(owner))
                        .map(|(_, id)| Space::Organization(*id).key())
                })
                .unwrap_or_else(|| "unassigned".into());
            owners.insert(p.id, k.clone());
            let target = data.boards.entry(k).or_insert_with(|| Workspace {
                revision: source.revision,
                next_id: source.next_id,
                ..Workspace::new([])
            });
            target.projects.push(p);
        }
        for task in source.tasks {
            let name = owners
                .get(&task.project)
                .context("unowned task in legacy workspace")?;
            data.boards
                .get_mut(name)
                .context("missing board")?
                .tasks
                .push(task);
        }
        for entry in source.changes {
            let name = owners
                .get(&entry.project)
                .context("unowned activity in legacy workspace")?;
            data.boards
                .get_mut(name)
                .context("missing board")?
                .changes
                .push_back(entry);
        }
        if data.boards.contains_key("unassigned") {
            eprintln!(
                "Unassigned legacy projects preserved without web access. See docs/planning.md."
            );
        }
        data.validate()?;
        Ok(data)
    }
    fn validate(&self) -> Result<()> {
        ensure!(self.version == FORMAT, "unsupported board library version");
        for (key, w) in &self.boards {
            ensure!(
                key == "unassigned"
                    || key
                        .strip_prefix("org-")
                        .or_else(|| key.strip_prefix("user-"))
                        .is_some_and(|s| s
                            .parse::<u64>()
                            .is_ok_and(|n| n > 0 && s == n.to_string())),
                "invalid board key"
            );
            w.validate()?;
            ensure!(serde_json::to_vec(w)?.len() <= MAX_FILE, "workspace_limit");
        }
        Ok(())
    }
}

pub struct Store {
    boards: BTreeMap<String, Workspace>,
    scoped: bool,
    path: Option<PathBuf>,
    _lock: Option<File>,
}
impl Store {
    pub fn open(
        path: Option<PathBuf>,
        initial: Workspace,
        orgs: Option<&BTreeMap<String, u64>>,
    ) -> Result<Self> {
        let mut lock = None;
        let mut source = None;
        if let Some(path) = &path {
            fs::create_dir_all(directory(path))?;
            let mut opts = OpenOptions::new();
            opts.create(true).write(true).truncate(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let file = opts.open(path.with_extension("ops-lock"))?;
            file.try_lock().context("workspace already open")?;
            lock = Some(file);
            if path.try_exists()? {
                let meta = path.symlink_metadata()?;
                ensure!(
                    meta.is_file()
                        && meta.len()
                            <= if orgs.is_some() {
                                MAX_LIBRARY
                            } else {
                                MAX_FILE
                            } as u64,
                    "invalid workspace file"
                );
                source = Some(fs::read(path)?);
            }
        }
        let mut save = source.is_none();
        let mut old = None;
        let boards = if let Some(organizations) = orgs {
            let library = match source {
                Some(bytes) => match serde_json::from_slice::<Library>(&bytes) {
                    Ok(data) => {
                        data.validate()?;
                        data
                    }
                    Err(_) => {
                        let legacy: Workspace = serde_json::from_slice(&bytes)
                            .context("read legacy workspace or board library")?;
                        let data = Library::split(legacy, organizations)?;
                        old = Some(bytes);
                        save = true;
                        data
                    }
                },
                None => Library::split(initial, organizations)?,
            };
            library.boards
        } else {
            let board: Workspace = match source {
                Some(bytes) => serde_json::from_slice(&bytes)
                    .context("local mode requires a single workspace")?,
                None => initial,
            };
            board.validate()?;
            BTreeMap::from([(Space::Local.key(), board)])
        };
        let store = Self {
            boards,
            scoped: orgs.is_some(),
            path,
            _lock: lock,
        };
        if save {
            if let Some(path) = &store.path {
                if let Some(bytes) = old {
                    let backup = path.with_file_name(format!(
                        "{}.before-spaces-{}",
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        Utc::now().timestamp_nanos_opt().unwrap_or_default()
                    ));
                    ensure!(!backup.try_exists()?, "backup already exists");
                    atomic_write(&backup, &bytes)?;
                    ensure!(fs::read(&backup)? == bytes, "legacy backup mismatch");
                    eprintln!("Saved original workspace at {}", backup.display());
                }
                store.persist(path, None)?;
            }
        }
        Ok(store)
    }

    pub fn read(&self, space: &Space) -> Workspace {
        self.boards
            .get(&space.key())
            .cloned()
            .unwrap_or_else(|| Workspace::new([]))
    }

    pub fn repositories(&self) -> Vec<String> {
        self.boards
            .iter()
            .filter(|(k, _)| k.as_str() != "unassigned")
            .flat_map(|(_, w)| w.projects.iter())
            .filter(|p| !p.fields.archived && !p.fields.repo.is_empty())
            .map(|p| p.fields.repo.to_ascii_lowercase())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn persist(&self, path: &Path, update: Option<(&str, &Workspace)>) -> Result<()> {
        #[derive(Serialize)]
        struct Snapshot<'a> {
            version: u8,
            boards: BTreeMap<&'a str, &'a Workspace>,
        }
        let bytes = if self.scoped {
            let mut boards = self
                .boards
                .iter()
                .map(|(k, v)| (k.as_str(), v))
                .collect::<BTreeMap<_, _>>();
            if let Some((key, w)) = update {
                boards.insert(key, w);
            }
            serde_json::to_vec(&Snapshot {
                version: FORMAT,
                boards,
            })?
        } else {
            let w = if let Some((_, w)) = update {
                w
            } else {
                self.boards
                    .get("local")
                    .context("missing local workspace")?
            };
            serde_json::to_vec(w)?
        };
        ensure!(
            bytes.len() <= if self.scoped { MAX_LIBRARY } else { MAX_FILE },
            "workspace_limit"
        );
        atomic_write(path, &bytes)
    }
    pub fn commit(&mut self, space: &Space, next: Workspace) -> Result<()> {
        ensure!(
            self.scoped != matches!(space, Space::Local),
            "wrong workspace mode"
        );
        let key = space.key();
        let revision = self.boards.get(&key).map_or(0, |w| w.revision);
        ensure!(
            revision.checked_add(1) == Some(next.revision),
            "revision_conflict"
        );
        ensure!(
            serde_json::to_vec(&next)?.len() <= MAX_FILE,
            "workspace_limit"
        );
        if let Some(path) = &self.path {
            self.persist(path, Some((&key, &next)))?;
        }
        self.boards.insert(key, next);
        Ok(())
    }
}
