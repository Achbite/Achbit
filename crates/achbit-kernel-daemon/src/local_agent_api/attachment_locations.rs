use super::*;
use crate::local_agent_store::SelectedFile;
use achbit_kernel_runtime::file_access::process_visible_path;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AttachmentQuery {
    session_id: String,
    run_id: String,
    sequences: Vec<i64>,
    prior_sequences: Vec<i64>,
}

/// An address for the model, never a workspace binding or an access grant.
pub(crate) async fn local_agent_attachment_locations(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(query): Json<AttachmentQuery>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match tokio::task::spawn_blocking(move || locations(&state, query)).await {
        Ok(Ok(rows)) => ApiResponse::ok(json!(rows)),
        Ok(Err(error)) => ApiResponse::error(error.code, error.message),
        Err(error) => ApiResponse::error("attachment_locations_failed", error.to_string()),
    }
}

fn locations(state: &AppState, query: AttachmentQuery) -> Result<Value, LocalAgentStoreError> {
    let journal = &state.local_agent.journal;
    let active = journal.run_workspace_binding_ids(&query.session_id, &query.run_id)?;
    let mut sequences = query.sequences.clone();
    sequences.extend(query.prior_sequences);
    let files = journal.selected_files(&query.session_id, &sequences)?;
    // Private roots (pastes, archives and session scratch space) have separate access rules.
    let roots: HashMap<_, _> = {
        let gui = state.gui.lock().expect("gui state lock");
        if gui.conversation_catalog_error.is_some() {
            return Err(LocalAgentStoreError::new(
                "workspace_catalog_unavailable",
                "Cannot resolve the selected files.",
            ));
        }
        active
            .iter()
            .chain(files.iter().map(|f| &f.workspace_id))
            .filter_map(|id| {
                let workspace = gui.conversation_catalog.workspace(id)?;
                let public = workspace.owner_session_id.is_none();
                Some((
                    id.clone(),
                    public.then(|| PathBuf::from(&workspace.canonical_root)),
                ))
            })
            .collect()
    };
    // Only new inputs need verification. Old receipts keep their original spelling.
    let locations: Vec<_> = files
        .iter()
        .filter(|f| query.sequences.contains(&f.sequence))
        .filter_map(|file| selected_location(file, &roots))
        .collect();
    // These bindings belong to the Session codec. A file-only root never goes to the model.
    let addresses: Vec<_> = roots
        .iter()
        .map(|(id, root)| {
            let path = root.as_deref().map(process_visible_path);
            json!({"workspaceId":id, "path":path})
        })
        .collect();
    Ok(json!({"roots":addresses, "locations":locations}))
}

fn selected_location(
    file: &SelectedFile,
    roots: &HashMap<String, Option<PathBuf>>,
) -> Option<Value> {
    let mut row = json!({"sequence":file.sequence,"referenceId":file.reference_id,"workspaceId":file.workspace_id});
    let Some(root) = roots.get(&file.workspace_id) else {
        row["error"] = json!("workspace_not_found");
        return Some(row);
    };
    // Only a registered private workspace may keep its managed reference.
    let root = root.as_deref()?;
    match crate::host_inspection::selected_path(root, &file.logical_path, file.directory) {
        Ok(path) => match process_visible_path(&path).to_str() {
            Some(path) => row["path"] = json!(path),
            None => row["error"] = json!("InvalidFilename"),
        },
        Err(error) => row["error"] = json!(format!("{:?}: {error}", error.kind())),
    }
    Some(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_locations_select_committed_live_files_by_session_and_sequence() {
        let journal = LocalAgentJournal::open(FsPath::new(":memory:")).unwrap();
        journal
            .create_session("session:files", "Project", &json!([]), None, None)
            .unwrap();
        let file = json!({"referenceId":"ref:plan", "workspaceId":"workspace:plans", "logicalPath":"plan.md",
            "displayName":"plan.md", "kind":"file", "mediaType":"text/markdown", "byteLength":8});
        let mut pasted = file.clone();
        pasted["source"] = json!("pastedText");
        pasted["workspaceId"] = json!("input-workspace-test");
        pasted["referenceId"] = json!("ref:paste");
        let message = journal.append(&json!({"type":"message.committed", "sessionId":"session:files",
            "payload":{"messageId":"message:files", "role":"user", "content":"Inspect", "filesystemReferences":[file, pasted]}})).unwrap();
        let sequence = message["sequence"].as_i64().unwrap();
        let selected = journal
            .selected_files("session:files", &[sequence])
            .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].reference_id, "ref:plan");
        assert!(journal
            .selected_files("session:other", &[sequence])
            .unwrap()
            .is_empty());
        assert!(journal
            .selected_files("session:files", &[sequence + 1])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn attachment_locations_preserve_distinct_paths_and_report_unavailable_selections() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let project = root.join("project");
        let folder = project.join("技术方案");
        let other = root.join("project-copy");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir(&other).unwrap();
        let name = "开发规划方案.md";
        fs::write(folder.join(name), "same").unwrap();
        fs::write(other.join(name), "same").unwrap();
        let mut file = SelectedFile {
            sequence: 5,
            reference_id: "attachment".into(),
            workspace_id: "f".into(),
            logical_path: name.into(),
            directory: false,
        };
        let private = HashMap::from([(file.workspace_id.clone(), None)]);
        assert!(selected_location(&file, &private).is_none());
        let absent =
            selected_location(&file, &HashMap::new()).expect("missing workspace must be explicit");
        assert_eq!(absent["error"], "workspace_not_found");
        assert!(absent.get("path").is_none());
        let select = |file: &SelectedFile, root: &FsPath| {
            let roots = HashMap::from([(file.workspace_id.clone(), Some(root.to_path_buf()))]);
            selected_location(file, &roots).unwrap()
        };
        let first = select(&file, &folder);
        let second = select(&file, &other);
        assert_eq!(
            first["path"],
            json!(process_visible_path(&folder.join(name)))
        );
        assert_eq!(
            second["path"],
            json!(process_visible_path(&other.join(name)))
        );
        assert_ne!(first["path"], second["path"]);
        fs::remove_file(folder.join(name)).unwrap();
        let missing = select(&file, &folder);
        assert!(missing["error"].as_str().unwrap().contains("NotFound"));
        assert!(missing.get("path").is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(other.join(name), folder.join(name)).unwrap();
            assert!(select(&file, &folder)["error"].is_string());
        }
        file.directory = true;
        file.logical_path = ".".into();
        assert_eq!(
            select(&file, &folder)["path"],
            json!(process_visible_path(&folder))
        );
    }
}
