use super::*;

pub(crate) async fn conversation_resource_read(
    State(state): State<HostState>,
    Path(session_id): Path<String>,
    Json(body): Json<ReadConversationResourceRequest>,
) -> Response {
    let resource = crate::conversation_resources::ResourceReference {
        workspace_id: body.workspace_id.clone(),
        file_grant: body.file_grant.clone(),
        change: body.change.clone(),
        logical_path: body.logical_path.clone(),
    };
    let records: Vec<String> = resource
        .change
        .iter()
        .map(|change| change.record_id.clone())
        .collect();
    let projection =
        match crate::conversation_resources::resource_projection(&state, &session_id, &records)
            .await
        {
            Ok(value) => value,
            Err(error) => return error.into_response(),
        };
    let target = match crate::conversation_resources::resolve_resource_for_read(
        &state,
        &session_id,
        &projection,
        &resource,
        matches!(body.format, Some(ResourceReadFormat::Path)),
    ) {
        Ok(path) => path,
        Err(error) => return error.into_response(),
    };
    if matches!(
        body.format,
        Some(ResourceReadFormat::Path | ResourceReadFormat::OpenPath)
    ) {
        let kind = if target.is_dir() {
            "directory"
        } else if target.is_file() {
            "file"
        } else {
            return ApiResponse::error(
                "conversation_resource_not_found",
                "Target file or directory not found.",
            )
            .into_response();
        };
        if kind == "file" && matches!(body.format, Some(ResourceReadFormat::OpenPath)) {
            return match tokio::task::spawn_blocking(move || {
                achbit_host_connection::selected_file::binary_hint(&target)
                    .map(|binary| json!({"path":target,"kind":kind,"binary":binary}))
            })
            .await
            {
                Ok(Ok(value)) => ApiResponse::ok(value),
                Ok(Err(error)) => ApiResponse::error("conversation_resource_read_failed", error),
                Err(error) => {
                    ApiResponse::error("conversation_resource_read_failed", error.to_string())
                }
            }
            .into_response();
        }
        let mut result = json!({"path":target,"kind":kind});
        // Branch snapshots can have ordinary workspace IDs. Only the catalog
        // knows whether a storage location is a user-facing file address.
        if let Some(id) = resource.workspace_id.as_deref() {
            let gui = state.gui.lock().expect("gui state lock");
            if gui
                .conversation_catalog
                .workspace(id)
                .is_some_and(|w| w.owner_session_id.is_some() && !w.session_workdir)
            {
                result["privateSnapshot"] = json!(true);
            }
        }
        return ApiResponse::ok(result).into_response();
    }
    if matches!(body.format, Some(ResourceReadFormat::Document)) {
        if body.start_byte.is_some() {
            return ApiResponse::error(
                "conversation_document_range_invalid",
                "Document previews do not accept text cursors.",
            )
            .into_response();
        }
        return match tokio::task::spawn_blocking(move || read_document_resource(&target)).await {
            Ok(Ok((media_type, bytes))) => {
                ([(axum::http::header::CONTENT_TYPE, media_type)], bytes).into_response()
            }
            Ok(Err(error)) => {
                ApiResponse::error("conversation_document_read_failed", error).into_response()
            }
            Err(error) => {
                ApiResponse::error("conversation_document_read_failed", error.to_string())
                    .into_response()
            }
        };
    }
    if matches!(body.format, Some(ResourceReadFormat::Image)) {
        if body.start_byte.is_some() {
            return ApiResponse::error(
                "conversation_image_range_invalid",
                "Image reads do not accept text cursors.",
            )
            .into_response();
        }
        return match read_reader_image(&target).await {
            Ok((media_type, bytes)) => {
                ([(axum::http::header::CONTENT_TYPE, media_type)], bytes).into_response()
            }
            Err(error) => {
                ApiResponse::error("conversation_image_read_failed", error).into_response()
            }
        };
    }
    match achbit_kernel_tools::text_range::read_text_range(
        &target,
        body.start_line.unwrap_or(1),
        body.start_byte,
        2000,
        262144,
    ) {
        Ok(mut read) => {
            read["workspaceId"] = json!(body.workspace_id);
            if let Some(grant) = body.file_grant {
                read["fileGrant"] = json!(grant);
            }
            read["logicalPath"] = json!(body.logical_path);
            ApiResponse::ok(read)
        }
        Err(error) => ApiResponse::error("conversation_resource_read_failed", &error),
    }
    .into_response()
}

pub(crate) async fn conversation_artifact_read(
    ReadyState(state): ReadyState,
    Path((session_id, artifact_id)): Path<(String, String)>,
) -> Response {
    let projection = match request_service(
        state.session_service.clone(),
        "resourceSnapshot",
        json!({"sessionId":session_id}),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error).into_response(),
    };
    let Some(artifact) = projection["artifacts"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["artifactId"] == artifact_id))
    else {
        return ApiResponse::error(
            "artifact_not_found",
            "This session does not contain the requested artifact.",
        )
        .into_response();
    };
    let Some(call_id) = artifact["callId"].as_str() else {
        return ApiResponse::error(
            "artifact_source_missing",
            "Artifact has no execution reference.",
        )
        .into_response();
    };
    let record = match state.local_agent.kernel.read_record(call_id) {
        Ok(Some(record)) => record,
        Ok(None) => {
            return ApiResponse::error(
                "artifact_record_missing",
                "Artifact execution record is missing.",
            )
            .into_response()
        }
        Err(error) => return ApiResponse::error(error.code, error.message).into_response(),
    };
    let source = record["output"]["artifacts"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["artifactId"] == artifact_id));
    let Some(source) = source.filter(|_| {
        record["sessionId"] == session_id && record["recordId"] == artifact["recordId"]
    }) else {
        return ApiResponse::error(
            "artifact_source_invalid",
            "Artifact execution ownership does not match.",
        )
        .into_response();
    };
    let (Some(path), Some(content_type)) = (
        source["contentRef"].as_str(),
        source["contentType"].as_str(),
    ) else {
        return ApiResponse::error(
            "artifact_content_unavailable",
            "This artifact has no archived content; its live target may be opened explicitly.",
        )
        .into_response();
    };
    let content_type = content_type.to_owned();
    let path = path.to_owned();
    match tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(&path).map_err(|error| format!("{path}: {error}"))?;
        let mut bytes = Vec::new();
        file.take(32 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() > 32 * 1024 * 1024 {
            return Err("artifact_preview_limit_exceeded: 32 MiB".into());
        }
        Ok::<_, String>(bytes)
    })
    .await
    {
        Ok(Ok(bytes)) => (
            [
                (axum::http::header::CONTENT_TYPE, content_type),
                (
                    axum::http::header::CACHE_CONTROL,
                    "private, immutable".into(),
                ),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(error)) => ApiResponse::error("artifact_read_failed", error).into_response(),
        Err(error) => ApiResponse::error("artifact_read_failed", error.to_string()).into_response(),
    }
}

pub(super) fn read_document_resource(path: &StdPath) -> Result<(&'static str, Vec<u8>), String> {
    const MAX_DOCUMENT_BYTES: u64 = 32 * 1024 * 1024;
    let suffix = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let media_type = match suffix.as_str() {
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html; charset=utf-8",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        _ => return Err("Document previews support HTML, PDF and Markdown files.".into()),
    };
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|error| error.to_string())?
        .take(MAX_DOCUMENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err("document_size_limit_exceeded".into());
    }
    if suffix == "pdf" {
        if !bytes.starts_with(b"%PDF-") {
            return Err("document_invalid_pdf".into());
        }
    } else {
        std::str::from_utf8(&bytes)
            .map_err(|error| format!("file_encoding_unsupported: {error}"))?;
    }
    Ok((media_type, bytes))
}

// The read cap also applies to files that grow after opening.
fn read_image_bytes(path: &StdPath) -> Result<Vec<u8>, String> {
    use achbit_kernel_tools::file_content::MAX_IMAGE_INPUT_BYTES;

    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|error| error.to_string())?
        .take(MAX_IMAGE_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    check_image_size(&bytes)?;
    Ok(bytes)
}

pub(super) async fn read_reader_image(
    path: &StdPath,
) -> Result<(&'static str, bytes::Bytes), String> {
    let bytes = crate::attachment_image::read_source(path.to_owned()).await?;
    if let Some(media) = achbit_kernel_tools::file_content::image_type_from_header(&bytes) {
        return crate::attachment_image::prepare(bytes, media).await;
    }
    check_image_size(&bytes)?; // Display-only formats keep their previous bounds.
    let media = if bytes.starts_with(b"BM") {
        "image/bmp"
    } else if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        // SVG is XML and has no fixed magic bytes. The Reader's image element
        // handles its encoding and reports a decode error for invalid documents.
        "image/svg+xml"
    } else {
        return Err("Unsupported image resource.".into());
    };
    Ok((media, bytes))
}

pub(crate) fn read_image_resource(path: &StdPath) -> Result<(&'static str, Vec<u8>), String> {
    let bytes = read_image_bytes(path)?;
    Ok((provider_image_type(&bytes)?, bytes))
}

fn check_image_size(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > achbit_kernel_tools::file_content::MAX_IMAGE_INPUT_BYTES {
        return Err("Image exceeds the 8 MiB read limit.".into());
    }
    Ok(())
}

fn provider_image_type(bytes: &[u8]) -> Result<&'static str, String> {
    achbit_kernel_tools::file_content::image_type_from_header(bytes)
        .ok_or_else(|| "Expected a PNG, JPEG, GIF or WebP image.".into())
}

pub(crate) fn image_media_type(bytes: &[u8]) -> Result<&'static str, String> {
    check_image_size(bytes)?;
    provider_image_type(bytes)
}

pub(crate) async fn resolve_provider_images(
    state: &AppState,
    session_id: &str,
    messages: &mut [crate::local_agent_api::LocalProviderMessage],
    image_input: bool,
) -> Result<(), String> {
    use base64::Engine;
    for message in messages {
        if !message.tool_images.is_empty() {
            if !image_input {
                return Err("The current model does not declare image input. Use a vision model to view tool screenshots.".into());
            }
            if message.role != "user" {
                return Err("A tool screenshot must be supplied as current visual input.".into());
            }
            for image in &message.tool_images {
                let record = state
                    .local_agent
                    .kernel
                    .read_record(&image.call_id)
                    .map_err(|error| error.message)?
                    .ok_or("Tool record not found.")?;
                if record["sessionId"].as_str() != Some(session_id)
                    || record["outcome"] != "completed"
                {
                    return Err(
                        "Screenshots must come from completed tool records in this session.".into(),
                    );
                }
                let id = &image.artifact_id;
                let declared = record["output"]["modelImages"]
                    .as_array()
                    .is_some_and(|images| images.iter().any(|image| image["artifactId"] == *id));
                if !declared {
                    return Err("The tool did not declare this visual result.".into());
                }
                let artifact = record["output"]["artifacts"]
                    .as_array()
                    .and_then(|items| items.iter().find(|item| item["artifactId"] == *id))
                    .ok_or("Screenshot artifact not found.")?;
                if artifact["contentMode"] != "fixed" {
                    return Err("Screenshots must be fixed artifacts.".into());
                }
                let path = artifact["contentRef"]
                    .as_str()
                    .ok_or("Archived screenshot content is missing.")?;
                let (media, bytes) = read_image_resource(StdPath::new(path))?;
                message
                    .image_data
                    .push(crate::local_agent_api::LocalProviderImage {
                        media_type: media.into(),
                        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                    });
            }
        }
        for image in &message.images {
            if !image_input {
                return Err(
                    "The model does not declare image input. Select a vision model or enable image input in model settings.".into(),
                );
            }
            let root = {
                let gui = state.gui.lock().expect("gui state lock");
                if let Some(error) = &gui.conversation_catalog_error {
                    return Err(error.clone());
                }
                let workspace = gui
                    .conversation_catalog
                    .workspace(&image.workspace_id)
                    .ok_or("Image attachment directory not found.")?;
                if workspace
                    .owner_session_id
                    .as_deref()
                    .is_some_and(|owner| owner != session_id)
                {
                    return Err("The image reference belongs to another session.".into());
                }
                // Exact images explicitly supplied by the user are model inputs.
                // This does not grant tools access to the source file or its parent.
                workspace.canonical_root.clone()
            };
            message
                .image_data
                .push(read_provider_image(&root, image).await?);
        }
    }
    Ok(())
}

fn provider_attachment_path(root: &str, logical_path: &str) -> Result<std::path::PathBuf, String> {
    crate::host_inspection::selected_path(StdPath::new(root), logical_path, false)
        .map_err(|error| format!("Cannot open attachment {logical_path}: {error}"))
}

pub(super) async fn read_provider_image(
    root: &str,
    image: &crate::local_agent_api::LocalProviderImageReference,
) -> Result<crate::local_agent_api::LocalProviderImage, String> {
    use base64::Engine;
    let path = provider_attachment_path(root, &image.logical_path)?;
    let source = crate::attachment_image::read_source(path).await?;
    let (media, bytes) = crate::attachment_image::prepare(source, &image.media_type).await?;
    Ok(crate::local_agent_api::LocalProviderImage {
        media_type: media.into(),
        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

pub(crate) fn resolve_provider_files(
    state: &AppState,
    session_id: &str,
    messages: &mut [crate::local_agent_api::LocalProviderMessage],
    file_input_media_types: &[String],
) -> Result<(), String> {
    for message in messages {
        for file in &message.files {
            if !file_input_media_types.contains(&file.media_type) {
                return Err(
                    "The current model does not declare this native file input type.".into(),
                );
            }
            let workspace = {
                let gui = state.gui.lock().expect("gui state lock");
                if let Some(error) = &gui.conversation_catalog_error {
                    return Err(error.clone());
                }
                gui.conversation_catalog
                    .workspace(&file.workspace_id)
                    .ok_or("File attachment directory not found.")?
                    .clone()
            };
            message
                .file_data
                .push(read_provider_file(&workspace, session_id, file)?);
        }
    }
    Ok(())
}

pub(super) fn read_provider_file(
    workspace: &ConversationWorkspaceRecord,
    session_id: &str,
    file: &crate::local_agent_api::LocalProviderFileReference,
) -> Result<crate::local_agent_api::LocalProviderFile, String> {
    use base64::Engine;
    if workspace.workspace_id != file.workspace_id
        || workspace
            .owner_session_id
            .as_deref()
            .is_some_and(|owner| owner != session_id)
    {
        return Err("The file reference belongs to another session.".into());
    }
    if file.media_type != "application/pdf" {
        return Err("Only PDF is supported for native file input.".into());
    }
    let path = provider_attachment_path(&workspace.canonical_root, &file.logical_path)?;
    let (media, bytes) = read_document_resource(&path)?;
    if media != file.media_type {
        return Err("File contents do not match the attachment format.".into());
    }
    Ok(crate::local_agent_api::LocalProviderFile {
        filename: file.display_name.clone(),
        media_type: media.into(),
        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

pub(crate) async fn conversation_change_read(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(body): Json<ReadFileChangeRequest>,
) -> Json<ApiResponse> {
    let projection = match request_service(
        state.session_service,
        "resourceSnapshot",
        json!({ "sessionId": session_id, "recordIds": [&body.record_id] }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    let change = projection["activities"]
        .as_array()
        .and_then(|activities| {
            activities.iter().find(|activity| {
                activity["tool"]["recordId"].as_str() == Some(body.record_id.as_str())
            })
        })
        .and_then(|activity| activity["tool"]["fileChanges"].as_array())
        .and_then(|changes| changes.get(body.index));
    let Some(change) = change else {
        return ApiResponse::error("file_change_not_found", "Change record not found.");
    };
    read_file_change_response(change)
}

pub(super) fn read_file_change_response(change: &Value) -> Json<ApiResponse> {
    let read = |side: &Value| -> Result<Value, (&str, String)> {
        if side["exists"] == false {
            return Ok(Value::Null);
        }
        if let Some(error) = side["error"].as_str() {
            return Err(("file_change_content_unavailable", error.to_string()));
        }
        let path = side["contentRef"].as_str().ok_or((
            "file_change_content_unavailable",
            "file_change_content_missing".to_string(),
        ))?;
        achbit_kernel_tools::file_content::read_text_file_for_llm(StdPath::new(path))
            .map(|read| json!(read.content))
            .map_err(|error| {
                if error.classification.binary {
                    (
                        "file_change_binary_content",
                        format!(
                            "{} is binary. Line counts and line-by-line comparisons are unavailable.",
                            change["path"].as_str().unwrap_or("File")
                        ),
                    )
                } else {
                    ("file_change_content_unavailable", error.message)
                }
            })
    };
    match (read(&change["before"]), read(&change["after"])) {
        (Ok(before), Ok(after)) => ApiResponse::ok(
            json!({ "workspaceId": change["workspaceId"], "path": change["path"], "before": before, "after": after }),
        ),
        (Err((code, error)), _) | (_, Err((code, error))) => ApiResponse::error(code, &error),
    }
}
