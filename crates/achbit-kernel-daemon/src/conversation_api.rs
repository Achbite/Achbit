pub(crate) mod branch;
use crate::conversation_catalog::{
    automatic_conversation_title, canonical_folder_path, clean_title, workspace_display_name,
    ConversationCatalog, ConversationProjectRecord, ConversationSessionRecord,
    ConversationTitleSource, ConversationWorkspaceRecord, WorkspaceBindingDisplayRecord,
};
use crate::prelude::*;
use crate::HostState;
use crate::ReadyState;
use crate::{ApiResponse, AppState, SessionServiceError, SessionServiceProcess};
use axum::response::{sse::Event, IntoResponse, Response, Sse};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::convert::Infallible;
use std::io::Read;
use std::path::Path as StdPath;

const MAX_MESSAGE_FILESYSTEM_REFERENCES: usize = 8;
const MAX_REFERENCE_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_REFERENCE_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateConversationSessionRequest {
    session_id: Option<String>,
    workspace_paths: Option<Vec<String>>,
    project_id: Option<String>,
    profile_id: Option<String>,
    recipe: Option<Value>,
    subagent_settings: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateAgentSessionRequest {
    session_id: String,
    display_title: String,
    workspace_bindings: Vec<WorkspaceBindingDisplayRecord>,
    profile_id: String,
    agent_context: Value,
    recipe: Option<Value>,
    subagent_settings: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateConversationProjectRequest {
    title: String,
    #[serde(default)]
    workspace_paths: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UpdateConversationProjectRequest {
    title: Option<String>,
    workspace_paths: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UpdateConversationSessionRequest {
    title: Option<String>,
    /// Missing keeps the current classification; JSON null moves to the independent list.
    #[serde(default, deserialize_with = "deserialize_project_id_update")]
    project_id: Option<Option<String>>,
}

fn deserialize_project_id_update<'de, D>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadConversationResourceRequest {
    workspace_id: Option<String>,
    file_grant: Option<crate::conversation_resources::FileGrantReference>,
    change: Option<crate::conversation_resources::ChangeReference>,
    logical_path: String,
    start_byte: Option<u64>,
    start_line: Option<u64>,
    format: Option<ResourceReadFormat>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ResourceReadFormat {
    Text,
    Image,
    Document,
    Path,
    OpenPath,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AttachConversationDirectoryIndexRequest {
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ResolveConversationFilesystemReferencesRequest {
    references: Vec<FilesystemReferencePathInput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FilesystemReferencePathInput {
    path: String,
    kind: String,
}

pub(crate) async fn conversation_read(
    State(host): State<HostState>,
    Path(session_id): Path<String>,
    Json(mut body): Json<Value>,
) -> Response {
    let Some(query) = body.as_object_mut() else {
        return ApiResponse::error("conversation_read_invalid", "读取选项必须是对象。")
            .into_response();
    };
    if query.contains_key("sessionId") {
        return ApiResponse::error("conversation_read_invalid", "sessionId 使用请求路径。")
            .into_response();
    }
    let reader = matches!(
        query.get("view").and_then(Value::as_str),
        Some("transcript" | "overview")
    );
    query.insert("sessionId".into(), Value::String(session_id));
    let service = if reader {
        host.conversation_reader().await
    } else {
        host.execution
            .admit(false)
            .map(|services| services.session_service)
    };
    let service = match service {
        Ok(service) => service,
        Err(error) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                session_service_error(error),
            )
                .into_response()
        }
    };
    match request_service(service, "read", body).await {
        Ok(value) => ApiResponse::ok(value).into_response(),
        Err(error) => session_service_error(error).into_response(),
    }
}

async fn visible_session_ids(
    reader: crate::local_agent_store::SessionCatalogReader,
    ids: Vec<String>,
) -> Result<Vec<String>, crate::local_agent_store::LocalAgentStoreError> {
    tokio::task::spawn_blocking(move || {
        reader.visible_sessions(&ids.iter().map(String::as_str).collect::<Vec<_>>())
    })
    .await
    .map_err(|error| {
        crate::local_agent_store::LocalAgentStoreError::new(
            "session_creation_read_failed",
            error.to_string(),
        )
    })?
}

// Only the Host's provisioning receipt makes a native collaboration Session private to
// its team. Reusing an existing user Session in an attempt keeps its sidebar entry.
pub(crate) fn sidebar_member_sessions(catalog: &StdPath) -> Result<HashSet<String>, String> {
    let db = crate::conversation_catalog::catalog_connection(catalog)?;
    let initialized: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='collab_attempts' AND type='table')",
        [], |row| row.get(0),
    ).map_err(|error| error.to_string())?;
    if !initialized {
        return Ok(HashSet::new());
    }
    let mut query = db
        .prepare(
            "SELECT DISTINCT a.data->>'$.provisionedSessionId' FROM collab_attempts a
         JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         WHERE json_type(a.data,'$.provisionedSessionId')='text'
           AND json_type(t.data,'$.ownerSessionId')='text'
           AND a.data->>'$.provisionedSessionId' != t.data->>'$.ownerSessionId'",
        )
        .map_err(|error| error.to_string())?;
    let rows = query
        .query_map([], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<_, _>>()
        .map_err(|error| error.to_string())
}

async fn visible_catalog_response(
    gui: &Mutex<crate::GuiState>,
    reader: &crate::local_agent_store::SessionCatalogReader,
    management: bool,
) -> Json<ApiResponse> {
    let (mut value, ids, catalog_path) = {
        let gui = gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let catalog = &gui.conversation_catalog;
        let value = if management {
            catalog.management_value()
        } else {
            catalog.public_value()
        };
        (
            value,
            catalog
                .sessions
                .iter()
                .map(|session| session.id.clone())
                .collect::<Vec<_>>(),
            gui.paths.catalog_store_path.clone(),
        )
    };
    let reader = reader.clone();
    let visible =
        tokio::task::spawn_blocking(move || -> Result<HashSet<String>, (&'static str, String)> {
            let pending = crate::session_deletion::pending_members(&catalog_path)
                .map_err(|error| ("conversation_delete_cleanup_failed", error))?;
            let private = sidebar_member_sessions(&catalog_path)
                .map_err(|error| ("conversation_catalog_unavailable", error))?;
            let archived = crate::storage_management::archived_ids(&catalog_path)
                .map_err(|error| ("conversation_catalog_unavailable", error))?;
            let candidates: Vec<_> = ids
                .iter()
                .filter(|id| {
                    !private.contains(*id) && !pending.contains_key(*id) && !archived.contains(*id)
                })
                .map(String::as_str)
                .collect();
            let mut visible: HashSet<_> = reader
                .visible_sessions(&candidates)
                .map_err(|error| (error.code, error.message))?
                .into_iter()
                .collect();
            visible.extend(pending.into_values().filter(|id| !private.contains(id)));
            Ok(visible)
        })
        .await;
    let visible = match visible {
        Ok(Ok(ids)) => ids,
        Ok(Err((code, message))) => return ApiResponse::error(code, message),
        Err(error) => {
            return ApiResponse::error("conversation_catalog_unavailable", error.to_string())
        }
    };
    value["sessions"]
        .as_array_mut()
        .expect("catalog sessions")
        .retain(|session| visible.contains(session["id"].as_str().expect("catalog session id")));
    ApiResponse::ok(value)
}

pub(crate) async fn conversation_catalog_get(State(state): State<HostState>) -> Json<ApiResponse> {
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

pub(crate) async fn conversation_catalog_events(State(state): State<HostState>) -> Response {
    let mut changes = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error).into_response();
        }
        gui.conversation_catalog.changes.subscribe()
    };
    let stream = async_stream::stream! {
        let shutdown = crate::wait_for_host_shutdown();
        tokio::pin!(shutdown);
        // Subscribe before ready so the client can read a baseline without a gap.
        yield Ok::<_, Infallible>(Event::default().event("ready").data("{}"));
        loop {
            let changed = tokio::select! {
                biased;
                _ = &mut shutdown => break,
                changed = changes.changed() => changed,
            };
            if changed.is_err() { break; }
            yield Ok(Event::default().event("change").data("{}"));
        }
    };
    Sse::new(stream)
        .keep_alive(axum::response::sse::KeepAlive::default())
        .into_response()
}

pub(crate) async fn conversation_statuses_get(ReadyState(state): ReadyState) -> Response {
    let session_ids: Vec<String> = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error).into_response();
        }
        gui.conversation_catalog
            .sessions
            .iter()
            .map(|session| session.id.clone())
            .collect()
    };
    let session_ids = match visible_session_ids(state.catalog_reader.clone(), session_ids).await {
        Ok(ids) => ids,
        Err(error) => return ApiResponse::error(error.code, error.message).into_response(),
    };
    match request_service(
        state.session_service.clone(),
        "statuses",
        json!({ "sessionIds": session_ids, "includeReadingWindowCapability": true }),
    )
    .await
    {
        Ok(mut value) if value["readingWindowVersion"] == 1 && value["statuses"].is_array() => (
            [("x-achbit-reading-window", "1")],
            ApiResponse::ok(value["statuses"].take()),
        )
            .into_response(),
        // An older bridge or alternative service returns the original array and no capability.
        Ok(value) => ApiResponse::ok(value).into_response(),
        Err(error) => session_service_error(error).into_response(),
    }
}

pub(crate) async fn conversation_skill_settings_get(
    ReadyState(state): ReadyState,
) -> Json<ApiResponse> {
    let settings = state
        .gui
        .lock()
        .expect("gui state lock")
        .user_settings
        .clone();
    match crate::local_agent_plugins::skill_settings_projection(&settings) {
        Ok(projection) => ApiResponse::ok(projection),
        Err(error) => ApiResponse::error("skill_catalog_unavailable", error),
    }
}

pub(crate) async fn conversation_plugin_catalog_get(
    ReadyState(state): ReadyState,
) -> Json<ApiResponse> {
    let settings = state
        .gui
        .lock()
        .expect("gui state lock")
        .user_settings
        .clone();
    match crate::local_agent_plugins::plugin_catalog_projection(&settings) {
        Ok(catalog) => ApiResponse::ok(catalog),
        Err(error) => ApiResponse::error("plugin_catalog_unavailable", error),
    }
}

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
            return ApiResponse::error("conversation_resource_not_found", "目标文件或目录不存在。")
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
        return ApiResponse::ok(json!({"path":target,"kind":kind})).into_response();
    }
    if matches!(body.format, Some(ResourceReadFormat::Document)) {
        if body.start_byte.is_some() {
            return ApiResponse::error(
                "conversation_document_range_invalid",
                "文档预览不接受文本游标。",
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
                "图片读取不接受文本游标。",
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

fn read_document_resource(path: &StdPath) -> Result<(&'static str, Vec<u8>), String> {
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
        _ => return Err("文档预览支持 HTML、PDF 和 Markdown 文件。".into()),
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

async fn read_reader_image(path: &StdPath) -> Result<(&'static str, bytes::Bytes), String> {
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
        return Err("当前资源不是支持的图片。".into());
    };
    Ok((media, bytes))
}

pub(crate) fn read_image_resource(path: &StdPath) -> Result<(&'static str, Vec<u8>), String> {
    let bytes = read_image_bytes(path)?;
    Ok((provider_image_type(&bytes)?, bytes))
}

fn check_image_size(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > achbit_kernel_tools::file_content::MAX_IMAGE_INPUT_BYTES {
        return Err("图片超过 8 MiB 读取限额。".into());
    }
    Ok(())
}

fn provider_image_type(bytes: &[u8]) -> Result<&'static str, String> {
    achbit_kernel_tools::file_content::image_type_from_header(bytes)
        .ok_or_else(|| "当前资源不是支持的 PNG、JPEG、GIF 或 WebP 图片。".into())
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
                return Err("当前模型未声明图片输入能力，请使用视觉模型查看工具截图。".into());
            }
            if message.role != "user" {
                return Err("工具截图必须作为当前视觉输入提供。".into());
            }
            for image in &message.tool_images {
                let record = state
                    .local_agent
                    .kernel
                    .read_record(&image.call_id)
                    .map_err(|error| error.message)?
                    .ok_or("工具记录不存在。")?;
                if record["sessionId"].as_str() != Some(session_id)
                    || record["outcome"] != "completed"
                {
                    return Err("截图必须来自当前会话已完成的工具记录。".into());
                }
                let id = &image.artifact_id;
                let declared = record["output"]["modelImages"]
                    .as_array()
                    .is_some_and(|images| images.iter().any(|image| image["artifactId"] == *id));
                if !declared {
                    return Err("工具未声明该视觉结果。".into());
                }
                let artifact = record["output"]["artifacts"]
                    .as_array()
                    .and_then(|items| items.iter().find(|item| item["artifactId"] == *id))
                    .ok_or("截图产物不存在。")?;
                if artifact["contentMode"] != "fixed" {
                    return Err("截图必须是固定归档产物。".into());
                }
                let path = artifact["contentRef"]
                    .as_str()
                    .ok_or("截图归档内容缺失。")?;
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
                    "当前模型未声明图片输入能力，请切换视觉模型或在模型设置中启用图片输入。".into(),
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
                    .ok_or("图片附件目录不存在。")?;
                if workspace
                    .owner_session_id
                    .as_deref()
                    .is_some_and(|owner| owner != session_id)
                {
                    return Err("图片引用不属于当前会话。".into());
                }
                // Exact images explicitly supplied by the user are model inputs.
                // This does not grant tools access to the source file or its parent.
                workspace.canonical_root.clone()
            };
            let path = crate::host_inspection::resolve_workspace_read_path(
                StdPath::new(&root),
                &image.logical_path,
            )
            .map_err(|error| error.message)?;
            let source = crate::attachment_image::read_source(path).await?;
            let (media, bytes) =
                crate::attachment_image::prepare(source, &image.media_type).await?;
            message
                .image_data
                .push(crate::local_agent_api::LocalProviderImage {
                    media_type: media.into(),
                    base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                });
        }
    }
    Ok(())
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
                return Err("当前模型未声明该原生文件输入类型。".into());
            }
            let workspace = {
                let gui = state.gui.lock().expect("gui state lock");
                if let Some(error) = &gui.conversation_catalog_error {
                    return Err(error.clone());
                }
                gui.conversation_catalog
                    .workspace(&file.workspace_id)
                    .ok_or("文件附件目录不存在。")?
                    .clone()
            };
            message
                .file_data
                .push(read_provider_file(&workspace, session_id, file)?);
        }
    }
    Ok(())
}

fn read_provider_file(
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
        return Err("文件引用不属于当前会话。".into());
    }
    if file.media_type != "application/pdf" {
        return Err("当前原生文件输入仅支持 PDF。".into());
    }
    let path = crate::host_inspection::resolve_workspace_read_path(
        StdPath::new(&workspace.canonical_root),
        &file.logical_path,
    )
    .map_err(|error| error.message)?;
    let (media, bytes) = read_document_resource(&path)?;
    if media != file.media_type {
        return Err("文件内容与附件格式不一致。".into());
    }
    Ok(crate::local_agent_api::LocalProviderFile {
        filename: file.display_name.clone(),
        media_type: media.into(),
        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadFileChangeRequest {
    record_id: String,
    index: usize,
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
        return ApiResponse::error("file_change_not_found", "变更记录不存在。");
    };
    read_file_change_response(change)
}

fn read_file_change_response(change: &Value) -> Json<ApiResponse> {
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
                            "{} 是二进制文件，不提供文本行数和逐行对比。",
                            change["path"].as_str().unwrap_or("文件")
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

pub(crate) async fn conversation_filesystem_references_resolve(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(body): Json<ResolveConversationFilesystemReferencesRequest>,
) -> Json<ApiResponse> {
    if !valid_id(&session_id) {
        return ApiResponse::error("conversation_session_identity_invalid", "对话身份无效。");
    }
    if body.references.is_empty() || body.references.len() > MAX_MESSAGE_FILESYSTEM_REFERENCES {
        return ApiResponse::error(
            "conversation_filesystem_references_invalid",
            "单次消息必须附加一至八个文件系统引用。",
        );
    }
    let references = {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if gui.conversation_catalog.session(&session_id).is_none() {
            return ApiResponse::error("conversation_session_not_found", "对话不存在。");
        }
        let mut workspaces = Vec::new();
        if let Err(error) = check_session_write(&gui, &session_id) {
            return session_service_error(error);
        }
        let references = match resolve_filesystem_references(
            &gui.conversation_catalog,
            &mut workspaces,
            &body.references,
            &crate::now_text(),
        ) {
            Ok(value) => value,
            Err((code, message)) => {
                return ApiResponse::error(code, message);
            }
        };
        if let Err(error) = persist_catalog_rows(&mut gui, workspaces, None, None) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
        references
    };
    ApiResponse::ok(json!(references))
}

pub(crate) async fn conversation_directory_index_attach(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(body): Json<AttachConversationDirectoryIndexRequest>,
) -> Json<ApiResponse> {
    if !valid_id(&session_id) {
        return ApiResponse::error("conversation_session_identity_invalid", "对话身份无效。");
    }
    let canonical_root = match canonical_folder_path(&body.path) {
        Ok(value) => value,
        Err(error) => return ApiResponse::error("conversation_directory_index_invalid", error),
    };
    let binding = {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if gui.conversation_catalog.session(&session_id).is_none() {
            return ApiResponse::error("conversation_session_not_found", "对话不存在。");
        }
        let mut workspaces = Vec::new();
        if let Err(error) = check_session_write(&gui, &session_id) {
            return session_service_error(error);
        }
        let workspace_ids = match prepare_roots(
            &gui.conversation_catalog,
            &mut workspaces,
            vec![canonical_root],
            &crate::now_text(),
        ) {
            Ok(value) => value,
            Err(error) => return session_service_error(error),
        };
        let binding = binding_snapshot(&gui.conversation_catalog, &workspaces, &workspace_ids)
            .into_iter()
            .next()
            .expect("registered workspace has display binding");
        if let Err(error) = persist_catalog_rows(&mut gui, workspaces, None, None) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
        binding
    };
    let before = match request_service(
        state.session_service.clone(),
        "snapshot",
        json!({ "sessionId": session_id }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if before
        .get("workspaceBindings")
        .and_then(Value::as_array)
        .is_some_and(|bindings| {
            bindings.iter().any(|candidate| {
                candidate.get("workspaceId").and_then(Value::as_str)
                    == Some(binding.workspace_id.as_str())
            })
        })
    {
        return ApiResponse::ok(before);
    }
    let command_id = match random_id("command") {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    let reply = match request_service(
        state.session_service.clone(),
        "submit",
        json!({
            "command": {
                "schemaVersion": "achbit.command.v3",
                "type": "session.directory-index.attach",
                "commandId": command_id,
                "sessionId": session_id,
                "workspaceBinding": {
                    "workspaceId": binding.workspace_id,
                    "displayName": binding.display_name,
                },
            }
        }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if reply.get("status").and_then(Value::as_str) == Some("rejected") {
        return ApiResponse::error(
            reply
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("session_directory_index_rejected"),
            reply
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("目录索引未被 Session 接受。"),
        );
    }
    match request_service(
        state.session_service,
        "snapshot",
        json!({ "sessionId": session_id }),
    )
    .await
    {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => session_service_error(error),
    }
}

pub(crate) async fn conversation_directory_index_detach(
    ReadyState(state): ReadyState,
    Path((session_id, workspace_id)): Path<(String, String)>,
) -> Json<ApiResponse> {
    if !valid_id(&session_id) || !valid_id(&workspace_id) {
        return ApiResponse::error(
            "conversation_directory_index_identity_invalid",
            "目录索引身份无效。",
        );
    }
    let before = match request_service(
        state.session_service.clone(),
        "snapshot",
        json!({ "sessionId": session_id }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if !before
        .get("sessionDirectoryIndexes")
        .and_then(Value::as_array)
        .is_some_and(|bindings| {
            bindings.iter().any(|binding| {
                binding.get("workspaceId").and_then(Value::as_str) == Some(&workspace_id)
            })
        })
    {
        return ApiResponse::error(
            "session_directory_index_not_attached",
            "该目录不是当前 Session 可移除的对话目录索引。",
        );
    }
    let command_id = match random_id("command") {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    let reply = match request_service(
        state.session_service.clone(),
        "submit",
        json!({
            "command": {
                "schemaVersion": "achbit.command.v3",
                "type": "session.directory-index.detach",
                "commandId": command_id,
                "sessionId": session_id,
                "workspaceId": workspace_id,
            }
        }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if reply.get("status").and_then(Value::as_str) == Some("rejected") {
        return ApiResponse::error(
            reply
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("session_directory_index_rejected"),
            reply
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("目录索引未被 Session 接受。"),
        );
    }
    match request_service(
        state.session_service,
        "snapshot",
        json!({ "sessionId": session_id }),
    )
    .await
    {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => session_service_error(error),
    }
}

/// This is the only catalog surface allowed to reveal canonical roots. It is
/// consumed by an explicit folder picker/project-management dialog, never by
/// an ordinary conversation projection.
pub(crate) async fn conversation_catalog_management_get(
    ReadyState(state): ReadyState,
) -> Json<ApiResponse> {
    visible_catalog_response(&state.gui, &state.catalog_reader, true).await
}

pub(crate) async fn conversation_project_create(
    ReadyState(state): ReadyState,
    Json(body): Json<CreateConversationProjectRequest>,
) -> Json<ApiResponse> {
    let title = match clean_title(&body.title) {
        Ok(value) => value,
        Err(error) => return ApiResponse::error("conversation_project_title_invalid", error),
    };
    let roots = match canonical_roots(&body.workspace_paths) {
        Ok(value) => value,
        Err(error) => return ApiResponse::error("conversation_project_workspace_invalid", error),
    };
    let id = match random_id("project") {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    let now = crate::now_text();
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let mut workspaces = Vec::new();
        let workspace_ids =
            match prepare_roots(&gui.conversation_catalog, &mut workspaces, roots, &now) {
                Ok(value) => value,
                Err(error) => {
                    return session_service_error(error);
                }
            };
        let project = ConversationProjectRecord {
            id,
            title,
            workspace_ids,
            created_at: now.clone(),
            updated_at: now,
        };
        if let Err(error) = persist_catalog_rows(&mut gui, workspaces, Some(project), None) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

pub(crate) async fn conversation_project_update(
    ReadyState(state): ReadyState,
    Path(project_id): Path<String>,
    Json(body): Json<UpdateConversationProjectRequest>,
) -> Json<ApiResponse> {
    if body.title.is_none() && body.workspace_paths.is_none() {
        return ApiResponse::error(
            "conversation_project_update_empty",
            "项目更新至少需要 title 或 workspacePaths。",
        );
    }
    let title = match body.title.as_deref() {
        Some(value) => match clean_title(value) {
            Ok(value) => Some(value),
            Err(error) => return ApiResponse::error("conversation_project_title_invalid", error),
        },
        None => None,
    };
    let roots = match body.workspace_paths.as_deref() {
        Some(paths) => match canonical_roots(paths) {
            Ok(value) => Some(value),
            Err(error) => {
                return ApiResponse::error("conversation_project_workspace_invalid", error)
            }
        },
        None => None,
    };
    let sync_workspaces = roots.is_some();
    let now = crate::now_text();
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let Some(mut project) = gui.conversation_catalog.project(&project_id).cloned() else {
            return ApiResponse::error("conversation_project_not_found", "项目不存在。");
        };
        let mut workspaces = Vec::new();
        if let Some(title) = title {
            project.title = title;
        }
        if let Some(roots) = roots {
            project.workspace_ids =
                match prepare_roots(&gui.conversation_catalog, &mut workspaces, roots, &now) {
                    Ok(value) => value,
                    Err(error) => {
                        return session_service_error(error);
                    }
                };
        }
        project.updated_at = now;
        if let Err(error) = persist_catalog_rows(&mut gui, workspaces, Some(project), None) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
    }
    if sync_workspaces {
        if let Err(error) = sync_project_workspaces(&state, &project_id, None).await {
            return session_service_error(error);
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

/// Project metadata selects roots; each Session commits its own effective bindings.
async fn sync_project_workspaces(
    state: &AppState,
    project_id: &str,
    only_session: Option<&str>,
) -> Result<(), SessionServiceError> {
    let sessions = {
        let gui = state.gui.lock().expect("gui state lock");
        let db = crate::conversation_catalog::catalog_connection(&gui.paths.catalog_store_path)
            .map_err(|e| SessionServiceError::new("conversation_catalog_unavailable", e))?;
        gui.conversation_catalog
            .sessions
            .iter()
            .filter(|session| {
                session.project_id.as_deref() == Some(project_id)
                    && only_session.is_none_or(|id| session.id == id)
            })
            .map(|session| {
                crate::collaboration::scope_domain::base_bindings(
                    &db,
                    &session.id,
                    Some(project_id),
                )
                .map(|bindings| (session.id.clone(), bindings))
                .map_err(|e| SessionServiceError::new("conversation_catalog_unavailable", e))
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    for (session_id, bindings) in sessions {
        let reply = request_service(state.session_service.clone(), "submit", json!({"command":{
            "schemaVersion":"achbit.command.v3", "type":"session.workspaces.set",
            "sessionId":session_id, "commandId":random_id("workspace-sync")?, "workspaceBindings":bindings,
        }})).await?;
        require_workspace_command(&reply)?;
        let mut gui = state.gui.lock().expect("gui state lock");
        let mut session = gui
            .conversation_catalog
            .session(&session_id)
            .cloned()
            .ok_or_else(|| {
                SessionServiceError::new("conversation_session_not_found", "同步期间会话已移除。")
            })?;
        if session.project_id.as_deref() != Some(project_id) {
            return Err(SessionServiceError::new(
                "project_workspace_sync_conflict",
                "同步期间会话所属项目已变化。",
            ));
        }
        session.workspace_bindings = bindings.clone();
        session.updated_at = crate::now_text();
        persist_catalog_rows(&mut gui, Vec::new(), None, Some(session)).map_err(|error| {
            SessionServiceError::new("conversation_catalog_write_failed", error)
        })?;
    }
    Ok(())
}

fn require_workspace_command(reply: &Value) -> Result<(), SessionServiceError> {
    if reply["status"] == "accepted" {
        return Ok(());
    }
    Err(SessionServiceError::new(
        reply["error"]["code"]
            .as_str()
            .unwrap_or("workspace_update_rejected"),
        reply["error"]["message"]
            .as_str()
            .unwrap_or("工作区修改未被接纳。"),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RemoveProjectOptions {
    #[serde(default)]
    allow_history_sharing: bool,
}

pub(crate) async fn conversation_project_delete(
    ReadyState(state): ReadyState,
    Path(project_id): Path<String>,
    axum::extract::Query(options): axum::extract::Query<RemoveProjectOptions>,
) -> Json<ApiResponse> {
    let now = crate::now_text();
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if gui.conversation_catalog.project(&project_id).is_none() {
            return ApiResponse::error("conversation_project_not_found", "项目不存在。");
        }
        let path = gui.paths.catalog_store_path.clone();
        if let Err(error) = gui.conversation_catalog.remove_project(
            &path,
            &project_id,
            &now,
            options.allow_history_sharing,
        ) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

pub(crate) async fn conversation_session_create(
    ReadyState(state): ReadyState,
    Json(mut body): Json<CreateConversationSessionRequest>,
) -> Json<ApiResponse> {
    if let Some(settings) = body.subagent_settings.as_ref() {
        if let Err(error) = crate::local_agent_store::validate_subagent_settings(settings) {
            return ApiResponse::error(error.code, error.message);
        }
    }
    let recipe = match body
        .recipe
        .as_ref()
        .map(crate::local_agent_recipe::AgentRecipe::decode)
        .transpose()
    {
        Ok(recipe) => recipe,
        Err(error) => return ApiResponse::error("agent_recipe_invalid", error),
    };
    if let Some(recipe) = &recipe {
        if body.profile_id.is_some()
            && recipe.profile_id.is_some()
            && body.profile_id != recipe.profile_id
        {
            return ApiResponse::error(
                "agent_recipe_model_conflict",
                "Model selection conflicts with the Agent recipe.",
            );
        }
        body.profile_id = body.profile_id.or_else(|| recipe.profile_id.clone());
    }
    let session_id = match body.session_id {
        Some(value) if valid_id(&value) => value,
        Some(_) => {
            return ApiResponse::error(
                "session_identity_invalid",
                "sessionId 不是有效本地会话标识。",
            )
        }
        None => match random_id("session") {
            Ok(value) => value,
            Err(error) => return session_service_error(error),
        },
    };
    if body.project_id.is_some() && body.workspace_paths.is_some() {
        return ApiResponse::error(
            "conversation_binding_source_conflict",
            "项目会话使用项目 binding 模板，不能同时提交 workspacePaths。",
        );
    }

    let now = crate::now_text();
    let (profile_id, bindings, recipe, subagent_settings) = {
        // A root copies one completed preference edit; never mix A's model with B's delegation.
        let _preferences = state.local_agent.conversation_preferences.lock().await;
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if gui.conversation_catalog.session(&session_id).is_some() {
            return ApiResponse::error("conversation_session_exists", "对话已经存在。");
        }
        if let Err(error) = check_session_write(&gui, &session_id) {
            return session_service_error(error);
        }
        let profile_id = match selected_profile_id(&gui, body.profile_id.as_deref()) {
            Ok(value) => value,
            Err((code, message)) => return ApiResponse::error(code, message),
        };
        let mut workspaces = Vec::new();
        let bindings = if let Some(project_id) = body.project_id.as_deref() {
            match gui
                .conversation_catalog
                .project_binding_snapshot(project_id)
            {
                Ok(value) => value,
                Err(code) => return ApiResponse::error(code, "项目不存在。"),
            }
        } else {
            let roots = match canonical_roots(body.workspace_paths.as_deref().unwrap_or(&[])) {
                Ok(value) => value,
                Err(error) => return ApiResponse::error("conversation_workspace_invalid", error),
            };
            let workspace_ids =
                match prepare_roots(&gui.conversation_catalog, &mut workspaces, roots, &now) {
                    Ok(value) => value,
                    Err(error) => {
                        return session_service_error(error);
                    }
                };
            let bindings = binding_snapshot(&gui.conversation_catalog, &workspaces, &workspace_ids);
            if let Err(error) = persist_catalog_rows(&mut gui, workspaces, None, None) {
                return ApiResponse::error("conversation_catalog_write_failed", error);
            }
            bindings
        };
        let draft_effort_only = body.subagent_settings.is_some()
            && body
                .recipe
                .as_ref()
                .and_then(Value::as_object)
                .is_some_and(|fields| fields.len() == 1 && fields.contains_key("reasoningEffort"));
        let mut recipe = if gui.user_settings["agent.minimalMode"] == true
            && (recipe.is_none() || draft_effort_only)
        {
            // An explicit draft effort does not replace the Host-selected work mode.
            let mut minimal = crate::local_agent_recipe::AgentRecipe::minimal_coding();
            minimal.reasoning_effort = recipe.and_then(|value| value.reasoning_effort);
            Some(minimal)
        } else {
            recipe
        };
        if recipe
            .as_ref()
            .and_then(|value| value.reasoning_effort.as_ref())
            .is_none()
        {
            let profiles = gui
                .llm_profiles
                .usable()
                .expect("validated selected profile");
            if let Some(effort) = profiles["profiles"]
                .as_array()
                .expect("validated profiles")
                .iter()
                .find(|profile| profile["id"] == profile_id && profile["thinking"] != "disabled")
                .and_then(|profile| profile["reasoningEffort"].as_str())
            {
                recipe.get_or_insert_with(Default::default).reasoning_effort = Some(effort.into());
            }
        }
        let subagent_settings = match body.subagent_settings {
            Some(selected) => selected,
            None => match crate::local_agent_api::subagent_defaults(&gui.user_settings) {
                Ok(defaults) => defaults,
                Err(error) => return ApiResponse::error(error.code, error.message),
            },
        };
        (profile_id, bindings, recipe, subagent_settings)
    };

    create_registered_session(
        &state,
        ConversationSessionRecord {
            id: session_id,
            title: "新对话".into(),
            title_source: Some(crate::conversation_catalog::ConversationTitleSource::Initial),
            workspace_bindings: bindings,
            project_id: body.project_id,
            profile_id: Some(profile_id),
            created_at: now.clone(),
            updated_at: now,
        },
        None,
        recipe.map(|recipe| json!(recipe)),
        Some(subagent_settings),
        None,
    )
    .await
}

/// Shared Host creation path. Session retains the journal; catalog records only presentation/bindings.
async fn create_registered_session(
    state: &AppState,
    session: ConversationSessionRecord,
    agent_context: Option<Value>,
    recipe: Option<Value>,
    subagent_settings: Option<Value>,
    branch: Option<&branch::PreparedBranch>,
) -> Json<ApiResponse> {
    let session_id = session.id.clone();
    let mut creation = json!({
        "sessionId": session.id,
        "displayTitle": session.title,
        "workspaceBindings": session.workspace_bindings,
        "profileId": session.profile_id,
    });
    if let Some(branch) = branch {
        creation["branch"] = json!(branch.origin);
    }
    if let Some(recipe) = recipe {
        creation["recipe"] = recipe;
    }
    if let Some(context) = agent_context {
        creation["agentContext"] = context;
    }
    if let Some(settings) = subagent_settings {
        creation["subagentSettings"] = settings;
    }
    let projection =
        match request_service(state.session_service.clone(), "createSession", creation).await {
            Ok(value) => value,
            Err(error) => return session_service_error(error),
        };
    let persist_result: Result<(), (&'static str, String)> = {
        let mut gui = state.gui.lock().expect("gui state lock");
        if gui.conversation_catalog.session(&session_id).is_some() {
            Err((
                "conversation_session_exists",
                "同一 sessionId 在创建期间被占用。".to_string(),
            ))
        } else if session
            .project_id
            .as_deref()
            .is_some_and(|project_id| gui.conversation_catalog.project(project_id).is_none())
        {
            Err((
                "conversation_project_changed_during_creation",
                "项目在 Session 创建期间已被删除。".to_string(),
            ))
        } else {
            if let Some(branch) = branch {
                branch.publish(&mut gui, session)
            } else {
                persist_catalog_rows(&mut gui, Vec::new(), None, Some(session))
            }
            .map_err(|error| ("conversation_catalog_write_failed", error))
        }
    };
    if let Err((code, error)) = persist_result {
        let rollback = request_service(
            state.session_service.clone(),
            "deleteSession",
            json!({ "sessionId": session_id, "unstartedOnly": true }),
        )
        .await;
        return session_creation_failure(code, error, rollback);
    }
    ApiResponse::ok(projection)
}

fn session_creation_failure(
    code: &'static str,
    mut message: String,
    rollback: Result<Value, SessionServiceError>,
) -> Json<ApiResponse> {
    if let Err(error) = rollback {
        message.push_str(&format!(
            " [deleteSession] {}: {}",
            error.code, error.message
        ));
    }
    ApiResponse::error(code, message)
}

pub(crate) async fn create_agent_session(
    state: AppState,
    body: CreateAgentSessionRequest,
) -> Json<ApiResponse> {
    if !valid_id(&body.session_id) {
        return ApiResponse::error(
            "session_identity_invalid",
            "sessionId 不是有效本地会话标识。",
        );
    }
    if let Err(error) =
        crate::local_agent_store::validate_agent_context(&body.agent_context, &body.session_id)
    {
        return ApiResponse::error(error.code, error.message);
    }
    if let Some(settings) = body.subagent_settings.as_ref() {
        if let Err(error) = crate::local_agent_store::validate_subagent_settings(settings) {
            return ApiResponse::error(error.code, error.message);
        }
    }
    let title = match clean_title(&body.display_title) {
        Ok(title) => title,
        Err(error) => return ApiResponse::error("conversation_session_title_invalid", error),
    };
    let parent_id = body.agent_context["parentSessionId"]
        .as_str()
        .expect("validated parent");
    let parent_run = body.agent_context["parentRunId"]
        .as_str()
        .expect("validated run");
    let parent_context = match state.local_agent.journal.agent_context(parent_id) {
        Ok(context) => context,
        Err(error) => return ApiResponse::error(error.code, error.message),
    };
    let owner_id = parent_context
        .as_ref()
        .map(|context| context["ownerSessionId"].as_str().expect("validated owner"))
        .unwrap_or(parent_id);
    if body.agent_context["ownerSessionId"] != owner_id {
        return ApiResponse::error(
            "agent_owner_mismatch",
            "子 Agent owner 必须沿父会话的已记录谱系继承。",
        );
    }
    let parent_bindings = match state
        .local_agent
        .journal
        .run_workspace_binding_ids(parent_id, parent_run)
    {
        Ok(bindings) => bindings,
        Err(error) => return ApiResponse::error(error.code, error.message),
    };
    let now = crate::now_text();
    let session = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        for id in [parent_id, owner_id, &body.session_id] {
            if let Err(error) = check_session_write(&gui, id) {
                return session_service_error(error);
            }
        }
        if gui.conversation_catalog.session(&body.session_id).is_some() {
            return ApiResponse::error("conversation_session_exists", "对话已经存在。");
        }
        if gui.conversation_catalog.session(parent_id).is_none() {
            return ApiResponse::error("conversation_session_not_found", "父会话不存在。");
        }
        let profile_id = match selected_profile_id(&gui, Some(&body.profile_id)) {
            Ok(profile) => profile,
            Err((code, message)) => return ApiResponse::error(code, message),
        };
        let mut seen = HashSet::new();
        let mut bindings = Vec::new();
        for binding in &body.workspace_bindings {
            let Some(workspace) = gui.conversation_catalog.workspace(&binding.workspace_id) else {
                return ApiResponse::error(
                    "agent_workspace_unavailable",
                    "父工作目录不在 Host catalog 中。",
                );
            };
            if !parent_bindings.contains(&binding.workspace_id)
                || workspace.display_name != binding.display_name
                || !seen.insert(&binding.workspace_id)
            {
                return ApiResponse::error(
                    "agent_workspace_mismatch",
                    "子 Agent 只能继承父 run 已绑定的目录，且身份与名称必须一致。",
                );
            }
            // Private file snapshots and scratch directories stay with their owning Session.
            if workspace.owner_session_id.is_none() {
                bindings.push(binding.clone());
            }
        }
        ConversationSessionRecord {
            id: body.session_id.clone(),
            title,
            title_source: Some(crate::conversation_catalog::ConversationTitleSource::Manual),
            workspace_bindings: bindings,
            project_id: None,
            profile_id: Some(profile_id),
            created_at: now.clone(),
            updated_at: now,
        }
    };
    let parent_recipe = match state.local_agent.journal.agent_recipe(parent_id) {
        Ok(recipe) => recipe,
        Err(error) => return ApiResponse::error(error.code, error.message),
    };
    let mut recipe = match body
        .recipe
        .as_ref()
        .map(crate::local_agent_recipe::AgentRecipe::decode)
        .transpose()
    {
        Ok(Some(recipe)) => recipe,
        Ok(None) => crate::local_agent_recipe::AgentRecipe {
            tools: parent_recipe.tools.clone(),
            permission_policy: parent_recipe.permission_policy.clone(),
            workspace_sandbox: parent_recipe.workspace_sandbox.clone(),
            ..Default::default()
        },
        Err(error) => return ApiResponse::error("agent_recipe_invalid", error),
    };
    if recipe.product_components.is_none() {
        recipe.product_components = parent_recipe.product_components.clone();
    }
    recipe.tools.inherit_missing(
        &parent_recipe.tools,
        body.recipe.as_ref().and_then(|value| value.get("tools")),
    );
    if recipe.file_scope.is_none() {
        recipe.file_scope = parent_recipe.file_scope.clone();
    }
    recipe.restrict_file_tools();
    if recipe.file_scope.as_ref().is_some_and(|scope| {
        !session
            .workspace_bindings
            .iter()
            .any(|b| b.workspace_id == scope.workspace_id)
    }) {
        return ApiResponse::error(
            "agent_file_scope_workspace_unavailable",
            "The file ceiling requires an inherited project workspace.",
        );
    }
    if let Err(error) = parent_recipe.validate_child(&recipe) {
        return ApiResponse::error("agent_policy_not_grantable", error);
    }
    let parent_permissions = match state
        .local_agent
        .journal
        .run_permission_settings(parent_id, parent_run)
    {
        Ok(permissions) => permissions,
        Err(error) => return ApiResponse::error(error.code, error.message),
    };
    recipe.permissions = match crate::local_agent_recipe::inherit_permissions(
        &parent_permissions,
        recipe.permissions.as_ref(),
    ) {
        Ok(permissions) => Some(permissions),
        Err(error) => return ApiResponse::error("agent_permission_not_grantable", error),
    };
    let created = create_registered_session(
        &state,
        session,
        Some(body.agent_context),
        Some(json!(recipe)),
        body.subagent_settings,
        None,
    )
    .await;
    if !created.0.ok {
        return created;
    }
    let initialized = async {
        ensure_session_workdir(&state, &body.session_id).await?;
        request_service(
            state.session_service.clone(),
            "snapshot",
            json!({"sessionId":body.session_id}),
        )
        .await
    }
    .await;
    match initialized {
        Ok(projection) => ApiResponse::ok(projection),
        Err(mut error) => {
            let cleanup = delete_conversation_session(state, body.session_id, true, None).await;
            if !cleanup.0.ok {
                error.message.push_str(&format!(
                    " [deleteSession] {}: {}",
                    cleanup.0.error.expect("error response code"),
                    cleanup.0.message.expect("error response message")
                ));
            }
            session_service_error(error)
        }
    }
}

pub(crate) async fn conversation_session_update(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(body): Json<UpdateConversationSessionRequest>,
) -> Json<ApiResponse> {
    if body.title.is_none() && body.project_id.is_none() {
        return ApiResponse::error(
            "conversation_session_update_empty",
            "会话更新至少需要 title 或 projectId。",
        );
    }
    let title = match body.title.as_deref() {
        Some(value) => match clean_title(value) {
            Ok(value) => Some(value),
            Err(error) => return ApiResponse::error("conversation_session_title_invalid", error),
        },
        None => None,
    };
    let now = crate::now_text();
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if let Err(error) = check_session_write(&gui, &session_id) {
            return session_service_error(error);
        }
        let Some(mut session) = gui.conversation_catalog.session(&session_id).cloned() else {
            return ApiResponse::error("conversation_session_not_found", "对话不存在。");
        };
        let renamed = title.is_some();
        if let Some(title) = title {
            session.title = title;
            session.title_source = Some(ConversationTitleSource::Manual);
        }
        if let Some(project_id) = body.project_id.as_ref() {
            if project_id
                .as_deref()
                .is_some_and(|id| gui.conversation_catalog.project(id).is_none())
            {
                return ApiResponse::error("conversation_project_not_found", "项目不存在。");
            }
            session.project_id = project_id.clone();
        }
        session.updated_at = now;
        if let Err(error) = persist_catalog_rows(&mut gui, Vec::new(), None, Some(session)) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
        if renamed {
            if let Some(task) = gui.conversation_title_tasks.remove(&session_id) {
                task.abort();
            }
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DeleteConversationOptions {
    inactive_preview: Option<String>,
}

pub(crate) async fn conversation_session_delete(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Query(options): Query<DeleteConversationOptions>,
) -> Json<ApiResponse> {
    if options.inactive_preview.is_some() {
        return inactive_preview_changed();
    }
    delete_conversation_session(state, session_id, false, None).await
}

// Older Hosts ignore query parameters on ordinary DELETE. Keep this operation
// on a distinct path so a missing route or stripped query cannot delete a chat.
pub(crate) async fn conversation_inactive_delete(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Query(options): Query<DeleteConversationOptions>,
) -> Json<ApiResponse> {
    let Some(preview) = options
        .inactive_preview
        .filter(|token| crate::storage_management::valid_inactive_preview(token))
    else {
        return inactive_preview_changed();
    };
    delete_conversation_session(state, session_id, false, Some(preview)).await
}

fn inactive_preview_changed() -> Json<ApiResponse> {
    ApiResponse::error(
        "storage_inactive_preview_changed",
        "请刷新后重新确认非活跃对话。",
    )
}

async fn delete_conversation_session(
    state: AppState,
    session_id: String,
    unstarted_only: bool,
    inactive_preview: Option<String>,
) -> Json<ApiResponse> {
    let (catalog_path, pending) = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = &gui.conversation_catalog_error {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let path = gui.paths.catalog_store_path.clone();
        let pending = match crate::session_deletion::pending_root(&path, &session_id) {
            Ok(root) => root,
            Err(error) => return ApiResponse::error("conversation_delete_cleanup_failed", error),
        };
        if pending.is_none() && gui.conversation_catalog.session(&session_id).is_none() {
            return ApiResponse::error("conversation_session_not_found", "对话不存在。");
        }
        (path, pending)
    };
    if inactive_preview.is_some() && pending.is_some() {
        return inactive_preview_changed();
    }
    // A request for a member cannot widen into deletion of the enclosing family.
    if pending.as_ref().is_some_and(|root| root != &session_id) {
        return ApiResponse::error("session_delete_in_progress", "该会话所属家族正在删除。");
    }
    let Some(_claim) = crate::session_deletion::ActiveDeletion::claim(&catalog_path, &session_id)
    else {
        return ApiResponse::error("session_delete_in_progress", "该会话正在删除。");
    };
    if pending.is_none() {
        // The older bridge rejects non-boolean trackCleanup. A guarded deletion
        // must never degrade to an ordinary deletion under an older Session.
        let tracking = inactive_preview
            .map(|token| json!({"inactivePreview":token}))
            .unwrap_or(json!(true));
        let result = request_service(
            state.session_service.clone(),
            "deleteSession",
            json!({
                "sessionId":session_id, "unstartedOnly":unstarted_only, "trackCleanup":tracking
            }),
        )
        .await;
        match result {
            Ok(receipt) => {
                if let Err(error) = deletion_cleanup_ids(&receipt, &session_id, false) {
                    return ApiResponse::error("conversation_delete_receipt_invalid", error);
                }
            }
            Err(error) if error.code == "session_delete_partial" => {
                if let Some(details) = error.details.as_ref() {
                    if deletion_cleanup_ids(details, &session_id, true).is_ok() {
                        return partial_deletion_response(error, &[], &[]);
                    }
                }
                return session_service_error(error);
            }
            Err(error) => return deletion_error(error),
        };
    }
    let members = match crate::session_deletion::members(&catalog_path, &session_id) {
        Ok(members) if !members.is_empty() => members,
        Ok(_) => {
            return ApiResponse::error(
                "conversation_delete_receipt_invalid",
                "Host 删除清单不存在。",
            )
        }
        Err(error) => return ApiResponse::error("conversation_delete_cleanup_failed", error),
    };
    let family: HashSet<&str> = members.iter().map(|member| member.id.as_str()).collect();
    // A native CLI must still see its own private history to acknowledge release.
    for member in &members {
        if let Err(error) =
            crate::external_agent::release_member_accounts_in_scope(&catalog_path, &member.id).await
        {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
        if let Err(error) =
            crate::session_deletion::release_vendor_threads(&catalog_path, &member.id).await
        {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
    }
    // An interrupted deletion may have committed only a prefix of the archives.
    // Re-enter Session ownership checks for every archive that still exists.
    for member in &members {
        match state.local_agent.journal.has_archive(&member.id) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) => return ApiResponse::error(error.code, error.message),
        }
        let receipt = match request_service(
            state.session_service.clone(),
            "deleteSession",
            json!({"sessionId":member.id}),
        )
        .await
        {
            Ok(receipt) => receipt,
            Err(error) => return deletion_error(error),
        };
        match deletion_cleanup_ids(&receipt, &member.id, false) {
            Ok(ids) if ids.iter().all(|id| family.contains(id.as_str())) => {}
            Ok(_) => {
                return ApiResponse::error(
                    "conversation_delete_receipt_invalid",
                    "Session 删除回执超出已登记的家族。",
                )
            }
            Err(error) => return ApiResponse::error("conversation_delete_receipt_invalid", error),
        }
    }
    // The durable fence remains until the directories and catalog are both gone.
    for member in &members {
        {
            let mut gui = state.gui.lock().expect("gui state lock");
            if let Some(task) = gui.conversation_title_tasks.remove(&member.id) {
                task.abort();
            }
            match crate::session_deletion::member(&state, &gui, &member.id) {
                Ok(current) if current == *member => {}
                Ok(_) => {
                    return ApiResponse::error(
                        "conversation_delete_cleanup_failed",
                        "私有目录归属与删除清单不一致。",
                    )
                }
                Err(error) => return ApiResponse::error(error.code, error.message),
            }
        }
        if let Err(error) = crate::session_deletion::remove_roots(&catalog_path, member) {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
    }
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        let ids = members
            .into_iter()
            .map(|member| member.id)
            .collect::<Vec<_>>();
        if let Err(error) =
            gui.conversation_catalog
                .finish_session_deletion(&catalog_path, &ids, Some(&session_id))
        {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

fn deletion_error(error: SessionServiceError) -> Json<ApiResponse> {
    match error.code.as_str() {
        "session_delete_active_run" => {
            ApiResponse::error("conversation_session_active", error.message)
        }
        "session_not_found" => ApiResponse::error("conversation_session_not_found", error.message),
        _ => session_service_error(error),
    }
}

pub(crate) async fn recover_session_deletions(state: AppState) {
    let roots = {
        let gui = state.gui.lock().expect("gui state lock");
        crate::session_deletion::pending_roots(&gui.paths.catalog_store_path)
    };
    match roots {
        Ok(roots) => {
            for root in roots {
                let reply =
                    delete_conversation_session(state.clone(), root.clone(), false, None).await;
                if !reply.0.ok {
                    eprintln!(
                        "Resume session deletion {root}: {:?} {:?}",
                        reply.0.error, reply.0.message
                    );
                }
            }
        }
        Err(error) => eprintln!("Read pending session deletions: {error}"),
    }
}

fn deletion_cleanup_ids(
    receipt: &Value,
    session_id: &str,
    partial: bool,
) -> Result<Vec<String>, String> {
    let read_ids = |field: &str| -> Result<Vec<String>, String> {
        let values = receipt
            .get(field)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("Session 删除回执缺少 {field}。"))?;
        let mut unique = HashSet::new();
        values
            .iter()
            .map(|value| {
                let id = value
                    .as_str()
                    .filter(|id| valid_id(id))
                    .ok_or_else(|| format!("Session 删除回执 {field} 包含无效标识。"))?;
                if !unique.insert(id) {
                    return Err(format!("Session 删除回执 {field} 包含重复标识。"));
                }
                Ok(id.to_string())
            })
            .collect()
    };
    let deleted = read_ids("deletedSessionIds")?;
    if partial {
        let remaining = read_ids("remainingSessionIds")?;
        if deleted.is_empty()
            || !remaining.iter().any(|id| id == session_id)
            || deleted.iter().any(|id| remaining.contains(id))
        {
            return Err("Session 部分删除回执未明确区分已删除和剩余会话。".into());
        }
    } else if receipt["deleted"] != true || !deleted.iter().any(|id| id == session_id) {
        return Err("Session 删除回执未确认请求会话已删除。".into());
    }
    Ok(deleted)
}

fn partial_deletion_response(
    mut error: SessionServiceError,
    cleaned_ids: &[String],
    cleanup_errors: &[String],
) -> Json<ApiResponse> {
    // Only called after validating the structured Session deletion receipt.
    let details = error.details.as_mut().expect("validated deletion details");
    details["hostCleanedSessionIds"] = json!(cleaned_ids);
    if !cleanup_errors.is_empty() {
        details["hostCleanupErrors"] = json!(cleanup_errors);
        error
            .message
            .push_str(&format!(" [Host cleanup] {}", cleanup_errors.join("; ")));
    }
    session_service_error(error)
}

const INPUT_FILE_THRESHOLD: usize = 32 * 1024;

fn check_session_write(gui: &crate::GuiState, session_id: &str) -> Result<(), SessionServiceError> {
    let pending = crate::session_deletion::pending_root(&gui.paths.catalog_store_path, session_id)
        .map_err(|error| SessionServiceError::new("conversation_catalog_unavailable", error))?;
    if let Some(root) = pending {
        return Err(SessionServiceError::new(
            "session_delete_in_progress",
            format!("会话正在清理。可通过原会话 {root} 重试删除。"),
        ));
    }
    Ok(())
}

fn save_input_resource(
    state: &AppState,
    session_id: &str,
    input_id: &str,
    content: &str,
) -> Result<Value, String> {
    let mut display_name: String = content
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("粘贴的文本")
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(80)
        .collect();
    if display_name.is_empty() {
        display_name = "粘贴的文本".to_string();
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
                "单条输入超过 32 MiB 接纳限额；原文未被截断或提交。",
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

pub(crate) async fn conversation_command_submit(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(mut command): Json<Value>,
) -> Json<ApiResponse> {
    if command.get("sessionId").and_then(Value::as_str) != Some(&session_id) {
        return ApiResponse::error("session_identity_mismatch", "命令 sessionId 与路径不一致。");
    }
    if let Err(error) = check_session_write(&state.gui.lock().expect("gui state lock"), &session_id)
    {
        return session_service_error(error);
    }
    let input_field = match command["type"].as_str() {
        Some("message.submit") => Some("text"),
        Some("context.focus") => Some("task"),
        _ => None,
    };
    let title_input = input_field.map(|field| {
        command[field]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(8_000)
            .collect::<String>()
    });
    if let Some(field) = input_field {
        if command
            .get("filesystemReferences")
            .is_some_and(|value| !value.is_array())
        {
            return ApiResponse::error(
                "filesystem_reference_invalid",
                "filesystemReferences 必须是数组。",
            );
        }
        if let Some(content) = command[field]
            .as_str()
            .filter(|content| content.len() > INPUT_FILE_THRESHOLD)
        {
            let input_id = match command["commandId"].as_str() {
                Some(id) => id,
                None => return ApiResponse::error("command_identity_missing", "缺少 commandId。"),
            };
            let saved = match save_input_resource(&state, &session_id, input_id, content) {
                Ok(value) => value,
                Err(error) => return ApiResponse::error("input_resource_save_failed", &error),
            };
            command[field] = if field == "task" {
                json!(
                    include_str!("../../../contracts/agent-runtime/focus-attachment.txt")
                        .trim_end()
                )
            } else {
                json!("")
            };
            let mut references = command["filesystemReferences"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            references.push(saved["reference"].clone());
            command["filesystemReferences"] = json!(references);
        }
    }
    if command.get("type").and_then(Value::as_str) == Some("session.directory-index.attach") {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if let Err((code, message)) = validate_directory_index_attach_command(
            &gui.conversation_catalog,
            &session_id,
            &command,
        ) {
            return ApiResponse::error(code, message);
        }
    }
    if matches!(
        command.get("type").and_then(Value::as_str),
        Some("message.submit" | "context.focus")
    ) {
        let file_input_media_types =
            if command["filesystemReferences"]
                .as_array()
                .is_some_and(|references| {
                    references.iter().any(|reference| {
                        reference["kind"] == "file" && reference["mediaType"] == "application/pdf"
                    })
                })
            {
                let projection = match request_service(
                    state.session_service.clone(),
                    "snapshot",
                    json!({"sessionId":session_id}),
                )
                .await
                {
                    Ok(projection) => projection,
                    Err(error) => return session_service_error(error),
                };
                match command_file_input_media_types(&state, &session_id, &command, &projection) {
                    Ok(media_types) => media_types,
                    Err(message) => {
                        return ApiResponse::error("provider_file_capability_unavailable", message)
                    }
                }
            } else {
                Vec::new()
            };
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if let Err((code, message)) =
            validate_message_filesystem_references(&gui.conversation_catalog, &session_id, &command)
        {
            return ApiResponse::error(code, message);
        }
        if let Err((code, message)) = validate_required_filesystem_plugins(
            &gui.user_settings,
            &command,
            &file_input_media_types,
        ) {
            return ApiResponse::error(code, message);
        }
    }
    if input_field.is_some() {
        if let Err(error) = ensure_session_workdir(&state, &session_id).await {
            return session_service_error(error);
        }
    }
    if command["type"] == "session.workspaces.set" {
        return ApiResponse::error(
            "project_workspace_management_required",
            "请通过项目工作区管理修改基础目录。",
        );
    }
    if command["type"] == "plan.respond" && command["response"]["kind"] == "confirm" {
        if let Err(error) = confirm_plan_workspaces(&state, &session_id, &command).await {
            return session_service_error(error);
        }
    }
    let settings_edit = matches!(
        command["type"].as_str(),
        Some("session.model-settings.set" | "session.subagent-settings.set")
    );
    let _preferences = if settings_edit {
        Some(state.local_agent.conversation_preferences.lock().await)
    } else {
        None
    };
    let reply = match request_service(
        state.session_service.clone(),
        "submit",
        json!({ "command": command.clone() }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if reply.get("status").and_then(Value::as_str) == Some("accepted") {
        // Session returns `replayed`, not `accepted`, for a repeated commandId.
        if settings_edit {
            let saved = match request_service(
                state.session_service.clone(),
                "snapshot",
                json!({"sessionId":session_id}),
            )
            .await
            {
                Ok(projection)
                    if projection["sessionId"] == session_id
                        && projection["agentContext"].is_null() =>
                {
                    let state = state.clone();
                    tokio::task::spawn_blocking(move || {
                        crate::settings_api::save_conversation_defaults(&state, &projection)
                    })
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result)
                }
                Ok(projection) if projection["sessionId"] == session_id => Ok(()), // child never owns user defaults
                Ok(_) => Err("session_projection_identity_mismatch".into()),
                Err(error) => Err(format!("{}: {}", error.code, error.message)),
            };
            if let Err(error) = saved {
                return ApiResponse::error_with_data(
                    "conversation_defaults_save_failed",
                    format!("会话设置已保存，但新会话默认值未能确认保存：{error}"),
                    json!({"sessionCommitted":true,"defaultsSaved":false,"commandReply":reply}),
                );
            }
        }
        if let (Some(text), Some(command_id)) =
            (title_input.as_deref(), command["commandId"].as_str())
        {
            if let Err(error) = schedule_conversation_title(
                &state,
                &session_id,
                command_id,
                text,
                &command["filesystemReferences"],
            )
            .await
            {
                eprintln!("[conversation-title] session={session_id} command={command_id} {error}");
            }
        }
    }
    if reply.get("status").and_then(Value::as_str) != Some("rejected") {
        let automatic_title = command
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| matches!(*kind, "message.submit" | "context.focus"))
            .and_then(|kind| {
                command
                    .get(if kind == "message.submit" {
                        "text"
                    } else {
                        "task"
                    })
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
                    .or_else(|| command["filesystemReferences"][0]["displayName"].as_str())
            })
            .map(automatic_conversation_title);
        let active_profile_id = command
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| matches!(*kind, "message.submit" | "context.focus"))
            .and_then(|_| command.get("profileId"))
            .and_then(Value::as_str);
        let mut gui = state.gui.lock().expect("gui state lock");
        if gui.conversation_catalog_error.is_none() {
            if let Some(mut session) = gui.conversation_catalog.session(&session_id).cloned() {
                if session.title == "新对话"
                    && session.title_source == Some(ConversationTitleSource::Initial)
                {
                    if let Some(title) = automatic_title.filter(|title| !title.is_empty()) {
                        session.title = title;
                    }
                }
                if let Some(profile_id) = active_profile_id {
                    session.profile_id = Some(profile_id.into());
                }
                session.updated_at = crate::now_text();
                if let Err(error) = persist_catalog_rows(&mut gui, Vec::new(), None, Some(session))
                {
                    eprintln!("[conversation-catalog] {error}");
                }
            }
        }
    }
    ApiResponse::ok(reply)
}

/// Joining a directory is a user decision attached to this exact pending Plan.
async fn confirm_plan_workspaces(
    state: &AppState,
    session_id: &str,
    command: &Value,
) -> Result<(), SessionServiceError> {
    let projection = request_service(
        state.session_service.clone(),
        "snapshot",
        json!({"sessionId":session_id}),
    )
    .await?;
    let plan = &projection["pendingPlan"];
    // Ordinary confirmations and replay remain owned by Session's command admission.
    let Some(requests) = plan["workspaceRequests"]
        .as_array()
        .filter(|requests| !requests.is_empty())
    else {
        return Ok(());
    };
    if command["schemaVersion"] != "achbit.command.v3"
        || !command["commandId"].as_str().is_some_and(valid_id)
    {
        return Err(SessionServiceError::new(
            "conversation_command_invalid",
            "计划确认命令无效。",
        ));
    }
    if plan["planId"] != command["planId"]
        || plan["revision"] != command["revision"]
        || plan["runId"] != command["runId"]
    {
        return Err(SessionServiceError::new(
            "plan_response_stale",
            "该计划已关闭或发生变化。",
        ));
    }
    let (project_id, mut roots, bindings) = {
        let gui = state.gui.lock().expect("gui state lock");
        let session = gui
            .conversation_catalog
            .session(session_id)
            .ok_or_else(|| {
                SessionServiceError::new("conversation_session_not_found", "会话不存在。")
            })?;
        let mut bindings = Vec::new();
        for request in requests {
            let workspace = request["workspaceId"]
                .as_str()
                .and_then(|id| gui.conversation_catalog.workspace(id))
                .filter(|workspace| {
                    workspace.owner_session_id.is_none()
                        && request["rootPath"] == workspace.canonical_root
                })
                .ok_or_else(|| {
                    SessionServiceError::new(
                        "plan_workspace_request_changed",
                        "待加入目录已变化，请重新提交计划。",
                    )
                })?;
            bindings.push((
                WorkspaceBindingDisplayRecord {
                    workspace_id: workspace.workspace_id.clone(),
                    display_name: workspace.display_name.clone(),
                },
                workspace.canonical_root.clone(),
            ));
        }
        let roots = if let Some(project_id) = &session.project_id {
            let project = gui
                .conversation_catalog
                .project(project_id)
                .ok_or_else(|| {
                    SessionServiceError::new("conversation_project_not_found", "项目不存在。")
                })?;
            project
                .workspace_ids
                .iter()
                .map(|id| {
                    gui.conversation_catalog
                        .workspace(id)
                        .map(|workspace| workspace.canonical_root.clone())
                        .ok_or_else(|| {
                            SessionServiceError::new(
                                "conversation_workspace_not_found",
                                "工作区目录不存在。",
                            )
                        })
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        (session.project_id.clone(), roots, bindings)
    };
    if let Some(project_id) = project_id {
        for (_, root) in &bindings {
            if !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        let response = conversation_project_update(
            ReadyState(state.clone()),
            Path(project_id),
            Json(UpdateConversationProjectRequest {
                title: None,
                workspace_paths: Some(roots),
            }),
        )
        .await
        .0;
        if !response.ok {
            return Err(SessionServiceError::new(
                response
                    .error
                    .unwrap_or_else(|| "project_workspace_update_failed".into()),
                response.message.unwrap_or_default(),
            ));
        }
    } else {
        for (binding, _) in bindings {
            if projection["workspaceBindings"]
                .as_array()
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["workspaceId"] == binding.workspace_id)
                })
            {
                continue;
            }
            let reply = request_service(state.session_service.clone(), "submit", json!({"command":{
                "schemaVersion":"achbit.command.v3", "type":"session.directory-index.attach", "sessionId":session_id,
                "commandId":random_id("workspace-confirm")?, "workspaceBinding":binding,
            }})).await?;
            require_workspace_command(&reply)?;
        }
    }
    Ok(())
}

fn title_request_excerpt(text: &str, pasted_paths: &[PathBuf]) -> Result<String, String> {
    let mut excerpt: String = text.chars().take(8_000).collect();
    for path in pasted_paths {
        let remaining = 8_000usize.saturating_sub(excerpt.chars().count());
        if remaining <= 1 {
            break;
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .and_then(|file| file.take((remaining * 4) as u64).read_to_end(&mut bytes))
            .map_err(|error| format!("conversation_title_input_read_failed: {error}"))?;
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            // The bounded byte read can end between UTF-8 code points.
            Err(error) if error.error_len().is_none() => {
                std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("validated UTF-8 prefix")
            }
            Err(error) => return Err(format!("conversation_title_input_invalid: {error}")),
        };
        excerpt.push('\n');
        excerpt.extend(text.chars().take(remaining - 1));
    }
    if excerpt.trim().is_empty() {
        return Err("conversation_title_input_empty".into());
    }
    Ok(format!(
        "First user message (excerpt, at most 8,000 characters):\n{excerpt}"
    ))
}

/// Title generation is Host metadata work; it never joins or advances the Session loop.
async fn schedule_conversation_title(
    state: &AppState,
    session_id: &str,
    command_id: &str,
    text: &str,
    filesystem_references: &Value,
) -> Result<(), String> {
    if state
        .local_agent
        .journal
        .first_input_command_id(session_id)
        .map_err(|error| format!("{}: {}", error.code, error.message))?
        .as_deref()
        != Some(command_id)
    {
        return Ok(());
    }
    let recipe = state
        .local_agent
        .journal
        .agent_recipe(session_id)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    if !recipe.product_component_enabled("achbit.conversation-title", true) {
        return Ok(());
    }
    // Only the first accepted input needs the effective Session profile for its title.
    // Never reconstruct a conversation solely to discard the answer on a later send.
    let projection = request_service(
        state.session_service.clone(),
        "snapshot",
        json!({"sessionId":session_id}),
    )
    .await
    .map_err(|e| format!("{}: {}", e.code, e.message))?;
    let Some(profile_id) = projection["modelSettings"]["profileId"].as_str() else {
        return Ok(());
    };
    let mut gui = state.gui.lock().expect("gui state lock");
    if gui
        .conversation_catalog
        .session(session_id)
        .is_none_or(|session| session.title_source != Some(ConversationTitleSource::Initial))
        || gui.conversation_title_tasks.contains_key(session_id)
    {
        return Ok(());
    }
    // Only Host-owned pasted text is part of the submitted message. Other attachments
    // remain addresses, and are never silently opened by this auxiliary request.
    let pasted_paths = filesystem_references
        .as_array()
        .into_iter()
        .flatten()
        .filter(|reference| reference["source"] == "pastedText")
        .map(|reference| {
            let workspace = reference["workspaceId"]
                .as_str()
                .and_then(|id| gui.conversation_catalog.workspace(id))
                .filter(|workspace| workspace.owner_session_id.as_deref() == Some(session_id))
                .ok_or_else(|| "conversation_title_pasted_input_unavailable".to_string())?;
            Ok(PathBuf::from(&workspace.canonical_root).join("user-input.txt"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let text = if text.trim().is_empty() && pasted_paths.is_empty() {
        filesystem_references[0]["displayName"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    } else {
        text.to_string()
    };
    let mut profile = crate::resolve_llm_profile(&gui, Some(profile_id))?;
    let request_id = crate::new_runtime_ref("conversation-title")?;
    let state = state.clone();
    let session_id = session_id.to_string();
    let key = session_id.clone();
    let profile_id = profile_id.to_string();
    let task = tokio::spawn(async move {
        let result = async {
            let text =
                tokio::task::spawn_blocking(move || title_request_excerpt(&text, &pasted_paths))
                    .await
                    .map_err(|error| format!("conversation_title_input_failed: {error}"))??;
            crate::model_auth::authorize(&state, &mut profile)
                .await
                .map_err(|error| format!("provider_authentication_failed: {error}"))?;
            let mut usage = state
                .model_usage
                .begin(
                    &profile,
                    &json!({
                        "profileId": profile_id, "sessionId": session_id,
                        "requestId": request_id, "purpose": "conversationTitle",
                    }),
                )
                .map_err(|error| format!("usage_record_failed: {error}"))?;
            crate::llm_transport::generate_conversation_title(
                &state.local_agent.provider_transport.client,
                &profile,
                &session_id,
                &request_id,
                &text,
                &mut usage,
            )
            .await
            .map_err(|error| format!("{}: {}", error.code, error.safe_message()))
        }
        .await;
        let mut gui = state.gui.lock().expect("gui state lock");
        match result {
            Ok(title) => {
                let path = gui.paths.catalog_store_path.clone();
                if let Err(error) =
                    gui.conversation_catalog
                        .set_generated_title(&path, &session_id, title)
                {
                    eprintln!("[conversation-title] session={session_id} request={request_id} conversation_catalog_write_failed: {error}");
                }
            }
            Err(error) => {
                eprintln!("[conversation-title] session={session_id} request={request_id} {error}")
            }
        }
        gui.conversation_title_tasks.remove(&session_id);
    });
    gui.conversation_title_tasks.insert(key, task);
    Ok(())
}

pub(crate) async fn shutdown_conversation_titles(state: &AppState) {
    let tasks: Vec<_> = state
        .gui
        .lock()
        .expect("gui state lock")
        .conversation_title_tasks
        .drain()
        .map(|(_, task)| task)
        .collect();
    for task in &tasks {
        task.abort();
    }
    for task in tasks {
        let _ = task.await;
    }
}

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
async fn ensure_session_workdir(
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
                SessionServiceError::new("conversation_session_not_found", "对话不存在。")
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

fn prepare_session_workdir(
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
            "对话不存在。",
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
        display_name: "会话工作目录（Achbit 管理，跨轮保留）".into(),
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

pub(crate) async fn conversation_projection_get(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Json<ApiResponse> {
    let desktop = headers
        .get(axum::http::header::ACCEPT)
        .and_then(|h| h.to_str().ok())
        == Some("application/vnd.achbit.desktop-history.v1+json");
    match request_service(
        state.session_service,
        "snapshot",
        json!({ "sessionId": session_id, "desktopHistory": desktop }),
    )
    .await
    {
        Ok(mut value) => {
            let projection = if desktop && value["kind"] == "desktop.history.v1" {
                &mut value["projection"]
            } else {
                &mut value
            };
            match state
                .local_agent
                .journal
                .project_permissions(&session_id, projection)
            {
                Ok(()) => ApiResponse::ok(value),
                Err(error) => ApiResponse::error(error.code, error.message),
            }
        }
        Err(error) => session_service_error(error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadShellOutput {
    sequence: i64,
    run_id: String,
    call_id: String,
    record_id: String,
}

pub(crate) async fn conversation_shell_output_read(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(body): Json<ReadShellOutput>,
) -> Json<ApiResponse> {
    let reader = state.local_agent.journal.reader.clone();
    match tokio::task::spawn_blocking(move || {
        reader.shell_output(
            &session_id,
            body.sequence,
            &body.run_id,
            &body.call_id,
            &body.record_id,
        )
    })
    .await
    {
        Ok(Ok(output)) => ApiResponse::ok(output),
        Ok(Err(error)) => ApiResponse::error(error.code, error.message),
        Err(error) => ApiResponse::error("session_read_failed", error.to_string()),
    }
}

pub(crate) async fn conversation_context_composition_get(
    ReadyState(state): ReadyState,
    Path((session_id, provider_request_id)): Path<(String, String)>,
) -> Json<ApiResponse> {
    match request_service(
        state.session_service,
        "contextComposition",
        json!({ "sessionId": session_id, "providerRequestId": provider_request_id }),
    )
    .await
    {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => session_service_error(error),
    }
}

pub(crate) async fn request_service(
    service: SessionServiceProcess,
    operation: &'static str,
    data: Value,
) -> Result<Value, SessionServiceError> {
    tokio::task::spawn_blocking(move || service.request(operation, data))
        .await
        .map_err(|error| {
            SessionServiceError::new(
                "session_service_join_failed",
                format!("Session Service 请求任务结束异常：{error}"),
            )
        })?
}

pub(crate) fn session_service_error(error: SessionServiceError) -> Json<ApiResponse> {
    match error.details {
        Some(details) => ApiResponse::error_with_data(error.code, error.message, details),
        None => ApiResponse::error(error.code, error.message),
    }
}

fn persist_catalog_rows(
    gui: &mut crate::GuiState,
    workspaces: Vec<ConversationWorkspaceRecord>,
    project: Option<ConversationProjectRecord>,
    session: Option<ConversationSessionRecord>,
) -> Result<(), String> {
    gui.conversation_catalog
        .write_rows(&gui.paths.catalog_store_path, workspaces, project, session)
}

fn canonical_roots(paths: &[String]) -> Result<Vec<String>, String> {
    if paths.len() > 32 {
        return Err("一个项目或 Session 最多绑定 32 个工作目录。".to_string());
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

fn resolve_filesystem_references(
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
                        "同一目录不能在一条消息中重复附加。".to_string(),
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
                        "Host 未能登记目录引用。".to_string(),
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
                        format!("本地文件不可用：{error}"),
                    )
                })?;
                let metadata = source.metadata().map_err(|error| {
                    (
                        "conversation_filesystem_reference_invalid",
                        format!("读取本地文件元数据失败：{error}"),
                    )
                })?;
                if !metadata.is_file() {
                    return Err((
                        "conversation_filesystem_reference_invalid",
                        "文件引用必须指向普通文件。".to_string(),
                    ));
                }
                if metadata.len() > MAX_REFERENCE_FILE_BYTES {
                    return Err((
                        "conversation_filesystem_reference_too_large",
                        format!("单个文件引用不能超过 {} 字节。", MAX_REFERENCE_FILE_BYTES),
                    ));
                }
                total_file_bytes = total_file_bytes.checked_add(metadata.len()).ok_or((
                    "conversation_filesystem_reference_too_large",
                    "文件引用总大小溢出。".to_string(),
                ))?;
                if total_file_bytes > MAX_REFERENCE_TOTAL_BYTES {
                    return Err((
                        "conversation_filesystem_reference_too_large",
                        format!(
                            "单条消息的文件引用总计不能超过 {} 字节。",
                            MAX_REFERENCE_TOTAL_BYTES
                        ),
                    ));
                }
                let canonical_source = source.to_string_lossy().to_string();
                if !seen_sources.insert(format!("file\0{canonical_source}")) {
                    return Err((
                        "conversation_filesystem_reference_duplicate",
                        "同一文件不能在一条消息中重复附加。".to_string(),
                    ));
                }
                let file_name = source
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| !name.trim().is_empty())
                    .ok_or((
                        "conversation_filesystem_reference_invalid",
                        "文件名不是有效 UTF-8。".to_string(),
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
                    "文件引用缺少父目录。".to_string(),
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
                    "文件系统引用 kind 必须是 file 或 directory。".to_string(),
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

fn reference_storage_segment(value: &str) -> String {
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

fn prepare_roots(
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
                format!("工作区已不存在：{root}"),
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

fn binding_snapshot(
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

fn validate_message_filesystem_references(
    catalog: &ConversationCatalog,
    session_id: &str,
    command: &Value,
) -> Result<(), (&'static str, String)> {
    catalog
        .session(session_id)
        .ok_or(("conversation_session_not_found", "对话不存在。".to_string()))?;
    let Some(value) = command.get("filesystemReferences") else {
        return Ok(());
    };
    let references = value.as_array().ok_or((
        "conversation_filesystem_references_invalid",
        "filesystemReferences 必须是数组。".to_string(),
    ))?;
    if references.len() > MAX_MESSAGE_FILESYSTEM_REFERENCES {
        return Err((
            "conversation_filesystem_references_invalid",
            "单次消息最多附加八个文件系统引用。".to_string(),
        ));
    }
    let mut reference_ids = HashSet::new();
    let mut targets = HashSet::new();
    for reference in references {
        let object = reference.as_object().ok_or((
            "conversation_filesystem_reference_invalid",
            "文件系统引用必须是对象。".to_string(),
        ))?;
        let reference_id = reference
            .get("referenceId")
            .and_then(Value::as_str)
            .filter(|value| valid_id(value))
            .ok_or((
                "conversation_filesystem_reference_invalid",
                "文件系统引用缺少有效 referenceId。".to_string(),
            ))?;
        let workspace_id = reference
            .get("workspaceId")
            .and_then(Value::as_str)
            .filter(|value| valid_id(value))
            .ok_or((
                "conversation_filesystem_reference_invalid",
                "文件系统引用缺少有效 workspaceId。".to_string(),
            ))?;
        let logical_path = reference
            .get("logicalPath")
            .and_then(Value::as_str)
            .filter(|value| valid_reference_logical_path(value))
            .ok_or((
                "conversation_filesystem_reference_invalid",
                "文件系统引用缺少有效 logicalPath。".to_string(),
            ))?;
        let display_name = reference
            .get("displayName")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or((
                "conversation_filesystem_reference_invalid",
                "文件系统引用缺少 displayName。".to_string(),
            ))?;
        let kind = reference.get("kind").and_then(Value::as_str).ok_or((
            "conversation_filesystem_reference_invalid",
            "文件系统引用缺少 kind。".to_string(),
        ))?;
        let workspace = catalog.workspace(workspace_id).ok_or((
            "conversation_filesystem_reference_not_found",
            "文件系统引用不在 Host workspace catalog 中。".to_string(),
        ))?;
        if !reference_ids.insert(reference_id)
            || !targets.insert(format!("{workspace_id}\0{logical_path}"))
        {
            return Err((
                "conversation_filesystem_reference_mismatch",
                "文件系统引用与 Host workspace catalog 不一致或重复。".to_string(),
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
                        "目录引用与 Host 登记事实不一致。".to_string(),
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
                        "文件引用缺少 mediaType。".to_string(),
                    ))?;
                let byte_length = reference.get("byteLength").and_then(Value::as_u64).ok_or((
                    "conversation_filesystem_reference_invalid",
                    "文件引用缺少 byteLength。".to_string(),
                ))?;
                let metadata = target.metadata().map_err(|error| {
                    (
                        "conversation_filesystem_reference_unavailable",
                        format!("读取文件引用元数据失败：{error}"),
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
                        "文件引用与 Host 登记对象不一致。".to_string(),
                    ));
                }
            }
            _ => {
                return Err((
                    "conversation_filesystem_reference_kind_invalid",
                    "文件系统引用 kind 必须是 file 或 directory。".to_string(),
                ))
            }
        }
    }
    Ok(())
}

fn valid_reference_logical_path(value: &str) -> bool {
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
            format!("Host workspace 根不可用：{error}"),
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
            format!("Host 文件系统引用不可用：{error}"),
        )
    })?;
    if !canonical.starts_with(&canonical_root) {
        return Err((
            "conversation_filesystem_reference_escape",
            "文件系统引用逃逸 Host workspace 根。".to_string(),
        ));
    }
    Ok(canonical)
}

fn command_file_input_media_types(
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
            .ok_or("活动运行缺少 runId。")?;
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

fn validate_required_filesystem_plugins(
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
                "PDF 文件引用需要一个声明 application/pdf 激活类型的可用插件。".to_string(),
            ));
        }
        if let Some(uri) = required_uri {
            if !selected_uris.contains(uri.as_str()) {
                return Err((
                    "plugin_selection_required",
                    format!("文件类型 {media_type} 需要显式选择插件 {uri}。"),
                ));
            }
        }
    }
    Ok(())
}

fn validate_directory_index_attach_command(
    catalog: &ConversationCatalog,
    session_id: &str,
    command: &Value,
) -> Result<(), (&'static str, String)> {
    catalog
        .session(session_id)
        .ok_or(("conversation_session_not_found", "对话不存在。".to_string()))?;
    let binding = command
        .get("workspaceBinding")
        .and_then(Value::as_object)
        .ok_or((
            "conversation_directory_index_binding_invalid",
            "目录索引命令缺少 Host 登记的 workspaceBinding。".to_string(),
        ))?;
    let workspace_id = binding
        .get("workspaceId")
        .and_then(Value::as_str)
        .filter(|value| valid_id(value))
        .ok_or((
            "conversation_directory_index_binding_invalid",
            "目录索引命令 workspaceId 无效。".to_string(),
        ))?;
    let display_name = binding
        .get("displayName")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or((
            "conversation_directory_index_binding_invalid",
            "目录索引命令 displayName 无效。".to_string(),
        ))?;
    let workspace = catalog.workspace(workspace_id).ok_or((
        "conversation_workspace_not_found",
        "目录索引尚未由 Host 登记。".to_string(),
    ))?;
    if workspace.display_name != display_name {
        return Err((
            "conversation_directory_index_binding_mismatch",
            "目录索引显示身份与 Host Catalog 不一致。".to_string(),
        ));
    }
    Ok(())
}

fn selected_profile_id(
    gui: &crate::GuiState,
    requested: Option<&str>,
) -> Result<String, (&'static str, String)> {
    let configured_profiles = gui
        .llm_profiles
        .usable()
        .map_err(|error| ("llm_profile_store_invalid", error))?;
    let profiles = configured_profiles
        .get("profiles")
        .and_then(Value::as_array)
        .expect("validated LLM profile store");
    let selected = requested
        .or_else(|| {
            configured_profiles
                .get("defaultProfileId")
                .and_then(Value::as_str)
        })
        .or_else(|| {
            profiles
                .iter()
                .find(|profile| crate::llm_profile_value_is_enabled(profile))
                .and_then(|profile| profile.get("id"))
                .and_then(Value::as_str)
        })
        .ok_or((
            "llm_profile_unavailable",
            "没有可用于新对话的模型 Profile。".to_string(),
        ))?;
    let enabled = profiles.iter().any(|profile| {
        profile.get("id").and_then(Value::as_str) == Some(selected)
            && crate::llm_profile_value_is_enabled(profile)
    });
    if !enabled {
        return Err((
            "llm_profile_unavailable",
            format!("模型 Profile 不存在或未启用：{selected}"),
        ));
    }
    Ok(selected.to_string())
}

pub(crate) use achbit_kernel_abi::valid_session_identity as valid_id;

fn random_id(prefix: &str) -> Result<String, SessionServiceError> {
    let mut entropy = [0_u8; 16];
    getrandom::fill(&mut entropy).map_err(|error| {
        SessionServiceError::new(
            "local_agent_entropy_failed",
            format!("生成本地标识失败：{error}"),
        )
    })?;
    let mut value = format!("{prefix}:");
    for byte in entropy {
        use std::fmt::Write as _;
        write!(&mut value, "{byte:02x}").expect("writing to String cannot fail");
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn catalog_waiting_on_sqlite_leaves_the_gui_and_async_worker_available() {
        let tree = TemporaryTree::new("catalog-contention");
        let gui = Mutex::new(crate::GuiState::open_at(&tree.0).unwrap());
        let path = tree.0.join("catalog-reader.sqlite");
        let reader = crate::local_agent_store::SessionCatalogReader::open(&path).unwrap();
        let lock = rusqlite::Connection::open(&path).unwrap();
        lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let response = visible_catalog_response(&gui, &reader, false);
        tokio::pin!(response);
        tokio::select! {
            biased;
            _ = &mut response => panic!("catalog returned while the database was locked"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
        }
        assert!(gui.try_lock().is_ok());
        lock.execute_batch("COMMIT").unwrap();
        assert!(response.await.0.ok);
    }

    #[tokio::test]
    async fn sidebar_catalog_hides_provisioned_workers_and_reviewers_before_bind() {
        let tree = TemporaryTree::new("sidebar-owned-members");
        let mut gui = crate::GuiState::open_at(&tree.0).unwrap();
        let path = gui.paths.catalog_store_path.clone();
        assert!(sidebar_member_sessions(&path).unwrap().is_empty());
        let db = crate::conversation_catalog::catalog_connection(&path).unwrap();
        db.execute_batch(include_str!(
            "../../../contracts/agent-runtime/collaboration.sql"
        ))
        .unwrap();
        db.execute(
            "INSERT INTO projects VALUES ('p','Project','now','now')",
            [],
        )
        .unwrap();
        let journal_path = tree.0.join("journal.sqlite3");
        let journal = crate::local_agent_store::LocalAgentJournal::open(&journal_path).unwrap();
        for id in ["center", "worker", "reviewer", "manual", "ordinary"] {
            journal
                .create_session(id, "New chat", &json!([]), None, None)
                .unwrap();
            db.execute(
                "INSERT INTO session_catalog VALUES (?1,'New chat','p','[]',NULL,'now','now')",
                [id],
            )
            .unwrap();
        }
        for (task, session, owner, provisioned) in [
            ("work", "worker", Some("center"), Some("worker")),
            ("review", "reviewer", Some("center"), Some("reviewer")),
            ("reuse", "manual", Some("center"), None),
            ("legacy", "ordinary", None, Some("ordinary")),
        ] {
            db.execute("INSERT INTO collab_tasks VALUES ('p',?1,'member','running',json_object('ownerSessionId',?2))",rusqlite::params![task,owner]).unwrap();
            // The worker has a lease but has not yet bound its run. The reviewer has a recorded Session.
            db.execute("INSERT INTO collab_attempts VALUES ('p',?1,?1,?2,NULL,'running',json_object('provisionedSessionId',?3))",
                rusqlite::params![task,(task != "work").then_some(session),provisioned]).unwrap();
        }
        gui.conversation_catalog = ConversationCatalog::load(&path).unwrap();
        assert!(gui.conversation_catalog.session("worker").is_some());
        let gui = Mutex::new(gui);
        let reader = crate::local_agent_store::SessionCatalogReader::open(&journal_path).unwrap();
        for management in [false, true] {
            let value = visible_catalog_response(&gui, &reader, management)
                .await
                .0
                .data
                .unwrap();
            let ids: HashSet<_> = value["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, HashSet::from(["center", "manual", "ordinary"]));
        }
        // The member plan/approval readers still subscribe to the real source Session by ID.
        assert_eq!(
            visible_session_ids(reader, vec!["worker".into()])
                .await
                .unwrap(),
            vec!["worker"]
        );
    }

    #[test]
    fn partial_deletion_cleans_only_confirmed_sessions_and_keeps_failure() {
        let details =
            json!({"deletedSessionIds":["session:child"],"remainingSessionIds":["session:owner"]});
        let ids = deletion_cleanup_ids(&details, "session:owner", true).unwrap();
        assert_eq!(ids, vec!["session:child"]);
        let success = json!({"deleted":true,"deletedSessionIds":["session:child","session:owner"]});
        assert_eq!(
            deletion_cleanup_ids(&success, "session:owner", false)
                .unwrap()
                .len(),
            2
        );
        assert!(deletion_cleanup_ids(&details, "session:owner", false).is_err());
        for malformed in [
            json!({"deletedSessionIds":["session:child","session:child"],"remainingSessionIds":["session:owner"]}),
            json!({"deletedSessionIds":["session:child"],"remainingSessionIds":["session:child","session:owner"]}),
            json!({"deletedSessionIds":[""],"remainingSessionIds":["session:owner"]}),
        ] {
            assert!(deletion_cleanup_ids(&malformed, "session:owner", true).is_err());
        }
        let mut error =
            SessionServiceError::new("session_delete_partial", "original journal failure");
        error.details = Some(details.clone());
        let Json(cleaned) = partial_deletion_response(error.clone(), &ids, &[]);
        assert!(!cleaned.ok);
        assert_eq!(cleaned.error.as_deref(), Some("session_delete_partial"));
        assert_eq!(cleaned.message.as_deref(), Some("original journal failure"));
        let data = cleaned.data.unwrap();
        assert_eq!(data["deletedSessionIds"], details["deletedSessionIds"]);
        assert_eq!(data["remainingSessionIds"], details["remainingSessionIds"]);
        assert_eq!(data["hostCleanedSessionIds"], json!(["session:child"]));
        let Json(failed_cleanup) =
            partial_deletion_response(error, &[], &["original directory failure".into()]);
        assert!(!failed_cleanup.ok);
        assert_eq!(
            failed_cleanup.error.as_deref(),
            Some("session_delete_partial")
        );
        let message = failed_cleanup.message.unwrap();
        assert!(message.starts_with("original journal failure"));
        assert!(message.contains("original directory failure"));
        assert_eq!(
            failed_cleanup.data.unwrap()["hostCleanupErrors"],
            json!(["original directory failure"])
        );
    }

    #[test]
    fn session_creation_failure_keeps_primary_and_failed_rollback_causes() {
        let code = "conversation_catalog_write_failed";
        let original = "original catalog write failure";
        let Json(rolled_back) = session_creation_failure(code, original.into(), Ok(json!({})));
        assert!(!rolled_back.ok);
        assert!(rolled_back.data.is_none());
        assert_eq!(rolled_back.error.as_deref(), Some(code));
        assert_eq!(rolled_back.message.as_deref(), Some(original));

        let Json(failed_rollback) = session_creation_failure(
            code,
            original.into(),
            Err(SessionServiceError::new(
                "session_service_response_timeout",
                "original delete failure",
            )),
        );
        assert!(!failed_rollback.ok);
        assert!(failed_rollback.data.is_none());
        assert_eq!(failed_rollback.error.as_deref(), Some(code));
        let message = failed_rollback.message.unwrap();
        assert!(message.starts_with(original));
        assert!(message.contains("session_service_response_timeout: original delete failure"));
    }

    #[test]
    fn session_project_update_distinguishes_omitted_null_and_project_id() {
        let rename: UpdateConversationSessionRequest =
            serde_json::from_value(json!({"title": "Renamed"})).unwrap();
        assert_eq!(rename.title.as_deref(), Some("Renamed"));
        assert_eq!(rename.project_id, None);

        let independent: UpdateConversationSessionRequest =
            serde_json::from_value(json!({"projectId": null})).unwrap();
        assert_eq!(independent.project_id, Some(None));

        let moved: UpdateConversationSessionRequest =
            serde_json::from_value(json!({"projectId": "project:destination"})).unwrap();
        assert_eq!(moved.project_id, Some(Some("project:destination".into())));
        assert!(serde_json::from_value::<UpdateConversationSessionRequest>(
            json!({"projectId": 42})
        )
        .is_err());
    }

    #[test]
    fn document_resource_preserves_full_text_and_rejects_invalid_pdf_bytes() {
        let tree = TemporaryTree::new("document-read");
        for (name, media, content) in [
            (
                "报告.html",
                "text/html; charset=utf-8",
                "<!doctype html><h1>报告</h1>",
            ),
            (
                "report.md",
                "text/markdown; charset=utf-8",
                "# Report\n\n中文内容",
            ),
        ] {
            let path = tree.0.join(name);
            std::fs::write(&path, content).unwrap();
            let (actual_media, bytes) = read_document_resource(&path).unwrap();
            assert_eq!(actual_media, media);
            assert_eq!(bytes, content.as_bytes());
        }
        let pdf = tree.0.join("invalid.pdf");
        std::fs::write(&pdf, b"not a PDF").unwrap();
        assert!(read_document_resource(&pdf).is_err());
        assert!(read_document_resource(&tree.0.join("missing.html")).is_err());
        let text = tree.0.join("invalid.md");
        std::fs::write(&text, [0xff, 0xfe]).unwrap();
        assert!(read_document_resource(&text).is_err());
    }

    struct TemporaryTree(PathBuf);

    impl TemporaryTree {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(
                random_id(label)
                    .expect("temporary tree identity")
                    .replace(':', "-"),
            );
            std::fs::create_dir_all(&path).expect("create temporary tree");
            Self(path)
        }
    }

    impl Drop for TemporaryTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn reader_serves_display_images_without_changing_provider_formats() {
        let dir = tempfile::tempdir().unwrap();
        let svg = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
        let mut bmp = vec![0; 58]; // One padded 24-bit pixel.
        bmp[..2].copy_from_slice(b"BM");
        bmp[2] = 58;
        bmp[10] = 54;
        bmp[14] = 40;
        bmp[18] = 1;
        bmp[22] = 1;
        bmp[26] = 1;
        bmp[28] = 24;
        for (name, bytes, media) in [
            ("图像.SVG", svg.as_slice(), "image/svg+xml"),
            ("图像.bmp", bmp.as_slice(), "image/bmp"),
        ] {
            let path = dir.path().join(name);
            fs::write(&path, bytes).unwrap();
            assert_eq!(
                read_reader_image(&path).await.unwrap(),
                (media, bytes::Bytes::copy_from_slice(bytes))
            );
            assert!(read_image_resource(&path).is_err());
        }
    }

    #[test]
    fn conversation_title_reads_bounded_pasted_text_and_keeps_input_errors() {
        let tree = TemporaryTree::new("title-input");
        let path = tree.0.join("user-input.txt");
        fs::write(
            &path,
            format!("数据库检索与分析方案：{}", "中文响应耗时".repeat(4_000)),
        )
        .unwrap();
        let request =
            title_request_excerpt("请分析下面的产品需求", std::slice::from_ref(&path)).unwrap();
        let excerpt = request.split_once('\n').unwrap().1;
        assert!(excerpt.starts_with("请分析下面的产品需求\n数据库检索与分析方案："));
        assert_eq!(excerpt.chars().count(), 8_000);
        fs::remove_file(&path).unwrap();
        assert!(title_request_excerpt("请分析", &[path])
            .unwrap_err()
            .starts_with("conversation_title_input_read_failed:"));
    }

    #[test]
    fn session_workdir_is_separate_stable_and_retains_contents_after_catalog_reopen() {
        let tree = TemporaryTree::new("session-workdir");
        let store = tree.0.join("catalog.sqlite3");
        let root = tree.0.join("working");
        let mut catalog = ConversationCatalog::load(&store).unwrap();
        catalog
            .write_rows(
                &store,
                vec![],
                None,
                Some(ConversationSessionRecord {
                    id: "session:working".into(),
                    title: "Preview".into(),
                    title_source: Some(
                        crate::conversation_catalog::ConversationTitleSource::Initial,
                    ),
                    workspace_bindings: vec![],
                    project_id: None,
                    profile_id: None,
                    created_at: "now".into(),
                    updated_at: "now".into(),
                }),
            )
            .unwrap();
        let (first, workspace) =
            prepare_session_workdir(&catalog, &root, "session:working", &store).unwrap();
        let workspace = workspace.unwrap();
        let directory = registered_workdir_root(&root, &workspace).unwrap();
        assert!(!directory
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(':'));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&directory).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        let draft = directory.join("preview.html");
        fs::write(&draft, "<h1>Edited draft</h1>").unwrap();
        catalog
            .write_rows(&store, vec![workspace], None, None)
            .unwrap();
        let mut reopened = ConversationCatalog::load(&store).unwrap();
        let (second, added) =
            prepare_session_workdir(&reopened, &root, "session:working", &store).unwrap();
        assert_eq!(first, second);
        assert!(added.is_none());
        assert_eq!(fs::read_to_string(&draft).unwrap(), "<h1>Edited draft</h1>");
        assert!(
            reopened
                .workspace(&first.workspace_id)
                .unwrap()
                .session_workdir
        );
        assert_eq!(reopened.management_value()["workspaces"], json!([]));
        reopened.remove_session(&store, "session:working").unwrap();
        assert!(ConversationCatalog::load(&store)
            .unwrap()
            .workspace(&first.workspace_id)
            .is_none());
    }

    #[test]
    fn registered_workdir_keeps_its_original_path_and_cleanup_stays_in_the_private_store() {
        let tree = TemporaryTree::new("existing-workdir");
        let root = tree.0.join("working");
        let session = "session:existing";
        let legacy = root.join(if cfg!(windows) {
            "sha256-legacy"
        } else {
            "sha256:legacy"
        });
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("notes.txt"), "retained").unwrap();
        let store = tree.0.join("catalog.sqlite3");
        let mut catalog = ConversationCatalog::load(&store).unwrap();
        let workspace = ConversationWorkspaceRecord {
            workspace_id: "workspace:existing".into(),
            display_name: "Existing working directory".into(),
            canonical_root: fs::canonicalize(&legacy)
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            owner_session_id: Some(session.into()),
            session_workdir: true,
            created_at: "now".into(),
        };
        catalog
            .write_rows(
                &store,
                vec![workspace.clone()],
                None,
                Some(ConversationSessionRecord {
                    id: session.into(),
                    title: "Existing".into(),
                    title_source: None,
                    workspace_bindings: vec![],
                    project_id: None,
                    profile_id: None,
                    created_at: "now".into(),
                    updated_at: "now".into(),
                }),
            )
            .unwrap();
        let reopened = ConversationCatalog::load(&store).unwrap();
        let (binding, created) =
            prepare_session_workdir(&reopened, &root, session, &store).unwrap();
        assert_eq!(binding.workspace_id, workspace.workspace_id);
        assert!(created.is_none());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let recorded = reopened.session_workdir(session).unwrap();
        let cleanup = registered_workdir_root(&root, recorded).unwrap();
        assert_eq!(
            fs::read_to_string(cleanup.join("notes.txt")).unwrap(),
            "retained"
        );
        assert!(registered_workdir_root(&tree.0, recorded).is_err());
    }

    #[test]
    fn change_read_distinguishes_binary_deletions_text_and_missing_snapshots() {
        let tree = TemporaryTree::new("change-read");
        let binary = tree.0.join("binary-before");
        let text = tree.0.join("text-before");
        std::fs::write(&binary, b"\x7fELF\x00\x01").unwrap();
        std::fs::write(&text, "first\nsecond\n").unwrap();
        let mut change = json!({"workspaceId":"workspace:test", "path":"bin/demo", "before":{"exists":true,"contentRef":binary}, "after":{"exists":false}});
        let response = read_file_change_response(&change).0;
        assert_eq!(
            response.error.as_deref(),
            Some("file_change_binary_content")
        );
        assert!(response.message.unwrap().contains("bin/demo"));
        assert!(
            response.data.is_none(),
            "binary content is not an empty text diff"
        );
        change["before"]["contentRef"] = json!(text);
        let response = read_file_change_response(&change).0;
        assert!(response.ok);
        assert_eq!(response.data.unwrap()["before"], "first\nsecond\n");
        change["before"]["contentRef"] = json!(tree.0.join("missing"));
        assert_eq!(
            read_file_change_response(&change).0.error.as_deref(),
            Some("file_change_content_unavailable")
        );
    }

    fn catalog_fixture() -> ConversationCatalog {
        ConversationCatalog {
            workspaces: vec![ConversationWorkspaceRecord {
                workspace_id: "workspace:test".to_string(),
                display_name: "Test".to_string(),
                canonical_root: "/private/host/Test".to_string(),
                owner_session_id: None,
                session_workdir: false,
                created_at: "1".to_string(),
            }],
            changes: tokio::sync::watch::channel(()).0,
            projects: Vec::new(),
            sessions: vec![ConversationSessionRecord {
                id: "session:test".to_string(),
                title: "Test".to_string(),
                title_source: Some(crate::conversation_catalog::ConversationTitleSource::Initial),
                workspace_bindings: Vec::new(),
                project_id: None,
                profile_id: Some("profile:test".to_string()),
                created_at: "1".to_string(),
                updated_at: "1".to_string(),
            }],
        }
    }

    #[test]
    fn generic_attach_command_must_match_host_catalog_binding() {
        let catalog = catalog_fixture();
        let valid = json!({
            "workspaceBinding": {
                "workspaceId": "workspace:test",
                "displayName": "Test",
            }
        });
        assert!(validate_directory_index_attach_command(&catalog, "session:test", &valid,).is_ok());

        let forged_name = json!({
            "workspaceBinding": {
                "workspaceId": "workspace:test",
                "displayName": "Forged",
            }
        });
        assert_eq!(
            validate_directory_index_attach_command(&catalog, "session:test", &forged_name,)
                .expect_err("forged display rejected")
                .0,
            "conversation_directory_index_binding_mismatch"
        );

        let unknown = json!({
            "workspaceBinding": {
                "workspaceId": "workspace:unknown",
                "displayName": "Unknown",
            }
        });
        assert_eq!(
            validate_directory_index_attach_command(&catalog, "session:test", &unknown)
                .expect_err("unknown workspace rejected")
                .0,
            "conversation_workspace_not_found"
        );
    }

    #[test]
    fn message_filesystem_references_must_match_host_catalog() {
        let root = std::env::temp_dir().join(
            random_id("achbit-filesystem-reference-test")
                .expect("temporary reference identity")
                .replace(':', "-"),
        );
        std::fs::create_dir_all(&root).expect("create temporary reference directory");
        let mut catalog = catalog_fixture();
        catalog.workspaces[0].canonical_root = root.to_string_lossy().to_string();
        let command = json!({
            "filesystemReferences": [{
                "referenceId": "reference:test",
                "workspaceId": "workspace:test",
                "logicalPath": ".",
                "displayName": "Test",
                "kind": "directory",
            }]
        });
        assert!(validate_message_filesystem_references(&catalog, "session:test", &command).is_ok());

        let forged = json!({
            "filesystemReferences": [{
                "referenceId": "reference:test",
                "workspaceId": "workspace:test",
                "logicalPath": ".",
                "displayName": "Forged",
                "kind": "directory",
            }]
        });
        assert_eq!(
            validate_message_filesystem_references(&catalog, "session:test", &forged)
                .expect_err("forged reference rejected")
                .0,
            "conversation_filesystem_reference_mismatch"
        );

        let projection = json!({
            "workspaceBindings": [],
            "messages": [{
                "filesystemReferences": [{
                    "referenceId": "reference:test",
                    "workspaceId": "workspace:test",
                    "logicalPath": ".",
                    "displayName": "Test",
                    "kind": "directory",
                }]
            }]
        });
        assert!(projection_binds_directory(&projection, "workspace:test"));
        assert!(!projection_binds_directory(&projection, "workspace:other"));
        std::fs::remove_dir_all(root).expect("remove temporary reference directory");
    }

    #[test]
    fn file_reference_retains_original_target_and_catalog_identity() {
        let source_tree = TemporaryTree::new("achbit-reference-source");
        let source = source_tree.0.join("fixture.pdf");
        std::fs::write(&source, b"%PDF fixture bytes").expect("write source fixture");
        let mut catalog = catalog_fixture();
        let inputs = vec![FilesystemReferencePathInput {
            path: source.to_string_lossy().to_string(),
            kind: "file".to_string(),
        }];
        let mut workspaces = Vec::new();
        let references = resolve_filesystem_references(&catalog, &mut workspaces, &inputs, "now")
            .expect("resolve original file reference");
        assert_eq!(references.len(), 1);
        let reference = &references[0];
        assert_eq!(reference["kind"], "file");
        assert_eq!(reference["logicalPath"], "fixture.pdf");
        assert_eq!(reference["mediaType"], "application/pdf");
        assert_eq!(reference["byteLength"], 18);
        let workspace_id = reference["workspaceId"]
            .as_str()
            .expect("workspace identity");
        let workspace = workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
            .expect("resource address root");
        assert_eq!(workspace.owner_session_id, None);
        let referenced = PathBuf::from(&workspace.canonical_root).join("fixture.pdf");
        assert_eq!(referenced, source.canonicalize().unwrap());
        assert_eq!(
            std::fs::read(&referenced).expect("read original target"),
            b"%PDF fixture bytes"
        );

        std::fs::write(&source, b"changed source").expect("mutate source fixture");
        assert_eq!(
            std::fs::read(&referenced).expect("read changed original"),
            b"changed source"
        );
        catalog.workspaces.extend(workspaces);
        assert!(validate_message_filesystem_references(
            &catalog,
            "session:test",
            &json!({ "filesystemReferences": references.clone() }),
        )
        .is_ok());
        let mut additions = Vec::new();
        let again =
            resolve_filesystem_references(&catalog, &mut additions, &inputs, "later").unwrap();
        assert!(additions.is_empty());
        assert_eq!(again[0]["workspaceId"], references[0]["workspaceId"]);
        assert_ne!(again[0]["referenceId"], references[0]["referenceId"]);
    }

    #[test]
    fn pdf_reference_requires_the_declared_media_type_plugin_selection() {
        let settings = json!({});
        let required_uri = crate::local_agent_plugins::plugin_uri_for_activation_media_type(
            &settings,
            "application/pdf",
        )
        .expect("resolve activation owner")
        .expect("PDF activation owner");
        assert_eq!(required_uri, "plugin://pdf@first-party");
        let mut command = json!({
            "filesystemReferences": [{
                "referenceId": "reference:pdf",
                "workspaceId": "workspace:pdf",
                "logicalPath": "fixture.pdf",
                "displayName": "fixture.pdf",
                "kind": "file",
                "mediaType": "application/pdf",
                "byteLength": 18,
            }],
        });

        assert_eq!(
            validate_required_filesystem_plugins(&settings, &command, &[])
                .expect_err("missing PDF plugin selection")
                .0,
            "plugin_selection_required"
        );
        command["pluginSelections"] = json!([{
            "selectionId": "selection:pdf",
            "uri": required_uri,
            "label": "PDF reader",
        }]);
        assert!(validate_required_filesystem_plugins(&settings, &command, &[]).is_ok());
    }

    #[test]
    fn native_pdf_reads_original_bytes_and_keeps_workspace_authority() {
        use base64::Engine;
        let tree = TemporaryTree::new("native-pdf");
        let bytes = b"%PDF-1.7\n\0\xffbinary";
        fs::write(tree.0.join("source.pdf"), bytes).unwrap();
        let mut workspace = catalog_fixture().workspaces.remove(0);
        workspace.canonical_root = tree.0.to_string_lossy().to_string();
        workspace.owner_session_id = Some("session:pdf".into());
        let mut reference = crate::local_agent_api::LocalProviderFileReference {
            workspace_id: workspace.workspace_id.clone(),
            logical_path: "source.pdf".into(),
            media_type: "application/pdf".into(),
            display_name: "source.pdf".into(),
        };
        let file = read_provider_file(&workspace, "session:pdf", &reference).unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&file.base64)
                .unwrap(),
            bytes
        );
        assert_eq!(file.filename, "source.pdf");
        assert!(read_provider_file(&workspace, "session:other", &reference).is_err());
        reference.logical_path = "../outside.pdf".into();
        assert!(read_provider_file(&workspace, "session:pdf", &reference).is_err());
        reference.logical_path = "source.pdf".into();
        fs::write(tree.0.join("source.pdf"), b"not a PDF").unwrap();
        assert!(read_provider_file(&workspace, "session:pdf", &reference).is_err());
    }

    #[test]
    fn native_pdf_declaration_removes_only_the_redundant_reader_plugin_gate() {
        let command =
            json!({"filesystemReferences":[{"kind":"file", "mediaType":"application/pdf"}]});
        assert!(validate_required_filesystem_plugins(&json!({}), &command, &[]).is_err());
        assert!(validate_required_filesystem_plugins(
            &json!({}),
            &command,
            &["application/pdf".into()]
        )
        .is_ok());
    }
}
