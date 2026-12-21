use super::*;
use crate::conversation_api::session_attachment_root;
use crate::session_deletion::private_root::{access, Action};
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Inventory {
    total_bytes: u64,
    logical_bytes: u64,
    shared_bytes: u64,
    reclaimable_bytes: u64,
    rebuildable_bytes: u64,
    // Both are subsets of outputs; neither is an independently disposable cache.
    provider_archive_bytes: u64,
    file_change_bytes: u64,
    categories: BTreeMap<&'static str, u64>,
    folders: Vec<Value>,
    cache_preview: Option<String>,
    issue_count: usize,
    issues: Vec<Value>,
    pending_cache: usize,
    #[serde(skip)]
    pub(super) owners: HashMap<String, (u64, u64)>,
    #[serde(skip)]
    recorded: HashMap<PathBuf, String>,
    #[cfg(unix)]
    #[serde(skip)]
    seen: HashSet<(u64, u64)>,
}

// Retain aggregate totals, never file contents. Filesystem allocation may differ
// from logical bytes, in particular for sparse files and hard links.
impl Inventory {
    fn issue(&mut self, kind: &str, path: &FsPath) {
        self.issue_count += 1;
        if self.issues.len() < 32 {
            self.issues.push(json!({"kind":kind,"path":path}));
        }
    }
    fn visit(&mut self, root: &FsPath, category: &'static str, owner: Option<&str>) -> u64 {
        let tool_output = category == "outputs"
            && root
                .parent()
                .and_then(FsPath::file_name)
                .is_some_and(|name| name == "tool-record.outputs");
        let mut eligible = 0;
        let mut stack = vec![root.to_owned()];
        while let Some(path) = stack.pop() {
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                self.issue("unreadable", &path);
                continue;
            };
            if linked(&metadata) {
                self.issue("link", &path);
                continue;
            }
            if metadata.is_dir() {
                let Ok(children) = fs::read_dir(&path) else {
                    self.issue("unreadable", &path);
                    continue;
                };
                for child in children {
                    match child {
                        Ok(child) => stack.push(child.path()),
                        Err(_) => self.issue("unreadable", &path),
                    }
                }
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            #[cfg(unix)]
            let (bytes, shared) = {
                use std::os::unix::fs::MetadataExt;
                if metadata.nlink() > 1 && !self.seen.insert((metadata.dev(), metadata.ino())) {
                    continue;
                }
                (metadata.blocks().saturating_mul(512), metadata.nlink() > 1)
            };
            #[cfg(not(unix))]
            let (bytes, shared) = (metadata.len(), false);
            self.total_bytes += bytes;
            self.logical_bytes += metadata.len();
            *self.categories.entry(category).or_default() += bytes;
            if tool_output {
                let filename = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default();
                if achbit_kernel_runtime::execution_archive::is_timeline(filename)
                    && path
                        .strip_prefix(root)
                        .ok()
                        .and_then(|p| p.iter().next())
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("provider-"))
                {
                    self.provider_archive_bytes += bytes;
                } else if filename
                    .strip_prefix("change-")
                    .and_then(|s| s.split_once('-'))
                    .is_some_and(|(index, side)| {
                        index.parse::<usize>().is_ok() && matches!(side, "before" | "after")
                    })
                {
                    self.file_change_bytes += bytes;
                }
            }
            if shared || category == "cache" {
                self.shared_bytes += bytes;
            }
            if !shared {
                eligible += bytes;
            }
            if let Some(owner) = owner {
                let counts = self.owners.entry(owner.into()).or_default();
                if shared {
                    counts.1 += bytes;
                } else {
                    counts.0 += bytes;
                }
            }
        }
        eligible
    }

    fn bucket(&mut self, root: &FsPath, kind: &'static str) {
        let Some(children) = self.children(root) else {
            return;
        };
        for child in children {
            let owner = self.recorded.get(&child).cloned();
            if owner.is_none() {
                self.issue("unclaimed", &child);
            }
            self.visit(&child, kind, owner.as_deref());
        }
    }

    fn children(&mut self, root: &FsPath) -> Option<Vec<PathBuf>> {
        let Ok(metadata) = fs::symlink_metadata(root) else {
            self.issue("unreadable", root);
            return None;
        };
        if linked(&metadata) || !metadata.is_dir() {
            self.issue("link", root);
            return None;
        }
        let Ok(entries) = fs::read_dir(root) else {
            self.issue("unreadable", root);
            return None;
        };
        Some(
            entries
                .filter_map(|entry| match entry {
                    Ok(entry) => Some(entry.path()),
                    Err(_) => {
                        self.issue("unreadable", root);
                        None
                    }
                })
                .collect(),
        )
    }

    fn runtime(&mut self, root: &FsPath) {
        let Some(files) = self.children(root) else {
            return;
        };
        for path in files {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            match name.as_ref() {
                // The retained kernel is an installation file, not profile data.
                #[cfg(target_os = "macos")]
                "shell-owner.image" => continue,
                "attachments" => self.bucket(&path, "attachments"),
                "session-workdirs" => self.bucket(&path, "workdirs"),
                "tool-record.outputs" | "external-agent-sessions" => self.bucket(&path, "outputs"),
                n if n.starts_with("tool-record.sqlite3") => {
                    self.visit(&path, "outputs", None);
                }
                n if n.starts_with("session.sqlite3")
                    || n.starts_with("catalog.sqlite3")
                    || n.starts_with("provider-usage.sqlite3") =>
                {
                    self.visit(&path, "sessions", None);
                }
                n if n.starts_with("history-") => {
                    self.visit(&path, "index", None);
                }
                n if n.starts_with("memory-") => {
                    self.visit(&path, "memory", None);
                }
                _ => {
                    self.visit(&path, "other", None);
                }
            }
        }
    }

    fn split_database(
        &mut self,
        path: &FsPath,
        category: &'static str,
        glob: &str,
    ) -> StorageResult<()> {
        let conn = readonly(path)?;
        // Aggregate mode uses one row per b-tree. Count its pages once, inside
        // the already measured database, rather than adding logical index bytes.
        let bytes: i64 = conn
            .query_row(
                "SELECT coalesce(sum(d.pgsize),0) FROM sqlite_schema b CROSS JOIN dbstat d
            ON d.name=b.name AND d.aggregate=TRUE WHERE b.name GLOB ? AND b.rootpage>0",
                [glob],
                |r| r.get(0),
            )
            .map_err(error)?;
        let container = self.categories.entry("sessions").or_default();
        let split = u64::try_from(bytes).map_err(error)?.min(*container);
        *container -= split;
        *self.categories.entry(category).or_default() += split;
        Ok(())
    }
}

pub(super) fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn ownership(
    storage: &Storage,
    db: &Connection,
    runtime: &FsPath,
    result: &mut Inventory,
) -> StorageResult<()> {
    let mut q = db
        .prepare("SELECT session_id FROM session_catalog")
        .map_err(error)?;
    for row in q.query_map([], |r| r.get::<_, String>(0)).map_err(error)? {
        let id = row.map_err(error)?;
        let roots = [
            session_attachment_root(&runtime.join("attachments"), &id),
            storage
                .state
                .local_agent
                .kernel
                .session_output_directory(&id),
            crate::external_agent::session_home_path(runtime, &id),
        ];
        for path in roots {
            result.recorded.insert(path, id.clone());
        }
    }
    let mut q=db.prepare("SELECT w.owner_session_id,w.canonical_root,d.workspace_id IS NOT NULL FROM workspaces w
        LEFT JOIN session_workdirs d ON w.workspace_id=d.workspace_id WHERE w.owner_session_id IS NOT NULL").map_err(error)?;
    // Do not keep a catalog cursor (and a SQLite read lock) across filesystem I/O.
    let rows = q
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })
        .map_err(error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    for (id, root, workdir) in rows {
        let path = PathBuf::from(root);
        let Some(name) = path.file_name() else {
            continue;
        };
        let expected = if workdir {
            runtime.join("session-workdirs").join(name)
        } else {
            session_attachment_root(&runtime.join("attachments"), &id).join(name)
        };
        // Never follow arbitrary workspace paths or user symlinks merely to measure them.
        if workdir {
            result.recorded.insert(expected.clone(), id);
        }
        if !expected.is_dir() {
            result.issue("missing", &expected);
        }
    }
    let mut q = db
        .prepare("SELECT path,file_key FROM storage_private_roots")
        .map_err(error)?;
    let identities = q
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    for (path, expected) in identities {
        let path = PathBuf::from(path);
        match access(runtime, &path, Action::Identify) {
            _ if expected.is_none() => result.issue("unfinished", &path),
            Ok(None) => result.issue("missing", &path),
            Ok(actual) if actual == expected => (),
            _ => {
                result.recorded.remove(&path);
                result.issue("changed", &path);
            }
        }
    }
    Ok(())
}

pub(super) fn scan(storage: &Storage, db: &Connection) -> StorageResult<Inventory> {
    let dirs = &storage.dirs;
    let mut result = Inventory::default();
    let runtime = dirs.data_dir.join("agent-runtime");
    ownership(storage, db, &runtime, &mut result)?;
    let cache_plan = cache::plan(&dirs.cache_dir, db)?;
    result.pending_cache = cache_plan.pending.len();
    for (name, root) in [
        ("data", &dirs.data_dir),
        ("cache", &dirs.cache_dir),
        ("temp", &dirs.temp_dir),
        ("logs", &dirs.log_dir),
        ("config", &dirs.config_dir),
    ] {
        let before = result.total_bytes;
        if let Some(children) = result.children(root) {
            for path in children {
                if path == runtime {
                    result.runtime(&path);
                } else if name == "cache" && path == root.join("agent-shell") {
                    if let Some(packages) = result.children(&path) {
                        for package in packages {
                            let bytes = result.visit(&package, "cache", None);
                            if cache_plan.contains(&package) {
                                result.reclaimable_bytes += bytes;
                            } else if matches!(
                                package.file_name().and_then(|n| n.to_str()),
                                Some("npm" | "pip" | "yarn")
                            ) {
                                result.issue("unclaimed", &package);
                            }
                        }
                    }
                } else {
                    result.visit(&path, if name == "cache" { "cache" } else { "other" }, None);
                }
            }
        }
        result
            .folders
            .push(json!({"name":name,"path":root,"bytes":result.total_bytes-before}));
    }
    if result.reclaimable_bytes > 0 || result.pending_cache != 0 {
        result.cache_preview = Some(cache_plan.token());
    }
    if result
        .split_database(&storage.journal, "index", "history_*")
        .is_err()
    {
        result.issue("statistics", &storage.journal);
    }
    if result
        .split_database(&storage.catalog, "memory", "task_note*")
        .is_err()
    {
        result.issue("statistics", &storage.catalog);
    }
    result.rebuildable_bytes =
        result.categories.get("index").copied().unwrap_or(0) + result.reclaimable_bytes;
    Ok(result)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn inventory_never_follows_links_or_counts_linked_data_as_freeable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("owner");
        fs::create_dir(&root).unwrap();
        let data = vec![1_u8; 8192];
        fs::write(root.join("payload"), &data).unwrap();
        fs::hard_link(root.join("payload"), root.join("linked")).unwrap();
        fs::write(temp.path().join("external"), &data).unwrap();
        std::os::unix::fs::symlink(temp.path(), root.join("outside")).unwrap();
        let mut usage = Inventory::default();
        assert_eq!(usage.visit(&root, "workdirs", Some("owner")), 0);
        assert_eq!(usage.total_bytes, usage.shared_bytes);
        assert_eq!(usage.logical_bytes, 8192);
        assert_eq!(usage.issue_count, 1);
        assert_eq!(usage.issues[0]["kind"], "link");
    }
}

#[cfg(test)]
#[test]
fn output_subtotals_share_the_single_walk_and_exclude_unrelated_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tool-record.outputs").join("session");
    let allocated = |path: &str| {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, [7u8; 4096]).unwrap();
        let m = fs::metadata(file).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            m.blocks() * 512
        }
        #[cfg(not(unix))]
        m.len()
    };
    let provider = allocated("provider-first/timeline.jsonl")
        + allocated("provider-second/attempt-a/timeline.jsonl")
        + allocated("provider-third/attempt-b/timeline.jsonl.gz");
    let changes = allocated("tool/change-0-before") + allocated("tool/change-0-after");
    let other = allocated("tool/timeline.jsonl")
        + allocated("tool/timeline.jsonl.gz")
        + allocated("provider-first/timeline.jsonl.gz.pending")
        + allocated("tool/change-note-before")
        + allocated("provider-first/a.log");
    let mut scan = Inventory::default();
    scan.bucket(root.parent().unwrap(), "outputs");
    assert_eq!(scan.total_bytes, provider + changes + other);
    assert_eq!(scan.categories["outputs"], scan.total_bytes);
    assert_eq!(scan.provider_archive_bytes, provider);
    assert_eq!(scan.file_change_bytes, changes);
    assert_eq!(scan.reclaimable_bytes, 0);
    let reply = serde_json::to_value(scan).unwrap();
    assert_eq!(reply["fileChangeBytes"], changes);
    assert_eq!(reply["providerArchiveBytes"], provider);
}
