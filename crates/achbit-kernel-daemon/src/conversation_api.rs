use self::attachments::{
    command_file_input_media_types, resolve_filesystem_references, save_input_resource,
    validate_message_filesystem_references, validate_required_filesystem_plugins,
};
pub(crate) use self::attachments::{
    conversation_input_upload, registered_workdir_root, session_attachment_root,
};
pub(crate) use self::catalog::{
    conversation_catalog_events, conversation_catalog_get, conversation_catalog_management_get,
    conversation_project_create, conversation_project_delete, conversation_project_update,
    conversation_statuses_get, sidebar_member_sessions,
};
use self::catalog::{require_workspace_command, sync_project_workspaces, visible_catalog_response};
pub(crate) use self::commands::conversation_command_submit;
use self::deletion::delete_conversation_session;
pub(crate) use self::deletion::{
    conversation_inactive_delete, conversation_session_delete, recover_session_deletions,
};
use self::directory_index::validate_directory_index_attach_command;
pub(crate) use self::directory_index::{
    conversation_directory_index_attach, conversation_directory_index_detach,
    conversation_filesystem_references_resolve,
};
pub(crate) use self::resources::{
    conversation_artifact_read, conversation_change_read, conversation_resource_read,
    image_media_type, read_image_resource, resolve_provider_files, resolve_provider_images,
};

pub(crate) use self::sessions::{
    conversation_session_create, conversation_session_update, create_agent_session,
};
use self::titles::schedule_conversation_title;
pub(crate) use self::titles::shutdown_conversation_titles;
use self::workspaces::{
    binding_snapshot, canonical_roots, ensure_session_workdir, persist_catalog_rows, prepare_roots,
};
pub(crate) use self::workspaces::{
    prepare_dispatch_default, projection_binds_directory, workspace_references,
};
mod attachments;
pub(crate) mod branch;
mod catalog;
mod commands;
mod deletion;
mod directory_index;
mod resources;
mod sessions;
mod titles;
mod workspaces;
use crate::conversation_catalog::{
    automatic_conversation_title, canonical_folder_path, clean_title, workspace_display_name,
    ConversationCatalog, ConversationProjectRecord, ConversationSessionRecord,
    ConversationTitleSource, ConversationWorkspaceRecord, WorkspaceBindingDisplayRecord,
};
use crate::prelude::*;
use crate::HostState;
use crate::ReadyState;
use crate::{ApiResponse, AppState, SessionServiceError, SessionServiceProcess};
use achbit_kernel_abi::{valid_logical_path, MAX_MESSAGE_FILESYSTEM_REFERENCES};
use axum::response::{sse::Event, IntoResponse, Response, Sse};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::convert::Infallible;
use std::io::Read;
use std::path::Path as StdPath;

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
    if let Err(error) = check_session_write(&host.gui.lock().expect("gui state lock"), &session_id)
    {
        return session_service_error(error).into_response();
    }
    let Some(query) = body.as_object_mut() else {
        return ApiResponse::error(
            "conversation_read_invalid",
            "Read options must be an object.",
        )
        .into_response();
    };
    if query.contains_key("sessionId") {
        return ApiResponse::error(
            "conversation_read_invalid",
            "Use the request path for sessionId.",
        )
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
    axum::extract::Query(options): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<ApiResponse> {
    let settings = state
        .gui
        .lock()
        .expect("gui state lock")
        .user_settings
        .clone();
    match crate::local_agent_plugins::plugin_catalog_projection(&settings) {
        Ok(mut catalog) => {
            if options.get("setupHints").map(String::as_str) == Some("1") {
                catalog["setupMediaTypes"] =
                    json!(crate::local_agent_plugins::setup_media_types(&catalog));
            }
            if options.get("mediaChoices").map(String::as_str) != Some("1") {
                crate::local_agent_plugins::project_legacy_media_types(&mut catalog);
            }
            ApiResponse::ok(catalog)
        }
        Err(error) => ApiResponse::error("plugin_catalog_unavailable", error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadFileChangeRequest {
    record_id: String,
    index: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RemoveProjectOptions {
    #[serde(default)]
    allow_history_sharing: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DeleteConversationOptions {
    inactive_preview: Option<String>,
    #[serde(default)]
    background: bool,
    #[serde(default)]
    retry_cleanup: bool,
}

fn check_session_write(gui: &crate::GuiState, session_id: &str) -> Result<(), SessionServiceError> {
    let pending = crate::session_deletion::pending_root(&gui.paths.catalog_store_path, session_id)
        .map_err(|error| SessionServiceError::new("conversation_catalog_unavailable", error))?;
    if let Some(root) = pending {
        return Err(SessionServiceError::new(
            "session_delete_in_progress",
            format!(
                "Session cleanup in progress. Retry deletion from the original session {root}."
            ),
        ));
    }
    Ok(())
}

pub(crate) async fn conversation_projection_get(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Json<ApiResponse> {
    if let Err(error) = check_session_write(&state.gui.lock().expect("gui state lock"), &session_id)
    {
        return session_service_error(error);
    }
    let desktop = headers
        .get(axum::http::header::ACCEPT)
        .and_then(|h| h.to_str().ok())
        == Some("application/vnd.achbit.desktop-history.v1+json");
    match request_service(
        state.session_service,
        "snapshot",
        json!({ "sessionId": session_id, "desktopHistory": desktop, "waitForChildStart": true }),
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
    // External readers of a reserved child can wait for its first run. Leave
    // blocking workers available for the Host operations that create that run.
    static PROJECTION_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(64);
    let slot = if operation == "snapshot" && data["waitForChildStart"] == true {
        Some(PROJECTION_SLOTS.acquire().await.expect("static semaphore"))
    } else {
        None
    };
    tokio::task::spawn_blocking(move || {
        // Dropping the HTTP handler does not cancel an active blocking call.
        let _slot = slot;
        service.request(operation, data)
    })
    .await
    .map_err(|error| {
        SessionServiceError::new(
            "session_service_join_failed",
            format!("Session service request task failed: {error}"),
        )
    })?
}

pub(crate) fn session_service_error(error: SessionServiceError) -> Json<ApiResponse> {
    match error.details {
        Some(details) => ApiResponse::error_with_data(error.code, error.message, details),
        None => ApiResponse::error(error.code, error.message),
    }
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
            "No model profile available for new chats.".to_string(),
        ))?;
    let enabled = profiles.iter().any(|profile| {
        profile.get("id").and_then(Value::as_str) == Some(selected)
            && crate::llm_profile_value_is_enabled(profile)
    });
    if !enabled {
        return Err((
            "llm_profile_unavailable",
            format!("Missing or disabled model profile: {selected}"),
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
            format!("Failed to generate a local ID: {error}"),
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
mod tests;
