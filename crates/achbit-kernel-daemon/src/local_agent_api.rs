#[cfg(test)]
use self::journal::{journal_stream_response, message_history_response};
pub(crate) use self::journal::{
    local_agent_agent_lifecycle_read, local_agent_command_commit, local_agent_command_read,
    local_agent_event_append, local_agent_events_append_batch, local_agent_events_read,
    local_agent_history_version, local_agent_message_history, local_agent_overview_facts,
    local_agent_provider_usage_read, local_agent_resources_read, local_agent_run_lifecycle_read,
    local_agent_run_lifecycles_read, local_agent_transcript_facts,
};
pub(crate) use self::provider::{evidence_reviewer_stream, local_agent_provider_stream};
#[cfg(test)]
use self::provider::{validate_local_provider_request, validate_provider_search_binding};
mod attachment_locations;
pub(crate) use attachment_locations::local_agent_attachment_locations;
mod journal;
mod provider;
mod runtime_cleanup;
mod runtime_preparation;
use crate::local_agent_kernel::{
    LocalAgentKernel, LocalAgentKernelError, LocalAgentPermissionPolicy, LocalToolExecutionRequest,
    PermissionMode, PrepareToolCatalogRequest, ReleaseToolCatalogRequest, WorkspaceResolverPort,
};
use crate::local_agent_provider_runtime::{ProviderRuntimeRegistry, ProviderRuntimeSnapshot};
use crate::local_agent_store::{
    JournalEventPublication, LocalAgentJournal, LocalAgentStoreError, ReadingFactsEncoder,
    RunProviderRuntime, READING_FACTS_V1,
};
use crate::prelude::*;
use crate::*;
use achbit_kernel_runtime::executors::web_search_availability;
use achbit_kernel_tools::ToolAvailability;
use axum::http::HeaderMap;

const SESSION_SERVICE_TOKEN_HEADER: &str = "x-achbit-session-service-token";

#[cfg(unix)]
type CommandReadRoots = fn(&FsPath) -> std::io::Result<Vec<PathBuf>>;

type PreparedRuns = HashMap<PreparedRunKey, Vec<PreparedRunRecord>>;

#[derive(Clone)]
pub(crate) struct LocalAgentRuntime {
    token: Arc<str>,
    pub(crate) journal: LocalAgentJournal,
    pub(crate) kernel: LocalAgentKernel,
    provider_runtimes: ProviderRuntimeRegistry,
    #[cfg(unix)]
    command_read_roots: Option<CommandReadRoots>,
    pub(crate) provider_transport: crate::provider_transport::ProviderTransport,
    runtime_transition: Arc<Mutex<()>>,
    // Keep separately committed edits in order until their new-root defaults are published.
    pub(crate) conversation_preferences: Arc<tokio::sync::Mutex<()>>,
    run_transitions: Arc<Mutex<HashMap<PreparedRunKey, std::sync::Weak<Mutex<()>>>>>,
    prepared_runs: Arc<Mutex<PreparedRuns>>,
    reader_resources: crate::local_agent_mcp::ReaderResources,
    active_runtime_settings: Arc<Mutex<Value>>,
    session_store_path: Arc<std::path::PathBuf>,
    tool_record_store_path: Arc<std::path::PathBuf>,
}

impl std::fmt::Debug for LocalAgentRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LocalAgentRuntime([REDACTED])")
    }
}

impl LocalAgentRuntime {
    pub(crate) fn open(
        session_store_path: &FsPath,
        catalog_reader: &crate::local_agent_store::SessionCatalogReader,
        tool_record_store_path: &FsPath,
        workspace_resolver: Arc<dyn WorkspaceResolverPort>,
        settings: &Value,
        token: Arc<str>,
    ) -> Result<Self, String> {
        let journal =
            LocalAgentJournal::open_with_catalog(session_store_path, Some(catalog_reader))
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
        let kernel =
            LocalAgentKernel::open(tool_record_store_path, journal.clone(), workspace_resolver)
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
        Ok(Self {
            token,
            journal,
            kernel,
            provider_runtimes: ProviderRuntimeRegistry::default(),
            #[cfg(unix)]
            command_read_roots: cfg!(target_os = "macos")
                .then_some(achbit_kernel_runtime::shell_environment::unix_runtime_read_roots),
            provider_transport: crate::provider_transport::ProviderTransport::new()
                .map_err(|error| format!("provider_client_init_failed: {error}"))?,
            runtime_transition: Arc::new(Mutex::new(())),
            conversation_preferences: Arc::default(),
            run_transitions: Arc::new(Mutex::new(HashMap::new())),
            prepared_runs: Arc::new(Mutex::new(HashMap::new())),
            reader_resources: Default::default(),
            active_runtime_settings: Arc::new(Mutex::new(settings.clone())),
            session_store_path: Arc::new(session_store_path.to_path_buf()),
            tool_record_store_path: Arc::new(tool_record_store_path.to_path_buf()),
        })
    }

    pub(crate) fn shutdown_plugins(&self) -> Result<(), String> {
        self.kernel
            .shutdown_plugins()
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
        self.reader_resources.clear();
        self.provider_runtimes.clear()
    }

    pub(crate) fn runtime_transition(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        self.runtime_transition
            .lock()
            .map_err(|_| "Agent runtime transition lock poisoned.".to_string())
    }

    fn lock_prepared_runs(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, PreparedRuns>, RunPreparationError> {
        self.prepared_runs.lock().map_err(|_| {
            RunPreparationError::new(
                "prepared_run_registry_lock_failed",
                "Prepared run registry lock poisoned.",
            )
        })
    }

    // Wait for a run only before acquiring shared state. Independent runs must not
    // inherit external preparation latency; the same run still drains admitted work.
    fn run_transition(&self, key: &PreparedRunKey) -> Result<Arc<Mutex<()>>, RunPreparationError> {
        let mut transitions = self.run_transitions.lock().map_err(|_| {
            RunPreparationError::new(
                "run_transition_lock_failed",
                "Run transition registry lock poisoned.",
            )
        })?;
        transitions.retain(|_, transition| transition.strong_count() > 0);
        if let Some(transition) = transitions.get(key).and_then(std::sync::Weak::upgrade) {
            return Ok(transition);
        }
        let transition = Arc::new(Mutex::new(()));
        transitions.insert(key.clone(), Arc::downgrade(&transition));
        Ok(transition)
    }

    pub(crate) fn active_runtime_settings(&self) -> Result<Value, String> {
        self.active_runtime_settings
            .lock()
            .map(|settings| settings.clone())
            .map_err(|_| "Active agent runtime settings lock poisoned.".to_string())
    }

    /// Acquire all fallible resources before persisting. Once persistence succeeds,
    /// publishing the prepared in-memory value cannot fail.
    pub(crate) fn publish_runtime_settings(
        &self,
        patch: &Value,
        persist: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let mut settings = self
            .active_runtime_settings
            .lock()
            .map_err(|_| "Active agent runtime settings lock poisoned.".to_string())?;
        let mut next = settings.clone();
        merge_object(&mut next, patch);
        persist()?;
        *settings = next;
        Ok(())
    }

    fn authorize(&self, headers: &HeaderMap) -> bool {
        headers
            .get(SESSION_SERVICE_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value == self.token.as_ref())
    }
}

fn prepare_web_search_binding(
    provider: &ProviderRuntimeSnapshot,
    permissions: LocalAgentPermissionPolicy,
    kernel_adapter_callable: bool,
) -> Value {
    if permissions.network_mode() == PermissionMode::Deny {
        return json!({ "owner": "unavailable" });
    }
    if permissions.network_mode() == PermissionMode::Allow
        && provider.api_surface == "responses"
        && provider.hosted_web_search == "web_search"
    {
        return json!({
            "owner": "providerHosted",
            "providerToolType": "web_search",
        });
    }
    if kernel_adapter_callable {
        json!({ "owner": "kernelAdapter", "toolName": "web.search" })
    } else {
        json!({ "owner": "unavailable" })
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct PreparedRunKey {
    session_id: String,
    run_id: String,
}

#[derive(Clone)]
struct PreparedRunRecord {
    runtime_settings: Value,
    executor_config: achbit_kernel_runtime::executors::KernelExecutorConfig,
    secrets: crate::DaemonSecretProvider,
    provider_binding: crate::local_agent_provider_runtime::ProviderRuntimeBinding,
    approval_reviewer_binding:
        Result<crate::local_agent_provider_runtime::ProviderRuntimeBinding, String>,
    plugin_selection: crate::local_agent_plugins::ResolvedPluginSelection,
    // Request-owned discovery roots; instructions are frozen separately in the first response.
    bound_project_roots: Vec<std::path::PathBuf>,
    skill_scope: crate::local_agent_plugins::SkillScope,
    skill_bindings: Vec<(String, std::path::PathBuf)>,
    encountered_skill_uris: Vec<String>,
    // None after retirement; immutable response identity remains available for restore/release.
    mcp: Option<crate::local_agent_mcp::McpRuntime>,
    kernel_catalog_snapshot_ref: String,
    response: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ApprovalStateRequest {
    session_id: String,
    run_id: String,
    kernel_catalog_snapshot_ref: String,
    #[serde(default)]
    check_evidence: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RetireToolViewsRequest {
    session_id: String,
    run_id: String,
    keep_kernel_catalog_snapshot_ref: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateLocalSessionRequest {
    branch: Option<crate::local_agent_store::branch::BranchSource>,
    session_id: String,
    display_title: String,
    workspace_bindings: Value,
    profile_id: Option<String>,
    agent_context: Option<Value>,
    recipe: Option<Value>,
    subagent_settings: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AppendLocalEventsRequest {
    events: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct LocalSessionEventsQuery {
    after: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CancelLocalToolRequest {
    call_id: String,
    attempt_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PrepareRunRuntimeRequest {
    session_id: String,
    run_id: String,
    #[serde(default)]
    workspace_binding_ids: Option<Vec<String>>,
    #[serde(default)]
    project_instruction_binding_ids: Vec<String>,
    #[serde(default)]
    skill_source_binding_ids: Option<Vec<String>>,
    #[serde(default)]
    skill_read_call_ids: Option<Vec<String>>,
    #[serde(default)]
    encountered_skill_uris: Option<Vec<String>>,
    profile_id: Option<String>,
    reasoning_effort_override: Option<String>,
    legacy_model_context: Option<crate::local_agent_provider_runtime::LegacyModelContext>,
    environment: Option<Value>,
    host_binding: Option<Value>,
    rebind_host: Option<RebindHostRequest>,
    #[serde(default)]
    restore_environment: bool,
    restore_tool_view_ref: Option<String>,
    #[serde(default)]
    model_activation: bool,
    #[serde(default)]
    refresh_plugins: bool,
    #[serde(default)]
    plugin_selections: Vec<crate::local_agent_plugins::PluginSelectionInput>,
    #[serde(default)]
    inherited_plugin_selections: Vec<crate::local_agent_plugins::PluginSelectionInput>,
    #[serde(default)]
    legacy_skill_entry_paths: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RebindHostRequest {
    command_id: String,
    expected_binding: Value,
    host_binding: Value,
}

#[derive(Debug)]
struct RunPreparationError {
    code: &'static str,
    message: String,
}

impl RunPreparationError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<LocalAgentKernelError> for RunPreparationError {
    fn from(error: LocalAgentKernelError) -> Self {
        Self::new(error.code, error.message)
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalProviderRequest {
    provider_attempt_id: Option<String>,
    attempt: Option<u8>,
    protocol_version: String,
    request_id: String,
    session_id: String,
    run_id: String,
    provider_runtime_ref: String,
    profile_id: String,
    purpose: String,
    response_constraint: String,
    response_format: Option<crate::llm_transport::StructuredResponseFormat>,
    max_output_tokens: u32,
    workspace_bindings: Vec<LocalProviderWorkspaceBinding>,
    messages: Vec<LocalProviderMessage>,
    tools: Vec<LlmToolDefinition>,
    hosted_tools: Vec<LocalProviderHostedTool>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalProviderWorkspaceBinding {
    workspace_id: String,
    display_name: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalProviderMessage {
    pub(crate) role: String,
    pub(crate) content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<LocalProviderImageReference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) files: Vec<LocalProviderFileReference>,
    #[serde(skip)]
    pub(crate) file_data: Vec<LocalProviderFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tool_images: Vec<LocalProviderToolImageReference>,
    #[serde(skip)]
    pub(crate) image_data: Vec<LocalProviderImage>,
    pub(crate) reasoning_content: Option<String>,
    pub(crate) reasoning_signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) provider_replay: Option<crate::llm_protocol::ProviderNativeReplay>,
    pub(crate) tool_call_id: Option<String>,
    pub(crate) provider_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tool_outcome: Option<ProviderToolOutcome>,
    pub(crate) tool_calls: Option<Vec<LocalProviderToolCall>>,
    pub(crate) provider_items: Option<Vec<Value>>,
    pub(crate) provider_output_blocks: Option<Vec<Value>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ProviderToolOutcome {
    Completed,
    Denied,
    Failed,
    Cancelled,
    InputRejected,
    NotExecuted,
    Indeterminate,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalProviderImageReference {
    pub(crate) workspace_id: String,
    pub(crate) logical_path: String,
    pub(crate) media_type: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalProviderFileReference {
    pub(crate) workspace_id: String,
    pub(crate) logical_path: String,
    pub(crate) media_type: String,
    pub(crate) display_name: String,
}

#[derive(Debug)]
pub(crate) struct LocalProviderFile {
    pub(crate) media_type: String,
    pub(crate) filename: String,
    pub(crate) base64: String,
}
impl LocalProviderFile {
    pub(crate) fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.media_type, self.base64)
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalProviderToolImageReference {
    pub(crate) call_id: String,
    pub(crate) artifact_id: String,
}

#[derive(Debug)]
pub(crate) struct LocalProviderImage {
    pub(crate) media_type: String,
    pub(crate) base64: String,
}
impl LocalProviderImage {
    pub(crate) fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.media_type, self.base64)
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalProviderToolCall {
    pub(crate) call_id: String,
    pub(crate) provider_call_id: String,
    pub(crate) name: String,
    pub(crate) input: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thought_signature: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalProviderHostedTool {
    #[serde(rename = "type")]
    pub(crate) tool_type: String,
    pub(crate) provider_tool_type: String,
}

pub(crate) async fn local_agent_session_create(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<CreateLocalSessionRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match crate::conversation_catalog::directory_references::with_initial_binding_admission(
        &state,
        &body.workspace_bindings,
        || {
            state.local_agent.journal.create_session_with_branch(
                &body.session_id,
                &body.display_title,
                &body.workspace_bindings,
                body.profile_id.as_deref(),
                body.agent_context.as_ref(),
                body.recipe.as_ref(),
                body.subagent_settings.as_ref(),
                body.branch.as_ref(),
            )
        },
    ) {
        Ok(event) => ApiResponse::ok(event),
        Err(error) => store_error(error),
    }
}

pub(crate) async fn local_agent_settings_get(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    let gui = state.gui.lock().expect("gui state lock");
    match subagent_defaults(&gui.user_settings) {
        Ok(defaults) => ApiResponse::ok(defaults),
        Err(error) => ApiResponse::error(error.code, error.message),
    }
}

pub(crate) fn subagent_defaults(
    settings: &Value,
) -> Result<Value, crate::local_agent_store::LocalAgentStoreError> {
    let mut result = serde_json::Map::new();
    for field in [
        "enabled",
        "profileId",
        "reasoningEffort",
        "maxConcurrent",
        "maxCallsPerRun",
        "maxMembersPerSession",
        "allowMemberAnalysis",
        "allowFullConfiguration",
        "presets",
    ] {
        let key = format!("agent.subagents.{field}");
        let value = settings.get(&key).ok_or_else(|| {
            LocalAgentStoreError::new(
                "agent_settings_missing",
                format!("Missing subagent setting: {key}"),
            )
        })?;
        result.insert(field.into(), value.clone());
    }
    let captured = Value::Object(result);
    crate::local_agent_store::validate_subagent_settings(&captured)?;
    Ok(captured)
}

pub(crate) async fn local_agent_models_get(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    let gui = state.gui.lock().expect("gui state lock");
    match available_agent_models(&gui) {
        Ok(models) => ApiResponse::ok(json!(models)),
        Err(error) => ApiResponse::error("agent_models_unavailable", error),
    }
}

pub(crate) fn available_agent_models(gui: &GuiState) -> Result<Vec<Value>, String> {
    let profiles = gui.llm_profiles.usable()?["profiles"]
        .as_array()
        .expect("validated profile list");
    let mut models = Vec::new();
    for profile in profiles {
        if !crate::llm_profiles::llm_profile_value_is_enabled(profile) {
            continue;
        }
        let profile_id = profile["id"].as_str().expect("validated profile id");
        let Ok(binding) = ProviderRuntimeRegistry::prepare(gui, Some(profile_id), None) else {
            continue;
        };
        let snapshot = binding.snapshot();
        let resolved = binding.profile();
        let efforts: &[&str] = if snapshot.thinking.as_deref() == Some("disabled") {
            &[]
        } else if let Some(efforts) = crate::llm_protocol::qwen_chat_efforts(&resolved) {
            efforts
        } else if matches!(
            profile["providerFlavor"].as_str(),
            Some("deepseek" | "zhipu")
        ) {
            &["low", "high", "max"]
        } else {
            &["low", "medium", "high", "xhigh", "max"]
        };
        let mut model = json!({
            "profileId": profile_id,
            "name": profile["name"],
            "model": profile["model"],
            "reasoningEfforts": efforts,
            "parameters": {
                "adapterId":resolved.connection.adapter_id,
                "kind":resolved.kind, "providerFlavor":resolved.provider_flavor,
                "contextWindowTokens":snapshot.context_target_tokens.unwrap_or(snapshot.context_window_tokens), "maxOutputTokens":snapshot.max_output_tokens,
                "imageInput":resolved.image_input, "fileInputMediaTypes":resolved.file_input_media_types,
                "temperature":resolved.temperature, "hostedWebSearch":resolved.hosted_web_search
            },
        });
        if let Some(thinking) = &snapshot.thinking {
            model["thinking"] = json!(thinking);
        }
        if !efforts.is_empty() {
            if let Some(effort) = &snapshot.reasoning_effort {
                model["reasoningEffort"] = json!(effort);
            }
        }
        models.push(model);
    }
    Ok(models)
}

pub(crate) async fn local_agent_child_session_create(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<crate::conversation_api::CreateAgentSessionRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    crate::conversation_api::create_agent_session(state, body).await
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
pub(crate) enum DeletionCheck {
    Physical(Vec<String>),
    Family {
        #[serde(rename = "rootSessionId")]
        root: String,
        #[serde(rename = "sessionIds")]
        ids: Vec<String>,
        #[serde(rename = "inactivePreview")]
        inactive_preview: Option<String>,
    },
}

pub(crate) async fn local_agent_check_deletion(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(check): Json<DeletionCheck>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match tokio::task::spawn_blocking(move || match check {
        DeletionCheck::Physical(ids) => state
            .local_agent
            .with_deletable_archives(ids.iter().map(String::as_str), || Ok(json!(true))),
        DeletionCheck::Family {
            root,
            ids,
            inactive_preview,
        } => {
            for id in &ids {
                crate::browser_tools::check_session_services(
                    id,
                    &state.local_agent.kernel.session_output_directory(id),
                )
                .map_err(|error| LocalAgentStoreError::new("session_delete_active_run", error))?;
            }
            let gui = state.gui.lock().expect("gui state lock");
            state
                .local_agent
                .with_deletable_archives(ids.iter().map(String::as_str), || {
                    crate::session_deletion::stage(
                        &state,
                        &gui,
                        &root,
                        &ids,
                        inactive_preview.as_deref(),
                    )
                    .map(|extra| json!(extra))
                })
        }
    })
    .await
    {
        Ok(Ok(data)) => ApiResponse::ok(data),
        Ok(Err(error)) => store_error(error),
        Err(error) => ApiResponse::error("session_archive_check_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_session_delete(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match tokio::task::spawn_blocking(move || {
        let count = state.local_agent.delete_session_archive(&session_id)?;
        state.local_agent.journal.publication(
            json!({"deleted": true, "toolRecordCount": count}),
            &session_id,
            true,
        )
    })
    .await
    {
        Ok(Ok(publication)) => ApiResponse::ok(publication),
        Ok(Err(error)) => store_error(error),
        Err(error) => ApiResponse::error("session_archive_delete_failed", error.to_string()),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct TranscriptQuery {
    around: Option<i64>,
    #[serde(rename = "knownTip")]
    known_tip: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadResourceJournalRequest {
    #[serde(default)]
    record_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunLifecyclesRequest {
    cursors: Vec<crate::local_agent_store::RunLifecycleCursor>,
}

#[derive(Deserialize)]
pub(crate) struct OverviewQuery {
    measurement: Option<i64>,
    #[serde(rename = "runInput")]
    run_input: Option<i64>,
}

pub(crate) async fn local_agent_run_runtime_prepare(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<PrepareRunRuntimeRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    let runtime = state.local_agent.clone();
    let gui = state.gui.clone();
    let service = Arc::new(state.session_service.clone());
    let host = state.execution.plugin_host(gui.clone());
    match tokio::task::spawn_blocking(move || {
        runtime.prepare_with_host(&gui, service, body, Some(host))
    })
    .await
    {
        Ok(Ok(prepared)) => ApiResponse::ok(prepared),
        Ok(Err(error)) => ApiResponse::error(error.code, error.message),
        Err(error) => ApiResponse::error("run_runtime_prepare_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_approval_state(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<ApprovalStateRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    let runtime = state.local_agent.clone();
    match tokio::task::spawn_blocking(move || runtime.approval_state(body)).await {
        Ok(Ok(state)) => ApiResponse::ok(json!({ "state": state })),
        Ok(Err(error)) => ApiResponse::error(error.code, error.message),
        Err(error) => ApiResponse::error("approval_state_read_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_tool_views_retire(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<RetireToolViewsRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    let runtime = state.local_agent.clone();
    match tokio::task::spawn_blocking(move || runtime.retire_tool_views(body)).await {
        Ok(Ok(reply)) => ApiResponse::ok(reply),
        Ok(Err(error)) => ApiResponse::error(error.code, error.message),
        Err(error) => ApiResponse::error("tool_views_retire_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_run_runtime_release(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<ReleaseToolCatalogRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    let runtime = state.local_agent.clone();
    match tokio::task::spawn_blocking(move || runtime.release_run_runtime(body)).await {
        Ok(Ok(reply)) => ApiResponse::ok(reply),
        Ok(Err(error)) => ApiResponse::error(error.code, error.message),
        Err(error) => ApiResponse::error("run_runtime_release_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_kernel_prepare(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<crate::local_agent_kernel::LocalToolPreparationRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    let kernel = state.local_agent.kernel.clone();
    match tokio::task::spawn_blocking(move || kernel.prepare_file_calls(body)).await {
        Ok(Ok(reply)) => ApiResponse::ok(reply),
        Ok(Err(error)) => kernel_error(error),
        Err(error) => ApiResponse::error("tool_prepare_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_tool_execute(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<LocalToolExecutionRequest>,
) -> axum::response::Response {
    use achbit_kernel_runtime::executors::KernelProgressSink;
    use axum::response::IntoResponse;
    if let Err(response) = require_session_service(&state, &headers) {
        return response.into_response();
    }
    let kernel = state.local_agent.kernel.clone();
    // One execution stream, with bounded backpressure. Progress is never stored
    // here; the final record remains the sole execution outcome.
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<Value>(64);
    let progress_sender = sender.clone();
    let call_id = body.call_id.clone();
    let attempt_id = body.attempt_id.clone();
    let progress = KernelProgressSink::new(move |progress| {
        let _ = progress_sender.blocking_send(json!({
            "type": "progress", "callId": call_id, "attemptId": attempt_id, "progress": progress,
        }));
    });
    tokio::spawn(async move {
        let frame = match tokio::task::spawn_blocking(move || {
            kernel.execute_with_progress(body, progress)
        })
        .await
        {
            Ok(Ok(reply)) => json!({ "type": "reply", "reply": reply }),
            Ok(Err(error)) => {
                json!({ "type": "error", "code": error.code, "message": error.message })
            }
            Err(error) => {
                json!({ "type": "error", "code": "tool_runtime_join_failed", "message": error.to_string() })
            }
        };
        let _ = sender.send(frame).await;
    });
    let stream = async_stream::stream! {
        while let Some(frame) = receiver.recv().await {
            // Value serialization cannot fail; each frame is a single NDJSON line.
            yield Ok::<_, std::convert::Infallible>(bytes::Bytes::from(format!("{frame}\n")));
        }
    };
    (
        [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

pub(crate) async fn local_agent_plan_admission(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<crate::local_agent_kernel::PlanAdmissionRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match state.local_agent.kernel.plan_admission(body) {
        Ok(scope) => ApiResponse::ok(scope),
        Err(error) => kernel_error(error),
    }
}

pub(crate) async fn local_agent_tool_cancel(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<CancelLocalToolRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    let kernel = state.local_agent.kernel.clone();
    match tokio::task::spawn_blocking(move || kernel.cancel(&body.call_id, &body.attempt_id)).await
    {
        Ok(Ok(reply)) => ApiResponse::ok(reply),
        Ok(Err(error)) => kernel_error(error),
        Err(error) => ApiResponse::error("tool_cancel_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_processes(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<crate::managed_processes::ReadRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    #[cfg(windows)]
    let kernel = state.local_agent.kernel.clone();
    let jobs = state.local_agent.kernel.jobs.clone();
    match tokio::task::spawn_blocking(move || {
        if let Some(id) = &body.cancel_job_id {
            jobs.control(
                &body.session_id,
                &body.run_id,
                id,
                "cancel",
                None,
                &achbit_kernel_runtime::executors::KernelCancellationToken::default(),
            )?;
        }
        if body.cancel {
            jobs.cancel_run(&body.session_id, &body.run_id)?;
        }
        let snapshots = jobs.snapshots(
            &body.session_id,
            &body.run_id,
            &body.revisions,
            body.wait_ms,
        )?;
        #[cfg(windows)]
        let snapshots = {
            let mut snapshots = snapshots;
            snapshots.extend(kernel.recover_cancelled_jobs(&body)?);
            snapshots
        };
        Ok::<_, String>(snapshots)
    })
    .await
    {
        Ok(Ok(jobs)) => ApiResponse::ok(json!({"jobs":jobs})),
        Ok(Err(error)) => ApiResponse::error("managed_process_failed", error),
        Err(error) => ApiResponse::error("managed_process_join_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_tool_record(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Path(call_id): Path<String>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match state.local_agent.kernel.read_record(&call_id) {
        Ok(record) => ApiResponse::ok(record.unwrap_or(Value::Null)),
        Err(error) => kernel_error(error),
    }
}

pub(crate) fn require_session_service(
    state: &HostState,
    headers: &HeaderMap,
) -> Result<(), Json<ApiResponse>> {
    headers
        .get(SESSION_SERVICE_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == state.service_token.as_ref())
        .then_some(())
        .ok_or_else(|| {
            ApiResponse::error(
                "session_service_unauthorized",
                "Invalid session service transport token.",
            )
        })
}

fn store_error(error: LocalAgentStoreError) -> Json<ApiResponse> {
    ApiResponse::error(error.code, error.message)
}

fn kernel_error(error: LocalAgentKernelError) -> Json<ApiResponse> {
    ApiResponse::error(error.code, error.message)
}

fn local_provider_error(request_id: &str, code: &str, message: &str) -> Response {
    let event = json!({
        "schemaVersion": "achbit.provider-event",
        "requestId": request_id,
        "type": "failed",
        "data": { "code": code, "message": message },
    });
    (
        [
            (header::CONTENT_TYPE, "text/event-stream; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        format!("event: provider_event\ndata: {event}\n\n"),
    )
        .into_response()
}

pub(crate) fn random_service_token() -> Result<String, String> {
    let mut entropy = [0u8; 32];
    getrandom::fill(&mut entropy).map_err(|error| error.to_string())?;
    let mut token = String::from("session-service-v2:");
    for byte in entropy {
        use std::fmt::Write as _;
        write!(&mut token, "{byte:02x}").expect("writing to String cannot fail");
    }
    Ok(token)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod runtime_tests;
