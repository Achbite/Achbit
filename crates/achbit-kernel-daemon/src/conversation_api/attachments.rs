use super::*;

pub(super) fn save_input_resource(
    state: &AppState,
    session_id: &str,
    input_id: &str,
    content: &str,
) -> Result<Value, String> {
    let mut display_name: String = content
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("Pasted text")
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(80)
        .collect();
    if display_name.is_empty() {
        display_name = "Pasted text".to_string();
    }
    save_input_bytes(
        state,
        session_id,
        input_id,
        content.as_bytes(),
        "user-input.txt",
        &display_name,
        "text/plain",
        true,
    )
}

fn save_input_image(
    state: &AppState,
    session_id: &str,
    input_id: &str,
    content: &[u8],
    declared_media: &str,
) -> Result<Value, String> {
    let media_type = image_media_type(content)?;
    if media_type != declared_media {
        return Err("input_resource_media_type_mismatch".into());
    }
    let name = match media_type {
        "image/png" => "clipboard.png",
        "image/jpeg" => "clipboard.jpg",
        "image/gif" => "clipboard.gif",
        "image/webp" => "clipboard.webp",
        _ => unreachable!("image_media_type validates the supported formats"),
    };
    save_input_bytes(
        state, session_id, input_id, content, name, name, media_type, false,
    )
}

fn save_input_bytes(
    state: &AppState,
    session_id: &str,
    input_id: &str,
    content: &[u8],
    logical_path: &str,
    display_name: &str,
    media_type: &str,
    pasted_text: bool,
) -> Result<Value, String> {
    if !valid_id(session_id) || !valid_id(input_id) {
        return Err("input_resource_identity_invalid".into());
    }
    if content.len() as u64 > MAX_REFERENCE_FILE_BYTES {
        return Err("input_resource_capacity_exceeded: single input limit is 32 MiB".into());
    }
    let mut gui = state.gui.lock().expect("gui state lock");
    if let Some(error) = &gui.conversation_catalog_error {
        return Err(error.clone());
    }
    check_session_write(&gui, session_id).map_err(|error| error.message)?;
    if gui.conversation_catalog.session(session_id).is_none() {
        return Err("conversation_session_not_found".into());
    }
    let key = json!([session_id, input_id]).to_string();
    let key_hash = achbit_kernel_tools::hash_bytes(key.as_bytes());
    let reference_id = format!("input-{key_hash}");
    let workspace_id = format!("input-workspace-{key_hash}");
    let bucket = session_attachment_root(&gui.paths.attachment_store_root, session_id);
    crate::storage_management::prepare_root(
        &gui.paths.catalog_store_path,
        session_id,
        "attachments",
        &bucket,
        true,
    )?;
    let root = bucket.join(reference_storage_segment(&reference_id));
    let target = root.join(logical_path);
    if target.exists() {
        let existing = fs::read(&target).map_err(|error| error.to_string())?;
        if existing != content {
            return Err("input_resource_identity_conflict".into());
        }
    } else {
        if root.exists() {
            return Err("input_resource_identity_conflict".into());
        }
        fs::create_dir_all(&root).map_err(|error| error.to_string())?;
        let result = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .and_then(|mut file| {
                file.write_all(content)?;
                file.sync_all()
            });
        if let Err(error) = result {
            cleanup_created_snapshot_roots(&[root]);
            return Err(error.to_string());
        }
    }
    if gui.conversation_catalog.workspace(&workspace_id).is_none() {
        let canonical_root = fs::canonicalize(&root)
            .map_err(|error| error.to_string())?
            .to_string_lossy()
            .to_string();
        let workspace = ConversationWorkspaceRecord {
            workspace_id: workspace_id.clone(),
            display_name: display_name.to_string(),
            canonical_root,
            owner_session_id: Some(session_id.to_string()),
            session_workdir: false,
            created_at: crate::now_text(),
        };
        if let Err(error) = persist_catalog_rows(&mut gui, vec![workspace], None, None) {
            cleanup_created_snapshot_roots(&[root]);
            return Err(error);
        }
    }
    let mut reference = json!({
        "referenceId": reference_id, "workspaceId": workspace_id, "logicalPath": logical_path,
        "displayName": display_name, "kind": "file", "mediaType": media_type, "byteLength": content.len(),
    });
    if pasted_text {
        reference["source"] = json!("pastedText");
    }
    Ok(json!({ "text": "", "reference": reference }))
}

pub(crate) async fn conversation_input_upload(
    ReadyState(state): ReadyState,
    Path((session_id, input_id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    body: Result<axum::body::Bytes, axum::extract::rejection::BytesRejection>,
) -> Json<ApiResponse> {
    let body = match body {
        Ok(body) => body,
        Err(error) if error.status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE => {
            return ApiResponse::error(
                "input_resource_capacity_exceeded",
                "Input exceeds the 32 MiB limit. The original was neither truncated nor submitted.",
            );
        }
        Err(error) => {
            return ApiResponse::error("input_resource_body_read_failed", error.to_string())
        }
    };
    let media_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("text/plain")
        .split(';')
        .next()
        .unwrap_or("text/plain")
        .trim();
    let saved = if media_type.starts_with("image/") {
        match crate::attachment_image::prepare(body, media_type).await {
            Ok((prepared_type, bytes)) => {
                save_input_image(&state, &session_id, &input_id, &bytes, prepared_type)
            }
            Err(error) => Err(error),
        }
    } else {
        let content = match std::str::from_utf8(&body) {
            Ok(content) => content,
            Err(error) => {
                return ApiResponse::error("input_resource_invalid_utf8", &error.to_string())
            }
        };
        save_input_resource(&state, &session_id, &input_id, content)
    };
    match saved {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => ApiResponse::error("input_resource_save_failed", &error),
    }
}

pub(super) fn resolve_filesystem_references(
    catalog: &ConversationCatalog,
    workspaces: &mut Vec<ConversationWorkspaceRecord>,
    inputs: &[FilesystemReferencePathInput],
    now: &str,
) -> Result<Vec<Value>, (&'static str, String)> {
    let mut references = Vec::with_capacity(inputs.len());
    let mut seen_sources = HashSet::new();
    let mut total_file_bytes = 0u64;
    for input in inputs {
        match input.kind.as_str() {
            "directory" => {
                let canonical_root = canonical_folder_path(&input.path)
                    .map_err(|message| ("conversation_filesystem_reference_invalid", message))?;
                if !seen_sources.insert(format!("directory\0{canonical_root}")) {
                    return Err((
                        "conversation_filesystem_reference_duplicate",
                        "Cannot attach the same directory twice to a message.".to_string(),
                    ));
                }
                let workspace_ids = prepare_roots(catalog, workspaces, vec![canonical_root], now)
                    .map_err(|error| {
                    (
                        "conversation_filesystem_reference_identity_failed",
                        format!("{}: {}", error.code, error.message),
                    )
                })?;
                let binding = binding_snapshot(catalog, workspaces, &workspace_ids)
                    .into_iter()
                    .next()
                    .ok_or((
                        "conversation_workspace_not_found",
                        "Host could not register the directory reference.".to_string(),
                    ))?;
                let reference_id = random_id("filesystem-reference").map_err(|error| {
                    (
                        "conversation_filesystem_reference_identity_failed",
                        format!("{}: {}", error.code, error.message),
                    )
                })?;
                references.push(json!({
                    "referenceId": reference_id,
                    "workspaceId": binding.workspace_id,
                    "logicalPath": ".",
                    "displayName": binding.display_name,
                    "kind": "directory",
                }));
            }
            "file" => {
                let source = fs::canonicalize(&input.path).map_err(|error| {
                    (
                        "conversation_filesystem_reference_invalid",
                        format!("Local file unavailable: {error}"),
                    )
                })?;
                let metadata = source.metadata().map_err(|error| {
                    (
                        "conversation_filesystem_reference_invalid",
                        format!("Failed to read local file metadata: {error}"),
                    )
                })?;
                if !metadata.is_file() {
                    return Err((
                        "conversation_filesystem_reference_invalid",
                        "A file reference must point to a regular file.".to_string(),
                    ));
                }
                if metadata.len() > MAX_REFERENCE_FILE_BYTES {
                    return Err((
                        "conversation_filesystem_reference_too_large",
                        format!(
                            "A file reference cannot exceed {} bytes.",
                            MAX_REFERENCE_FILE_BYTES
                        ),
                    ));
                }
                total_file_bytes = total_file_bytes.checked_add(metadata.len()).ok_or((
                    "conversation_filesystem_reference_too_large",
                    "Total referenced file size overflow.".to_string(),
                ))?;
                if total_file_bytes > MAX_REFERENCE_TOTAL_BYTES {
                    return Err((
                        "conversation_filesystem_reference_too_large",
                        format!(
                            "Files referenced by one message cannot exceed {} bytes in total.",
                            MAX_REFERENCE_TOTAL_BYTES
                        ),
                    ));
                }
                let canonical_source = source.to_string_lossy().to_string();
                if !seen_sources.insert(format!("file\0{canonical_source}")) {
                    return Err((
                        "conversation_filesystem_reference_duplicate",
                        "Cannot attach the same file twice to a message.".to_string(),
                    ));
                }
                let file_name = source
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| !name.trim().is_empty())
                    .ok_or((
                        "conversation_filesystem_reference_invalid",
                        "Filename is not valid UTF-8.".to_string(),
                    ))?
                    .to_string();
                let reference_id = random_id("filesystem-reference").map_err(|error| {
                    (
                        "conversation_filesystem_reference_identity_failed",
                        format!("{}: {}", error.code, error.message),
                    )
                })?;
                // Catalog roots locate objects. Only the Session's project bindings
                // grant the Kernel a default workspace scope.
                let parent = source.parent().ok_or((
                    "conversation_filesystem_reference_invalid",
                    "File reference has no parent directory.".to_string(),
                ))?;
                let workspace_ids = prepare_roots(
                    catalog,
                    workspaces,
                    vec![parent.to_string_lossy().to_string()],
                    now,
                )
                .map_err(|error| {
                    (
                        "conversation_filesystem_reference_identity_failed",
                        format!("{}: {}", error.code, error.message),
                    )
                })?;
                let display_name = bounded_display_name(&file_name);
                let media_type = filesystem_reference_media_type(&source);
                references.push(json!({
                    "referenceId": reference_id,
                    "workspaceId": workspace_ids[0],
                    "logicalPath": file_name,
                    "displayName": display_name,
                    "kind": "file",
                    "mediaType": media_type,
                    "byteLength": metadata.len(),
                }));
            }
            _ => {
                return Err((
                    "conversation_filesystem_reference_kind_invalid",
                    "Filesystem reference kind must be file or directory.".to_string(),
                ))
            }
        }
    }
    Ok(references)
}

fn cleanup_created_snapshot_roots(roots: &[PathBuf]) {
    for root in roots.iter().rev() {
        if let Err(error) = fs::remove_dir_all(root) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("[conversation-filesystem-reference-cleanup] {error}");
            }
        }
    }
}

/// A registered workdir, including one allocated by an earlier version, is a direct
/// child of the private store. Never broaden Session cleanup to a project directory.
pub(crate) fn registered_workdir_root(
    store: &FsPath,
    workspace: &ConversationWorkspaceRecord,
) -> std::io::Result<PathBuf> {
    let root = FsPath::new(&workspace.canonical_root);
    let location = store.parent().zip(store.file_name()).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid private store")
    })?;
    let expected_store = fs::canonicalize(location.0)?.join(location.1);
    if root.parent() != Some(expected_store.as_path()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "registered Session workdir is outside its store",
        ));
    }
    Ok(root.to_owned())
}

pub(crate) fn session_attachment_root(root: &FsPath, session_id: &str) -> PathBuf {
    root.join(reference_storage_segment(session_id))
}

pub(super) fn reference_storage_segment(value: &str) -> String {
    let hash = achbit_kernel_tools::hash_bytes(value.as_bytes());
    if cfg!(windows) {
        hash.replace(':', "-")
    } else {
        // Retain existing on-disk paths on platforms that allow colons.
        hash
    }
}

fn bounded_display_name(value: &str) -> String {
    value.chars().take(120).collect()
}

fn filesystem_reference_media_type(path: &FsPath) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "md" | "mdx" => "text/markdown",
        "json" => "application/json",
        "toml" => "application/toml",
        "yaml" | "yml" => "application/yaml",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "ts" | "tsx" => "text/typescript",
        "xml" | "svg" => "application/xml",
        "txt" | "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "rs" | "py" | "java"
        | "go" | "sh" | "zsh" | "bash" => "text/plain",
        _ => "application/octet-stream",
    }
}

pub(super) fn validate_message_filesystem_references(
    catalog: &ConversationCatalog,
    session_id: &str,
    command: &Value,
) -> Result<(), (&'static str, String)> {
    catalog.session(session_id).ok_or((
        "conversation_session_not_found",
        "Conversation not found.".to_string(),
    ))?;
    let Some(value) = command.get("filesystemReferences") else {
        return Ok(());
    };
    let references = value.as_array().ok_or((
        "conversation_filesystem_references_invalid",
        "filesystemReferences must be an array.".to_string(),
    ))?;
    if references.len() > MAX_MESSAGE_FILESYSTEM_REFERENCES {
        return Err((
            "conversation_filesystem_references_invalid",
            "A message can contain at most eight filesystem references.".to_string(),
        ));
    }
    let mut reference_ids = HashSet::new();
    let mut targets = HashSet::new();
    for reference in references {
        let object = reference.as_object().ok_or((
            "conversation_filesystem_reference_invalid",
            "Filesystem reference must be an object.".to_string(),
        ))?;
        let reference_id = reference
            .get("referenceId")
            .and_then(Value::as_str)
            .filter(|value| valid_id(value))
            .ok_or((
                "conversation_filesystem_reference_invalid",
                "Filesystem reference lacks a valid referenceId.".to_string(),
            ))?;
        let workspace_id = reference
            .get("workspaceId")
            .and_then(Value::as_str)
            .filter(|value| valid_id(value))
            .ok_or((
                "conversation_filesystem_reference_invalid",
                "Filesystem reference lacks a valid workspaceId.".to_string(),
            ))?;
        let logical_path = reference
            .get("logicalPath")
            .and_then(Value::as_str)
            .filter(|value| valid_reference_logical_path(value))
            .ok_or((
                "conversation_filesystem_reference_invalid",
                "Filesystem reference lacks a valid logicalPath.".to_string(),
            ))?;
        let display_name = reference
            .get("displayName")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or((
                "conversation_filesystem_reference_invalid",
                "Filesystem reference lacks displayName.".to_string(),
            ))?;
        let kind = reference.get("kind").and_then(Value::as_str).ok_or((
            "conversation_filesystem_reference_invalid",
            "Filesystem reference lacks kind.".to_string(),
        ))?;
        let workspace = catalog.workspace(workspace_id).ok_or((
            "conversation_filesystem_reference_not_found",
            "Filesystem reference is missing from the Host workspace catalog.".to_string(),
        ))?;
        if !reference_ids.insert(reference_id)
            || !targets.insert(format!("{workspace_id}\0{logical_path}"))
        {
            return Err((
                "conversation_filesystem_reference_mismatch",
                "Duplicate filesystem reference or Host workspace catalog mismatch.".to_string(),
            ));
        }
        let target = resolve_catalog_reference_path(workspace, logical_path)?;
        match kind {
            "directory" => {
                if object.len() != 5
                    || logical_path != "."
                    || workspace.display_name != display_name
                    || workspace.owner_session_id.is_some()
                    || !target.is_dir()
                {
                    return Err((
                        "conversation_filesystem_reference_mismatch",
                        "Directory reference differs from Host registration.".to_string(),
                    ));
                }
            }
            "file" => {
                let media_type = reference
                    .get("mediaType")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .ok_or((
                        "conversation_filesystem_reference_invalid",
                        "File reference lacks mediaType.".to_string(),
                    ))?;
                let byte_length = reference.get("byteLength").and_then(Value::as_u64).ok_or((
                    "conversation_filesystem_reference_invalid",
                    "File reference lacks byteLength.".to_string(),
                ))?;
                let metadata = target.metadata().map_err(|error| {
                    (
                        "conversation_filesystem_reference_unavailable",
                        format!("Failed to read referenced file metadata: {error}"),
                    )
                })?;
                let pasted = reference.get("source").is_some();
                if (pasted && reference["source"] != "pastedText")
                    || object.len() != if pasted { 8 } else { 7 }
                    || logical_path == "."
                    || workspace
                        .owner_session_id
                        .as_deref()
                        .is_some_and(|owner| owner != session_id)
                    || (pasted
                        && (workspace.owner_session_id.as_deref() != Some(session_id)
                            || workspace.session_workdir))
                    || !metadata.is_file()
                    || (pasted && metadata.len() != byte_length)
                    || (pasted && workspace.display_name != display_name)
                    || (!pasted
                        && target
                            .file_name()
                            .and_then(|name| name.to_str())
                            .map(bounded_display_name)
                            .as_deref()
                            != Some(display_name))
                    || filesystem_reference_media_type(&target) != media_type
                {
                    return Err((
                        "conversation_filesystem_reference_mismatch",
                        "File reference differs from Host registration.".to_string(),
                    ));
                }
            }
            _ => {
                return Err((
                    "conversation_filesystem_reference_kind_invalid",
                    "Filesystem reference kind must be file or directory.".to_string(),
                ))
            }
        }
    }
    Ok(())
}

pub(super) fn valid_reference_logical_path(value: &str) -> bool {
    if value.is_empty() || value.len() > 4_096 || value.contains('\0') || value.contains('\\') {
        return false;
    }
    if value == "." {
        return true;
    }
    !value.starts_with('/')
        && !value.ends_with('/')
        && value
            .split('/')
            .all(|segment| !segment.is_empty() && !matches!(segment, "." | ".."))
}

fn resolve_catalog_reference_path(
    workspace: &ConversationWorkspaceRecord,
    logical_path: &str,
) -> Result<PathBuf, (&'static str, String)> {
    let canonical_root = fs::canonicalize(&workspace.canonical_root).map_err(|error| {
        (
            "conversation_filesystem_reference_unavailable",
            format!("Host workspace root unavailable: {error}"),
        )
    })?;
    let requested = if logical_path == "." {
        canonical_root.clone()
    } else {
        canonical_root.join(logical_path)
    };
    let canonical = fs::canonicalize(requested).map_err(|error| {
        (
            "conversation_filesystem_reference_unavailable",
            format!("Host filesystem reference unavailable: {error}"),
        )
    })?;
    if !canonical.starts_with(&canonical_root) {
        return Err((
            "conversation_filesystem_reference_escape",
            "Filesystem reference escapes the Host workspace root.".to_string(),
        ));
    }
    Ok(canonical)
}

pub(super) fn command_file_input_media_types(
    state: &AppState,
    session_id: &str,
    command: &Value,
    projection: &Value,
) -> Result<Vec<String>, String> {
    if command["type"] == "message.submit"
        && matches!(
            projection["run"]["status"].as_str(),
            Some("running" | "waiting")
        )
    {
        let run_id = projection["run"]["runId"]
            .as_str()
            .ok_or("Missing runId for active run.")?;
        return state
            .local_agent
            .journal
            .run_provider_runtime(session_id, run_id, "agent")
            .map(|runtime| runtime.file_input_media_types)
            .map_err(|error| error.message);
    }
    let profile_id = command["profileId"]
        .as_str()
        .or_else(|| projection["modelSettings"]["profileId"].as_str());
    let gui = state.gui.lock().expect("gui state lock");
    crate::llm_transport::resolve_llm_profile(&gui, profile_id)
        .map(|profile| profile.file_input_media_types)
}

pub(super) fn validate_required_filesystem_plugins(
    settings: &Value,
    command: &Value,
    file_input_media_types: &[String],
) -> Result<(), (&'static str, String)> {
    let selected_uris = command
        .get("pluginSelections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|selection| selection.get("uri").and_then(Value::as_str))
        .collect::<HashSet<_>>();
    let Some(references) = command
        .get("filesystemReferences")
        .and_then(Value::as_array)
    else {
        return Ok(());
    };
    for media_type in references.iter().filter_map(|reference| {
        (reference.get("kind").and_then(Value::as_str) == Some("file"))
            .then(|| reference.get("mediaType").and_then(Value::as_str))
            .flatten()
    }) {
        if file_input_media_types
            .iter()
            .any(|accepted| accepted == media_type)
        {
            continue;
        }
        let required_uri =
            crate::local_agent_plugins::plugin_uri_for_activation_media_type(settings, media_type)
                .map_err(|message| ("plugin_catalog_unavailable", message))?;
        if media_type == "application/pdf" && required_uri.is_none() {
            return Err((
                "plugin_selection_unavailable",
                "PDF references require an available plugin declaring application/pdf activation."
                    .to_string(),
            ));
        }
        if let Some(uri) = required_uri {
            if !selected_uris.contains(uri.as_str()) {
                return Err((
                    "plugin_selection_required",
                    format!("File type {media_type} requires explicit selection of plugin {uri}."),
                ));
            }
        }
    }
    Ok(())
}
