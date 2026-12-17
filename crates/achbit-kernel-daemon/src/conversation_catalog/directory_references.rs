use super::*;
use crate::local_agent_store::{LocalAgentJournal, LocalAgentStoreError};
use crate::AppState;
use std::collections::{BTreeSet, HashSet};

/// Compare whole path components. Existing catalog rows already contain canonical paths.
fn inside(path: &FsPath, directory: &FsPath) -> bool {
    if path.starts_with(directory) {
        return true;
    }
    #[cfg(windows)]
    {
        // fs::canonicalize returns verbatim paths; the configured Host root may
        // use an ordinary drive or UNC path to the same directory.
        fn normalized(path: &FsPath) -> PathBuf {
            let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
            if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
                PathBuf::from(format!(r"\\{unc}"))
            } else {
                PathBuf::from(path.strip_prefix(r"\\?\").unwrap_or(&path))
            }
        }
        if normalized(path).starts_with(normalized(directory)) {
            return true;
        }
    }
    // Default macOS volumes can spell the same directory with different casing.
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(target) = directory.metadata() {
            return path.ancestors().any(|parent| {
                parent
                    .metadata()
                    .is_ok_and(|m| m.dev() == target.dev() && m.ino() == target.ino())
            });
        }
    }
    false
}

impl ConversationCatalog {
    pub(crate) fn external_directory_references(
        &self,
        family: &HashSet<String>,
        owned: &[PathBuf],
        journal: &LocalAgentJournal,
    ) -> Result<(), String> {
        // Ignore stale locator rows with no referencing project or Session. A binding
        // to an ancestor survives cleanup, but a message may name a file beneath it.
        let relevant: HashMap<_, _> = self
            .workspaces
            .iter()
            .filter_map(|w| {
                let path = FsPath::new(&w.canonical_root);
                let removed = owned.iter().any(|root| inside(path, root));
                (removed || owned.iter().any(|root| inside(root, path)))
                    .then_some((w.workspace_id.as_str(), (path, removed)))
            })
            .collect();
        if relevant.is_empty() {
            return Ok(());
        }
        let mut uses = BTreeSet::new();
        for project in &self.projects {
            for id in &project.workspace_ids {
                if let Some((dir, true)) = relevant.get(id.as_str()) {
                    uses.insert(format!(
                        "Project “{}” ({}) · {}",
                        project.title,
                        project.id,
                        dir.display()
                    ));
                }
            }
        }
        let mut see = |session_id: &str, workspace_id: &str, logical_path: &str| {
            if family.contains(session_id) {
                return;
            }
            let Some((dir, removed)) = relevant.get(workspace_id) else {
                return;
            };
            let path = if logical_path == "." {
                dir.to_path_buf()
            } else {
                dir.join(logical_path)
            };
            if *removed || owned.iter().any(|root| inside(&path, root)) {
                let title = self
                    .session(session_id)
                    .map(|s| s.title.as_str())
                    .unwrap_or(session_id);
                uses.insert(format!(
                    "Session “{title}” ({session_id}) · {}",
                    path.display()
                ));
            }
        };
        for session in &self.sessions {
            for binding in &session.workspace_bindings {
                see(&session.id, &binding.workspace_id, ".");
            }
        }
        journal
            .visit_directory_references(family, &mut see)
            .map_err(|e| e.message)?;
        if uses.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Remove the following references before deleting the session:\n{}",
                uses.into_iter().collect::<Vec<_>>().join("\n")
            ))
        }
    }

    pub(super) fn check_binding_paths(
        &self,
        conn: &Connection,
        added: &[ConversationWorkspaceRecord],
        project: Option<&ConversationProjectRecord>,
        session: Option<&ConversationSessionRecord>,
    ) -> Result<(), String> {
        let ids = project
            .into_iter()
            .flat_map(|p| p.workspace_ids.iter())
            .chain(
                session
                    .into_iter()
                    .flat_map(|s| s.workspace_bindings.iter().map(|b| &b.workspace_id)),
            );
        let paths = added
            .iter()
            .map(|w| FsPath::new(&w.canonical_root))
            .chain(ids.filter_map(|id| self.workspace(id).map(|w| FsPath::new(&w.canonical_root))));
        let pending = crate::session_deletion::pending_paths(conn)?;
        for path in paths {
            reject_pending(path, &pending)?;
        }
        Ok(())
    }
}

fn reject_pending(path: &FsPath, pending: &[PathBuf]) -> Result<(), String> {
    if pending.iter().any(|root| inside(path, root)) {
        return Err(format!(
            "Session directory is being deleted: {}",
            path.display()
        ));
    }
    Ok(())
}

fn new_references<'a>(event: &'a Value, mut register: impl FnMut(&'a str, &'a str)) {
    let payload = &event["payload"];
    match event["type"].as_str() {
        Some("session.directory-index.attached") => {
            if let Some(id) = payload["workspaceBinding"]["workspaceId"].as_str() {
                register(id, ".");
            }
        }
        Some("session.workspaces.updated") => {
            if let Some(bindings) = payload["workspaceBindings"].as_array() {
                for id in bindings.iter().filter_map(|b| b["workspaceId"].as_str()) {
                    register(id, ".");
                }
            }
        }
        Some("message.committed" | "input.queued") => {
            if let Some(refs) = payload["filesystemReferences"].as_array() {
                for r in refs {
                    if let (Some(id), Some(path)) =
                        (r["workspaceId"].as_str(), r["logicalPath"].as_str())
                    {
                        register(id, path);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Serialize only journal publications that introduce workspace references with
/// catalog admission. All other events follow the existing Journal fast path.
pub(crate) fn with_reference_admission<T>(
    state: &AppState,
    events: &[Value],
    append: impl FnOnce() -> Result<T, LocalAgentStoreError>,
) -> Result<T, LocalAgentStoreError> {
    let mut paths = Vec::new();
    for event in events {
        new_references(event, |id, path| paths.push((id, path)));
    }
    with_paths(state, paths, append)
}

pub(crate) fn with_initial_binding_admission<T>(
    state: &AppState,
    bindings: &Value,
    create: impl FnOnce() -> Result<T, LocalAgentStoreError>,
) -> Result<T, LocalAgentStoreError> {
    let paths = bindings
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| b["workspaceId"].as_str().map(|id| (id, ".")))
        .collect();
    with_paths(state, paths, create)
}

fn with_paths<T>(
    state: &AppState,
    paths: Vec<(&str, &str)>,
    append: impl FnOnce() -> Result<T, LocalAgentStoreError>,
) -> Result<T, LocalAgentStoreError> {
    if paths.is_empty() {
        return append();
    }
    let gui = state.gui.lock().expect("gui state lock");
    let result = (|| {
        let conn = catalog_connection(&gui.paths.catalog_store_path)?;
        let pending = crate::session_deletion::pending_paths(&conn)?;
        let runtime_dir = gui
            .paths
            .catalog_store_path
            .parent()
            .expect("catalog parent directory");
        for (id, logical) in paths {
            let w = gui
                .conversation_catalog
                .workspace(id)
                .ok_or_else(|| format!("Directory reference expired: {id}"))?;
            let path = FsPath::new(&w.canonical_root).join(logical);
            reject_pending(&path, &pending)?;
            // A locator can outlive a prior family. Late commits must not create
            // fresh references to a managed path which cleanup has already removed.
            if path.starts_with(runtime_dir) && !path.exists() {
                return Err(format!("Directory reference expired: {}", path.display()));
            }
        }
        Ok::<_, String>(())
    })();
    result.map_err(|e| LocalAgentStoreError::new("session_directory_reference_unavailable", e))?;
    let committed = append();
    drop(gui);
    committed
}
