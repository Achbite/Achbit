use super::*;

fn register_workdir(
    gui: &mut crate::GuiState,
    session_id: &str,
) -> Result<WorkspaceBindingDisplayRecord, SessionServiceError> {
    if let Some(error) = &gui.conversation_catalog_error {
        return Err(SessionServiceError::new(
            "conversation_catalog_unavailable",
            error,
        ));
    }
    check_session_write(gui, session_id)?;
    let (binding, workspace) = prepare_session_workdir(
        &gui.conversation_catalog,
        &gui.paths.session_workdir_root,
        session_id,
        &gui.paths.catalog_store_path,
    )?;
    if let Some(workspace) = workspace {
        // The durable intent permits the next admission or deletion to
        // reclaim this same identity if writing the binding is interrupted.
        persist_catalog_rows(gui, vec![workspace], None, None)
            .map_err(|e| SessionServiceError::new("conversation_catalog_write_failed", e))?;
    }
    Ok(binding)
}

// GUI task creation can precede the first model turn. Provision the same
// catalog-owned directory that message admission would provision, without
// changing bindings on a running Session.
pub(crate) fn prepare_dispatch_default(
    gui: &mut crate::GuiState,
    session_id: &str,
    project_id: Option<&str>,
) -> Result<(), SessionServiceError> {
    let catalog = &gui.conversation_catalog;
    let Some(s) = catalog.session(session_id) else {
        return Ok(());
    };
    if project_id
        .is_some_and(|requested| s.project_id.as_deref().unwrap_or(session_id) != requested)
    {
        return Ok(());
    }
    let has_default = match s.project_id.as_deref() {
        Some(p) => catalog
            .project(p)
            .is_some_and(|project| !project.workspace_ids.is_empty()),
        None => !s.workspace_bindings.is_empty(),
    };
    if !has_default && catalog.session_workdir(session_id).is_none() {
        register_workdir(gui, session_id)?;
    }
    Ok(())
}

/// Register and bind the Host-owned working directory before the next run freezes
/// its workspace list. A directory-index event leaves any active run unchanged.
pub(super) async fn ensure_session_workdir(
    state: &AppState,
    session_id: &str,
) -> Result<(), SessionServiceError> {
    let binding = {
        let mut gui = state.gui.lock().expect("gui state lock");
        register_workdir(&mut gui, session_id)?
    };
    let mut snapshot = session_workspace_snapshot(state, session_id).await?;
    let (expected, project, stale) = {
        let gui = state.gui.lock().expect("gui state lock");
        let session = gui
            .conversation_catalog
            .session(session_id)
            .ok_or_else(|| {
                SessionServiceError::new(
                    "conversation_session_not_found",
                    "Conversation not found.",
                )
            })?;
        let expected = if let Some(p) = session.project_id.as_deref() {
            let db = crate::conversation_catalog::catalog_connection(&gui.paths.catalog_store_path)
                .map_err(|e| SessionServiceError::new("conversation_catalog_unavailable", e))?;
            crate::collaboration::scope_domain::base_bindings(&db, session_id, Some(p))
                .map_err(|e| SessionServiceError::new("conversation_catalog_unavailable", e))?
        } else {
            session.workspace_bindings.clone()
        };
        let stale = session.workspace_bindings != expected;
        (expected, session.project_id.clone(), stale)
    };
    if stale || snapshot["baseWorkspaceBindings"] != json!(expected) {
        // A move updates defaults for a future admission. A live run and its
        // pending plan still own the bindings in their run.started receipt.
        let view = request_service(
            state.session_service.clone(),
            "snapshot",
            json!({"sessionId":session_id}),
        )
        .await?;
        if !matches!(
            view["run"]["status"].as_str(),
            Some("running" | "waiting" | "finishing")
        ) {
            if let Some(p) = project {
                sync_project_workspaces(state, &p, Some(session_id)).await?;
            } else {
                let reply=request_service(state.session_service.clone(),"submit",json!({"command":{
                    "schemaVersion":"achbit.command.v3","type":"session.workspaces.set","sessionId":session_id,
                    "commandId":random_id("workspace-sync")?,"workspaceBindings":expected
                }})).await?;
                require_workspace_command(&reply)?;
            }
            snapshot = session_workspace_snapshot(state, session_id).await?;
        }
    }
    let bindings = snapshot["workspaceBindings"].as_array().ok_or_else(|| {
        SessionServiceError::new(
            "session_workspace_bindings_invalid",
            "Missing session workspace bindings",
        )
    })?;
    if bindings
        .iter()
        .any(|candidate| candidate["workspaceId"] == binding.workspace_id)
    {
        return Ok(());
    }
    let reply = request_service(
        state.session_service.clone(),
        "submit",
        json!({"command":{
            "schemaVersion":"achbit.command.v3", "type":"session.directory-index.attach",
            "commandId": random_id("command")?, "sessionId":session_id, "workspaceBinding":binding
        }}),
    )
    .await?;
    if reply["status"] != "accepted" {
        return Err(SessionServiceError::new(
            "session_workdir_attach_failed",
            reply.to_string(),
        ));
    }
    Ok(())
}

async fn session_workspace_snapshot(
    state: &AppState,
    session_id: &str,
) -> Result<Value, SessionServiceError> {
    let snapshot = request_service(
        state.session_service.clone(),
        "resourceSnapshot",
        json!({"sessionId":session_id}),
    )
    .await?;
    if snapshot["sessionId"] != session_id {
        return Err(SessionServiceError::new(
            "session_projection_identity_mismatch",
            "Workspace view belongs to another session",
        ));
    }
    Ok(snapshot)
}

pub(super) fn prepare_session_workdir(
    catalog: &ConversationCatalog,
    root: &FsPath,
    session_id: &str,
    store: &FsPath,
) -> Result<
    (
        WorkspaceBindingDisplayRecord,
        Option<ConversationWorkspaceRecord>,
    ),
    SessionServiceError,
> {
    if catalog.session(session_id).is_none() {
        return Err(SessionServiceError::new(
            "conversation_session_not_found",
            "Conversation not found.",
        ));
    }
    if let Some(workspace) = catalog.session_workdir(session_id) {
        let workdir = registered_workdir_root(root, workspace).map_err(|error| {
            SessionServiceError::new("session_workdir_unavailable", error.to_string())
        })?;
        crate::storage_management::prepare_root(store, session_id, "workdir", &workdir, false)
            .map_err(|e| SessionServiceError::new("session_workdir_unavailable", e))?;
        return Ok((
            WorkspaceBindingDisplayRecord {
                workspace_id: workspace.workspace_id.clone(),
                display_name: workspace.display_name.clone(),
            },
            None,
        ));
    }
    let create_error =
        |error: String| SessionServiceError::new("session_workdir_create_failed", error);
    let pending = crate::storage_management::pending_workdir(store, root, session_id)
        .map_err(create_error)?;
    let (workspace_id, path) = if let Some(path) = pending {
        crate::storage_management::prepare_root(store, session_id, "workdir", &path, true)
            .map_err(create_error)?;
        let leaf = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| create_error("Invalid workdir identity".into()))?;
        (leaf.replacen("workspace-", "workspace:", 1), path)
    } else {
        let id = random_id("workspace")?;
        let parent = root
            .parent()
            .ok_or_else(|| create_error("Missing runtime directory".into()))?;
        let path = fs::canonicalize(parent)
            .map_err(|e| create_error(e.to_string()))?
            .join(
                root.file_name()
                    .ok_or_else(|| create_error("Missing workdir name".into()))?,
            )
            .join(id.replace(':', "-"));
        crate::storage_management::prepare_root(store, session_id, "workdir", &path, true)
            .map_err(create_error)?;
        (id, path)
    };
    let binding = WorkspaceBindingDisplayRecord {
        workspace_id,
        display_name: "Session working directory (managed by Achbit across turns)".into(),
    };
    let workspace = ConversationWorkspaceRecord {
        workspace_id: binding.workspace_id.clone(),
        display_name: binding.display_name.clone(),
        canonical_root: path.to_string_lossy().into_owned(),
        owner_session_id: Some(session_id.into()),
        session_workdir: true,
        created_at: crate::now_text(),
    };
    Ok((binding, Some(workspace)))
}

pub(super) fn persist_catalog_rows(
    gui: &mut crate::GuiState,
    workspaces: Vec<ConversationWorkspaceRecord>,
    project: Option<ConversationProjectRecord>,
    session: Option<ConversationSessionRecord>,
) -> Result<(), String> {
    gui.conversation_catalog
        .write_rows(&gui.paths.catalog_store_path, workspaces, project, session)
}

pub(super) fn canonical_roots(paths: &[String]) -> Result<Vec<String>, String> {
    if paths.len() > 32 {
        return Err("A project or session can bind at most 32 working directories.".to_string());
    }
    let mut seen = HashSet::new();
    let mut roots = Vec::with_capacity(paths.len());
    for path in paths {
        let root = canonical_folder_path(path)?;
        if seen.insert(root.clone()) {
            roots.push(root);
        }
    }
    Ok(roots)
}

pub(super) fn prepare_roots(
    catalog: &ConversationCatalog,
    workspaces: &mut Vec<ConversationWorkspaceRecord>,
    roots: Vec<String>,
    now: &str,
) -> Result<Vec<String>, SessionServiceError> {
    let mut workspace_ids = Vec::with_capacity(roots.len());
    for root in roots {
        // Some callers resolve user paths before taking the Catalog lock. A family
        // deletion may have completed before this registration acquired that lock.
        if !FsPath::new(&root).is_dir() {
            return Err(SessionServiceError::new(
                "conversation_workspace_unavailable",
                format!("Workspace no longer exists: {root}"),
            ));
        }
        if let Some(workspace) = catalog.workspace_by_root(&root).or_else(|| {
            workspaces
                .iter()
                .find(|workspace| workspace.canonical_root == root)
        }) {
            workspace_ids.push(workspace.workspace_id.clone());
            continue;
        }
        let workspace_id = random_id("workspace")?;
        workspaces.push(ConversationWorkspaceRecord {
            workspace_id: workspace_id.clone(),
            display_name: workspace_display_name(&root),
            canonical_root: root,
            owner_session_id: None,
            session_workdir: false,
            created_at: now.to_string(),
        });
        workspace_ids.push(workspace_id);
    }
    Ok(workspace_ids)
}

pub(super) fn binding_snapshot(
    catalog: &ConversationCatalog,
    workspaces: &[ConversationWorkspaceRecord],
    workspace_ids: &[String],
) -> Vec<WorkspaceBindingDisplayRecord> {
    workspace_ids
        .iter()
        .filter_map(|workspace_id| {
            catalog.workspace(workspace_id).or_else(|| {
                workspaces
                    .iter()
                    .find(|workspace| &workspace.workspace_id == workspace_id)
            })
        })
        .map(|workspace| WorkspaceBindingDisplayRecord {
            workspace_id: workspace.workspace_id.clone(),
            display_name: workspace.display_name.clone(),
        })
        .collect()
}

pub(crate) fn workspace_references<'a>(
    projection: &'a Value,
    workspace_id: &'a str,
) -> impl Iterator<Item = &'a Value> {
    projection["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|message| {
            message["filesystemReferences"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .filter(move |reference| reference["workspaceId"] == workspace_id)
}

pub(crate) fn projection_binds_directory(projection: &Value, workspace_id: &str) -> bool {
    projection["workspaceBindings"]
        .as_array()
        .is_some_and(|bindings| {
            bindings
                .iter()
                .any(|binding| binding["workspaceId"] == workspace_id)
        })
        || workspace_references(projection, workspace_id)
            .any(|reference| reference["kind"] == "directory" && reference["logicalPath"] == ".")
}
