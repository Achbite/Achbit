use self::admission::{permission_mode, workspace_mutation_mode};
use self::catalog_lifecycle::catalog_error;
use self::tool_receipts::{
    approval_reply, cancel_reply, effect_summary, execution_reply, input_rejection_reply,
    process_effect_names, required_record_string, sqlite_is_empty, tool_record,
    tool_record_from_execution_result, validate_record_replay, verify_tool_record_store,
    verify_tool_record_store_version,
};
mod admission;
mod catalog_lifecycle;
mod cleanup_evidence;
mod execution;
mod tool_preparation;
mod tool_receipts;
#[cfg(any(windows, test))]
pub(crate) mod windows_owner;
use crate::command_denylist::CommandDenylist;
#[cfg(feature = "debug-control")]
pub(crate) mod debug_operations;
mod file_mutations;
mod file_permissions;
use crate::local_agent_mcp::McpRuntime;
use crate::local_agent_store::{
    LocalAgentJournal, LocalAgentStoreError, ManagedJobIdentity, RunCleanupFacts,
    UnconfirmedResource,
};
use crate::local_agent_tool_catalog::{
    CatalogEffectScope, CatalogRetirement, PhysicalAttemptLease, PreparedCatalogBinding,
    PreparedToolInput, ToolCatalogError, ToolCatalogSnapshot,
};
use achbit_kernel_runtime::executors::{
    resolved_network_target, KernelCancellationToken, KernelExecutorConfig,
    KernelToolExecutionContext, KernelToolExecutionOutcome, KernelToolExecutionResult,
    SecretProvider,
};
use achbit_kernel_runtime::file_access::FileAccessScope;
use achbit_kernel_runtime::workspace_boundary::WorkspaceBoundary;
use achbit_kernel_tools::kernel_internal::{
    KernelCanonicalInvocation, KernelDeleteTarget, KernelExecutionScope, KernelWorkspaceMode,
};
use achbit_kernel_tools::{ToolAvailability, ToolInputIssue};
use file_mutations::{FileMutationLocks, PreparedFileCall};
use file_permissions::RequestedFiles;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const KERNEL_REQUEST_VERSION: &str = "achbit.kernel-request";
const KERNEL_REPLY_VERSION: &str = "achbit.kernel-reply";
const TOOL_RECORD_SCHEMA: &str = include_str!("../../../contracts/agent-runtime/tool-record.sql");
const TOOL_RECORD_STORE_VERSION: u32 = 1;
const ATTEMPT_CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PlanAdmissionRequest {
    pub(crate) session_id: String,
    pub(crate) run_id: String,
    pub(crate) mutation_manifest: Value,
}

#[derive(Debug, Clone)]
pub(crate) struct LocalAgentKernelError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
    input_issues: Option<Vec<ToolInputIssue>>,
}

impl LocalAgentKernelError {
    fn input(path: &str, rule: &str, message: &str, expected: Option<Value>) -> Self {
        Self {
            code: "tool_input_invalid",
            message: message.into(),
            input_issues: Some(vec![ToolInputIssue::new(path, rule, message, expected)]),
        }
    }
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            input_issues: None,
        }
    }
}

impl From<LocalAgentStoreError> for LocalAgentKernelError {
    fn from(value: LocalAgentStoreError) -> Self {
        Self::new(value.code, value.message)
    }
}

#[derive(Clone)]
pub(crate) enum WorkspaceAccess {
    Project,
    SessionInput(String),
    SessionWorkdir(String),
}

impl WorkspaceAccess {
    fn owner_session_id(&self) -> Option<&str> {
        match self {
            Self::Project => None,
            Self::SessionInput(owner) | Self::SessionWorkdir(owner) => Some(owner),
        }
    }

    fn read_only(&self) -> bool {
        matches!(self, Self::SessionInput(_))
    }
}

pub(crate) struct ResolvedWorkspace {
    pub root: String,
    pub access: WorkspaceAccess,
}

pub(crate) trait WorkspaceResolverPort: Send + Sync {
    fn resolve(&self, workspace_id: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError>;
    fn reads_assignment_workdir(
        &self,
        _session: &str,
        _run: &str,
        _workspace: &str,
        _owner: &str,
    ) -> Result<bool, LocalAgentKernelError> {
        Ok(false)
    }
}

#[derive(Clone)]
pub(crate) struct HostWorkspaceResolver {
    gui: Arc<Mutex<crate::GuiState>>,
}

impl HostWorkspaceResolver {
    pub(crate) fn new(gui: Arc<Mutex<crate::GuiState>>) -> Self {
        Self { gui }
    }
}

impl WorkspaceResolverPort for HostWorkspaceResolver {
    fn reads_assignment_workdir(
        &self,
        session: &str,
        run: &str,
        workspace: &str,
        owner: &str,
    ) -> Result<bool, LocalAgentKernelError> {
        let catalog = self
            .gui
            .lock()
            .map_err(|_| {
                LocalAgentKernelError::new(
                    "workspace_catalog_lock_failed",
                    "Workspace catalog lock poisoned.",
                )
            })?
            .paths
            .catalog_store_path
            .clone();
        rusqlite::Connection::open_with_flags(catalog, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|db| {
                file_permissions::reads_assignment_workdir(&db, session, run, workspace, owner)
            })
            .map_err(|e| LocalAgentKernelError::new("workspace_catalog_unavailable", e.to_string()))
    }

    fn resolve(&self, workspace_id: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
        validate_id("workspaceId", workspace_id)?;
        let gui = self.gui.lock().map_err(|_| {
            LocalAgentKernelError::new(
                "workspace_catalog_lock_failed",
                "Workspace catalog lock poisoned.",
            )
        })?;
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return Err(LocalAgentKernelError::new(
                "workspace_catalog_unavailable",
                error,
            ));
        }
        gui.conversation_catalog
            .workspace(workspace_id)
            .map(|workspace| ResolvedWorkspace {
                root: workspace.canonical_root.clone(),
                access: match &workspace.owner_session_id {
                    Some(owner) if workspace.session_workdir => {
                        WorkspaceAccess::SessionWorkdir(owner.clone())
                    }
                    Some(owner) => WorkspaceAccess::SessionInput(owner.clone()),
                    None => WorkspaceAccess::Project,
                },
            })
            .ok_or_else(|| {
                LocalAgentKernelError::new(
                    "workspace_not_found",
                    format!("Workspace not found: {workspace_id}"),
                )
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PermissionMode {
    Allow,
    Ask,
    Review,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellApprovalMode {
    Ask,
    Review,
    Allow,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ShellCommandRule {
    decision: String,
    context: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceMutationMode {
    Plan,
    Review,
    Allow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestedPlanStage {
    Preparing,
    Confirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreparedEffectScope {
    LocalRead,
    WorkspaceRead,
    WorkspaceMutation,
    Process,
    Network,
    External,
}

/// The Kernel applies user policy to prepared tools. Shell capabilities are
/// selected here, never from model-supplied permission switches.
#[derive(Debug, Clone)]
pub(crate) struct LocalAgentPermissionPolicy {
    pub(crate) file_scope: Option<crate::local_agent_recipe::AgentFileScope>,
    pub(crate) constraints: crate::local_agent_recipe::PolicyConstraints,
    workspace_mutation: WorkspaceMutationMode,
    requested_plan: Option<RequestedPlanStage>,
    shell: ShellApprovalMode,
    shell_full_access: bool,
    command_rules: Vec<ShellCommandRule>,
    pub(crate) settings: Value,
    network: PermissionMode,
    external: PermissionMode,
    command_denylist: CommandDenylist,
}

impl LocalAgentPermissionPolicy {
    pub(crate) fn from_settings(settings: &Value) -> Result<Self, LocalAgentKernelError> {
        let shell = match settings.get("agent.permissions.shell") {
            None => ShellApprovalMode::Ask,
            Some(value) => match value.as_str() {
                Some("ask") => ShellApprovalMode::Ask,
                Some("review") => ShellApprovalMode::Review,
                Some("allow") => ShellApprovalMode::Allow,
                _ => {
                    return Err(LocalAgentKernelError::new(
                        "agent_permission_setting_invalid",
                        "Shell approval must be ask, review, or allow.",
                    ))
                }
            },
        };
        let shell_full_access = match settings.get("agent.permissions.shellAccess") {
            None => false,
            Some(value) => match value.as_str() {
                Some("workspace") => false,
                Some("full") => true,
                _ => {
                    return Err(LocalAgentKernelError::new(
                        "agent_permission_setting_invalid",
                        "Shell access must be workspace or full.",
                    ))
                }
            },
        };
        let encoded = settings
            .get("agent.permissions.commandRules")
            .map(|value| {
                value.as_str().ok_or_else(|| {
                    LocalAgentKernelError::new(
                        "agent_permission_setting_invalid",
                        "Command rules must be a JSON string.",
                    )
                })
            })
            .transpose()?
            .unwrap_or("[]");
        if let Some(roots) = settings.get("agent.permissions.runtimeReadRoots") {
            let valid = roots.as_array().is_some_and(|roots| {
                roots.iter().all(|root| {
                    root.as_str()
                        .is_some_and(|path| Path::new(path).is_absolute())
                })
            });
            if !valid {
                return Err(LocalAgentKernelError::new(
                    "runtime_read_roots_invalid",
                    "Runtime dependency directories must be an array of absolute paths.",
                ));
            }
        }
        let command_rules: Vec<ShellCommandRule> =
            serde_json::from_str(encoded).map_err(|error| {
                LocalAgentKernelError::new(
                    "agent_permission_setting_invalid",
                    format!("Invalid command rules: {error}"),
                )
            })?;
        if command_rules.len() > 256
            || command_rules.iter().any(|rule| {
                rule.context["command"]
                    .as_str()
                    .is_none_or(|command| command.trim().is_empty() || command.len() > 16384)
                    || rule.context["workspaceId"]
                        .as_str()
                        .is_none_or(str::is_empty)
                    || !rule.context["environment"].is_object()
                    || !matches!(rule.decision.as_str(), "allow" | "ask" | "deny")
            })
        {
            return Err(LocalAgentKernelError::new(
                "agent_permission_setting_invalid",
                "Invalid command, environment or decision in command rule.",
            ));
        }
        Ok(Self {
            constraints: Default::default(),
            file_scope: None,
            shell,
            shell_full_access,
            command_rules,
            settings: settings.clone(),
            workspace_mutation: workspace_mutation_mode(settings)?,
            requested_plan: None,
            network: permission_mode(
                settings,
                "agent.permissions.networkRead",
                PermissionMode::Allow,
            )?,
            external: permission_mode(settings, "agent.permissions.external", PermissionMode::Ask)?,
            command_denylist: CommandDenylist::from_settings(settings).map_err(|message| {
                LocalAgentKernelError::new("agent_permission_setting_invalid", message)
            })?,
        })
    }

    pub(crate) fn require_manual_plan(&mut self, confirmed: bool) {
        self.requested_plan = Some(if confirmed {
            RequestedPlanStage::Confirmed
        } else {
            RequestedPlanStage::Preparing
        });
        self.workspace_mutation = WorkspaceMutationMode::Plan;
    }

    fn with_constraints(
        mut self,
        constraints: crate::local_agent_recipe::PolicyConstraints,
    ) -> Self {
        self.constraints = constraints;
        self
    }

    fn mode(&self, scope: PreparedEffectScope) -> Option<PermissionMode> {
        match scope {
            PreparedEffectScope::Network => Some(self.network),
            PreparedEffectScope::External => Some(self.external),
            PreparedEffectScope::LocalRead
            | PreparedEffectScope::WorkspaceRead
            | PreparedEffectScope::WorkspaceMutation
            | PreparedEffectScope::Process => None,
        }
    }

    pub(crate) fn network_mode(&self) -> PermissionMode {
        self.network
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalToolExecutionRequest {
    schema_version: String,
    #[serde(rename = "type")]
    request_type: String,
    request_id: String,
    session_id: String,
    run_id: String,
    extension_generation_ref: String,
    kernel_catalog_snapshot_ref: String,
    tool_binding_ref: String,
    pub(crate) call_id: String,
    pub(crate) attempt_id: String,
    tool_name: String,
    input: Value,
    workspace_bindings: Vec<String>,
    #[serde(default)]
    plan_authorities: Vec<Value>,
    non_workspace_authority: Option<NonWorkspaceAuthority>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalToolPreparationRequest {
    pub(crate) requests: Vec<LocalToolExecutionRequest>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PrepareToolCatalogRequest {
    session_id: String,
    run_id: String,
    extension_generation_ref: String,
}

impl PrepareToolCatalogRequest {
    pub(crate) fn new(
        session_id: impl Into<String>,
        run_id: impl Into<String>,
        extension_generation_ref: impl Into<String>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            run_id: run_id.into(),
            extension_generation_ref: extension_generation_ref.into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReleaseToolCatalogRequest {
    session_id: String,
    run_id: String,
    kernel_catalog_snapshot_ref: String,
}

impl ReleaseToolCatalogRequest {
    pub(crate) fn new(
        session_id: impl Into<String>,
        run_id: impl Into<String>,
        kernel_catalog_snapshot_ref: impl Into<String>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            run_id: run_id.into(),
            kernel_catalog_snapshot_ref: kernel_catalog_snapshot_ref.into(),
        }
    }

    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(crate) fn run_id(&self) -> &str {
        &self.run_id
    }

    pub(crate) fn kernel_catalog_snapshot_ref(&self) -> &str {
        &self.kernel_catalog_snapshot_ref
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NonWorkspaceAuthority {
    authority_id: String,
    decision: String,
}

#[derive(Clone)]
pub(crate) struct LocalAgentKernel {
    output_root: PathBuf,
    clock: Arc<KernelClock>,
    measurements: Arc<Mutex<HashMap<String, Value>>>,
    #[cfg(feature = "debug-control")]
    debug: Arc<debug_operations::DebugOperations>,
    records: LocalToolRecordStore,
    journal: LocalAgentJournal,
    resolver: Arc<dyn WorkspaceResolverPort>,
    generations: Arc<Mutex<KernelGenerationState>>,
    active: Arc<Mutex<HashMap<String, ActiveCall>>>,
    file_mutations: Arc<FileMutationLocks>,
    prepared_file_calls: Arc<Mutex<HashMap<String, PreparedFileCall>>>,
    pub(crate) jobs: crate::managed_processes::Jobs,
    pub(crate) desktop: Arc<crate::desktop_tools::DesktopHost>,
    #[cfg(test)]
    _fixture_output: Option<Arc<tempfile::TempDir>>,
}

struct KernelClock {
    origin: Instant,
    domain: String,
}

#[derive(Clone)]
pub(crate) struct PreparedKernelGeneration {
    generation: Arc<KernelGeneration>,
}

impl PreparedKernelGeneration {
    pub(crate) fn catalog(&self) -> &ToolCatalogSnapshot {
        &self.generation.catalog
    }
}

struct KernelGeneration {
    catalog: Arc<ToolCatalogSnapshot>,
    executor_config: KernelExecutorConfig,
    permissions: LocalAgentPermissionPolicy,
}

#[derive(Clone, Eq, PartialEq, Hash)]
struct RunCatalogKey {
    session_id: String,
    run_id: String,
    snapshot_ref: String,
}

struct KernelGenerationState {
    run_bindings: HashMap<RunCatalogKey, Arc<KernelGeneration>>,
    released_run_bindings: HashMap<RunCatalogKey, ReleasedRunBinding>,
    // Values record whether Session had begun finishing before this Host opened.
    previous_owner_bindings: HashMap<RunCatalogKey, bool>,
    run_containers: HashMap<(String, String), Arc<crate::container_tools::Containers>>,
}

struct ReleasedRunBinding {
    retirement: Option<CatalogRetirement>,
    recovered_after_restart: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ActivePhase {
    #[default]
    Prepared,
    Executing,
}

#[derive(Clone)]
struct ActiveCall {
    request: LocalToolExecutionRequest,
    control: AttemptControl,
}

#[derive(Default)]
struct AttemptCompletion {
    phase: ActivePhase,
    cancel_phase: Option<ActivePhase>,
    outcome_claimed: bool,
    complete: bool,
}

#[derive(Clone, Default)]
struct AttemptControl {
    cancellation: KernelCancellationToken,
    completion: Arc<(Mutex<AttemptCompletion>, Condvar)>,
}

impl AttemptControl {
    fn cancellation(&self) -> KernelCancellationToken {
        self.cancellation.clone()
    }

    fn start_execution(&self) -> bool {
        let (state, _) = self.completion.as_ref();
        let mut state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.cancel_phase.is_some() || state.outcome_claimed || state.complete {
            return false;
        }
        state.phase = ActivePhase::Executing;
        true
    }

    fn request_cancel(&self) {
        let (state, _) = self.completion.as_ref();
        let mut state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.outcome_claimed || state.complete {
            return;
        }
        let phase = state.phase;
        state.cancel_phase.get_or_insert(phase);
        self.cancellation.cancel();
    }

    fn claim_outcome(&self) -> Option<ActivePhase> {
        let (state, _) = self.completion.as_ref();
        let mut state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.outcome_claimed = true;
        state.cancel_phase
    }

    fn finish(&self) {
        let (state, complete) = self.completion.as_ref();
        let mut state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.complete = true;
        complete.notify_all();
    }

    fn completed_before_execution(&self) -> bool {
        let (state, _) = self.completion.as_ref();
        let state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.complete && state.phase == ActivePhase::Prepared
    }

    fn wait_complete(&self, timeout: Duration) -> bool {
        let (state, complete) = self.completion.as_ref();
        let state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.complete {
            return true;
        }
        let (state, _) = complete
            .wait_timeout_while(state, timeout, |state| !state.complete)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.complete
    }
}

impl LocalAgentKernel {
    pub(crate) fn open(
        record_path: &Path,
        journal: LocalAgentJournal,
        resolver: Arc<dyn WorkspaceResolverPort>,
    ) -> Result<Self, LocalAgentKernelError> {
        // The Host already owns the exclusive root lease. The previous Kernel's
        // physical catalog instances cannot still own this root. Preserve the exact
        // archived identities for finishing only; never reconstruct a tool executor.
        let previous_owner_bindings = journal
            .unfinished_catalogs()
            .map_err(|error| LocalAgentKernelError::new(error.code, error.message))?
            .into_iter()
            .map(|(session_id, run_id, snapshot_ref, was_finishing)| {
                (
                    RunCatalogKey {
                        session_id,
                        run_id,
                        snapshot_ref,
                    },
                    was_finishing,
                )
            })
            .collect();
        Ok(Self {
            records: LocalToolRecordStore::open(record_path)?,
            output_root: record_path.with_extension("outputs"),
            clock: Arc::new(KernelClock {
                origin: Instant::now(),
                domain: random_id("kernel-clock")?,
            }),
            measurements: Arc::default(),
            #[cfg(feature = "debug-control")]
            debug: Arc::default(),
            journal,
            resolver,
            generations: Arc::new(Mutex::new(KernelGenerationState {
                run_bindings: HashMap::new(),
                released_run_bindings: HashMap::new(),
                previous_owner_bindings,
                run_containers: HashMap::new(),
            })),
            active: Arc::new(Mutex::new(HashMap::new())),
            file_mutations: Arc::default(),
            prepared_file_calls: Arc::default(),
            jobs: Default::default(),
            desktop: Arc::new(crate::desktop_tools::DesktopHost::unbound()),
            #[cfg(test)]
            _fixture_output: None,
        })
    }

    pub(crate) fn read_record(
        &self,
        call_id: &str,
    ) -> Result<Option<Value>, LocalAgentKernelError> {
        validate_id("callId", call_id)?;
        self.records.read(call_id)
    }

    /// Project just the evidence needed for discovery; never deserialize file/terminal bodies into a catalog.
    pub(crate) fn skill_read_focus(
        &self,
        session: &str,
        calls: &[String],
        bindings: &[(String, PathBuf)],
    ) -> Result<Vec<PathBuf>, LocalAgentKernelError> {
        let db = self.records.connection.lock().map_err(|_| {
            LocalAgentKernelError::new(
                "tool_record_lock_failed",
                "Cannot read verified Skill scope",
            )
        })?;
        let failure = |e: rusqlite::Error| {
            LocalAgentKernelError::new("tool_record_read_failed", e.to_string())
        };
        let mut query = db.prepare(
            "SELECT workspace_id, json_extract(record_json, '$.output.verifiedProjectPath'),
                    coalesce(json_type(record_json, '$.output.entries')='array',0)
             FROM tool_records WHERE session_id=?1 AND call_id=?2 AND outcome='completed'
               AND tool_name='fs.read' AND json_extract(record_json, '$.preparedEffect.origin')='coreBuiltin'
               AND workspace_id IS NOT NULL AND json_type(record_json, '$.output.verifiedProjectPath')='text'
             ORDER BY completed_at DESC, rowid DESC LIMIT 1"
        ).map_err(failure)?;
        let mut focus = Vec::new();
        for call in calls {
            validate_id("callId", call)?;
            let row = query
                .query_row(params![session, call], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                })
                .optional()
                .map_err(failure)?;
            let Some((id, relative, directory)) = row else {
                continue;
            };
            if !achbit_kernel_abi::valid_logical_path(&relative) {
                continue;
            }
            let Some((_, root)) = bindings.iter().find(|(bound, _)| bound == &id) else {
                continue;
            };
            let path = if relative == "." {
                root.clone()
            } else {
                root.join(relative)
            };
            let dir = if directory {
                path.as_path()
            } else if let Some(dir) = path.parent() {
                dir
            } else {
                continue;
            };
            if !focus.iter().any(|p| p == dir) {
                focus.push(dir.to_owned());
            }
        }
        Ok(focus)
    }

    pub(crate) fn activity_changed(&self) -> Arc<tokio::sync::Notify> {
        self.jobs.activity_changed()
    }

    pub(crate) fn has_active_work(&self) -> Result<bool, LocalAgentKernelError> {
        if !self.lock_active()?.is_empty()
            || self.jobs.has_active_work().map_err(|error| {
                LocalAgentKernelError::new("managed_process_state_failed", error)
            })?
        {
            return Ok(true);
        }
        #[cfg(feature = "debug-control")]
        if self.has_active_debug_operations()? {
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn session_output_directory(&self, session_id: &str) -> PathBuf {
        self.output_root.join(output_directory_key(session_id))
    }

    fn bound_generation(
        &self,
        request: &LocalToolExecutionRequest,
    ) -> Result<Arc<KernelGeneration>, LocalAgentKernelError> {
        let key = RunCatalogKey {
            session_id: request.session_id.clone(),
            run_id: request.run_id.clone(),
            snapshot_ref: request.kernel_catalog_snapshot_ref.clone(),
        };
        let state = self.lock_generations()?;
        let generation = state.run_bindings.get(&key).ok_or_else(|| {
            LocalAgentKernelError::new(
                "tool_catalog_run_binding_missing",
                "The current run has no immutable Kernel catalog.",
            )
        })?;
        if generation.catalog.extension_generation_ref() != request.extension_generation_ref
            || generation.catalog.snapshot_ref() != request.kernel_catalog_snapshot_ref
        {
            return Err(LocalAgentKernelError::new(
                "tool_catalog_execution_identity_conflict",
                "Tool request generation or catalog identity does not match the current run lease.",
            ));
        }
        Ok(Arc::clone(generation))
    }

    fn lock_active(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<String, ActiveCall>>, LocalAgentKernelError> {
        self.active.lock().map_err(|_| {
            LocalAgentKernelError::new(
                "tool_runtime_lock_failed",
                "Kernel tool runtime lock poisoned.",
            )
        })
    }

    fn lock_generations(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, KernelGenerationState>, LocalAgentKernelError> {
        self.generations.lock().map_err(|_| {
            LocalAgentKernelError::new(
                "tool_catalog_generation_lock_failed",
                "Kernel catalog generation lock poisoned.",
            )
        })
    }
}

enum Admission {
    ApprovalRequired,
    Allowed(Value),
    Denied { authority: Value, error: Value },
}

impl Admission {
    fn denied(code: &str, message: &str) -> Self {
        Self::Denied {
            authority: json!({
                "decision": "deny",
                "source": "kernel",
                "reason": message,
            }),
            error: json!({ "code": code, "message": message }),
        }
    }
}

#[derive(Clone)]
struct WorkspacePolicy {
    id: String,
    root: PathBuf,
    access: WorkspaceAccess,
}

#[derive(Clone)]
struct PreparedEffect {
    permissions: LocalAgentPermissionPolicy,
    generation: Arc<KernelGeneration>,
    binding: PreparedCatalogBinding,
    // A managed start retains the plugin call identity while admitting the actual executor.
    source_binding: Option<PreparedCatalogBinding>,
    scope: PreparedEffectScope,
    workspace_id: Option<String>,
    operation: String,
    logical_targets: Vec<String>,
    private_resolved_targets: Vec<String>,
    canonical_invocation: Value,
    input: PreparedToolInput,
    workspace_root: Option<String>,
    workspace_access: Option<WorkspaceAccess>,
    workspace_policy: Option<WorkspacePolicy>,
    delete_target_kind: Option<String>,
    process_workspace_mode: Option<String>,
    process_execution_scope: Option<String>,
    file_requests: RequestedFiles,
    file_access: FileAccessScope,
    file_authority_required: bool,
    git_write_requested: bool,
    network_request: Option<String>,
    network_authority: Option<Value>,
}

impl PreparedEffect {
    fn review_policy(&self) -> (&'static str, &'static str) {
        let shell_mode = match self.permissions.shell {
            ShellApprovalMode::Ask => "ask",
            ShellApprovalMode::Review => "review",
            ShellApprovalMode::Allow => "allow",
        };
        if is_shell_tool(&self.operation) || self.is_host_process() {
            ("shell", shell_mode)
        } else if matches!(self.input, PreparedToolInput::Container { .. }) {
            ("container", shell_mode)
        } else if self.file_authority_required {
            ("files", shell_mode)
        } else {
            let (subject, mode) = if self.scope == PreparedEffectScope::Network {
                ("network", self.permissions.network)
            } else {
                ("external", self.permissions.external)
            };
            (
                subject,
                match mode {
                    PermissionMode::Ask => "ask",
                    PermissionMode::Review => "review",
                    PermissionMode::Allow => "allow",
                    PermissionMode::Deny => "deny",
                },
            )
        }
    }

    fn agent_can_review(&self) -> bool {
        self.file_requests.git_metadata_write.is_empty()
            && self.review_policy().1 == "review"
            && self.command_rule().is_none_or(|rule| rule == "allow")
    }

    fn is_host_process(&self) -> bool {
        self.process_execution_scope.as_deref() == Some("host")
            || (self.binding.is_browser_service()
                && self.canonical_invocation["arguments"]["action"] == "start")
    }

    fn projection(&self, request: &LocalToolExecutionRequest) -> Value {
        let binding = self.source_binding.as_ref().unwrap_or(&self.binding);
        let mut projection = json!({
            "callId": request.call_id,
            "attemptId": request.attempt_id,
            "sessionId": request.session_id,
            "runId": request.run_id,
            "extensionGenerationRef": binding.extension_generation_ref(),
            "kernelCatalogSnapshotRef": binding.snapshot_ref(),
            "toolBindingRef": binding.binding_ref(),
            "contributionRef": binding.contribution_ref(),
            "providerRef": binding.provider_ref(),
            "origin": binding.origin(),
            "toolName": request.tool_name,
            "operation": self.operation,
            "logicalTargets": self.logical_targets,
            "canonicalInvocation": self.canonical_invocation,
        });
        if let Some(workspace_id) = self.workspace_id.as_deref() {
            projection["workspaceId"] = json!(workspace_id);
        }
        if let Some(plugin_instance_ref) = binding.plugin_instance_ref() {
            projection["pluginInstanceRef"] = json!(plugin_instance_ref);
        }
        if let Some(workspace_mode) = self.process_workspace_mode.as_deref() {
            projection["processWorkspaceMode"] = json!(workspace_mode);
        }
        if let Some(execution_scope) = self.process_execution_scope.as_deref() {
            projection["processExecutionScope"] = json!(execution_scope);
        }
        projection
    }

    fn preview(&self, tool_name: &str) -> Value {
        let mut preview = json!({
            "summary": effect_summary(tool_name, &self.logical_targets, &self.canonical_invocation["arguments"]),
            "effects": process_effect_names(self),
            "logicalTargets": self.logical_targets,
            "operation": {
                "toolName": self.operation,
                "arguments": self.canonical_invocation["arguments"],
            },
        });
        if let Some(root) = &self.workspace_root {
            preview["operation"]["workspaceRoot"] = json!(root);
        }
        if let Some(scope) = &self.process_execution_scope {
            preview["operation"]["executionScope"] = json!(scope);
        }
        if self.binding.is_browser_page() {
            preview["authorizationScope"] = json!("sessionBrowser");
        }
        if self.is_host_process() {
            let reason = self.canonical_invocation["arguments"]["requestHostPermission"]
                .as_str()
                .map(|reason| format!("\n{reason}"))
                .unwrap_or_default();
            preview["summary"] = json!(format!(
                "With host user permissions: {}{reason}",
                effect_summary(
                    tool_name,
                    &self.logical_targets,
                    &self.canonical_invocation["arguments"]
                )
            ));
        }
        // Preview and every grant consumer share this exact canonical binding.
        if let Some(context) = self.authorization_context() {
            preview["authorizationContext"] = context;
        }
        if is_shell_tool(&self.operation) {
            preview["authorizationScope"] = json!(if self.is_host_process() {
                "runHostShell"
            } else {
                "runCommand"
            });
            preview["authorizationScopes"] = if self.command_rule() == Some("ask") {
                json!([])
            } else if self.is_host_process() {
                json!([
                    "runCommand",
                    "sessionCommand",
                    "runHostShell",
                    "sessionHostShell"
                ])
            } else {
                json!(["runCommand", "sessionCommand"])
            };
        }
        if self.scope == PreparedEffectScope::Network
            || self.network_request.is_some() && !self.is_host_process()
        {
            preview["authorizationScope"] = json!("runNetwork");
            preview["authorizationScopes"] = json!(["runNetwork", "sessionNetwork"]);
            if let Some(reason) = &self.network_request {
                preview["summary"] = json!(format!(
                    "{}\nNetwork: {reason}",
                    preview["summary"].as_str().unwrap_or_default()
                ));
            }
        }
        if self.command_rule() == Some("ask") {
            preview["authorizationScopes"] = json!([]);
        }
        if let PreparedToolInput::Container { input, target } = &self.input {
            preview["summary"] = json!(format!(
                "{}\n{}",
                serde_json::to_string_pretty(input).expect("container input"),
                serde_json::to_string_pretty(target).expect("container target")
            ));
            if input.action == "exec" {
                preview["authorizationScope"] = json!("runContainer");
                preview["authorizationScopes"] = json!(["runContainer", "sessionContainer"]);
            }
        }
        if !self.file_requests.is_empty() {
            preview["authorizationScope"] = json!("runFiles");
            preview["fileAccess"] = self.file_requests.display();
            if !self.file_requests.git_metadata_write.is_empty() {
                // No default reusable scope for a single-call tag directory.
                preview
                    .as_object_mut()
                    .unwrap()
                    .remove("authorizationScope");
                preview["summary"] = json!(format!(
                    "{}\nGit metadata (this call only): {}\nNetwork: {}",
                    preview["summary"].as_str().unwrap_or_default(),
                    self.file_requests.git_metadata_write.join(", "),
                    if self.file_access.network_access {
                        "separately authorized"
                    } else {
                        "offline"
                    }
                ));
            }
            if let Some(reason) = &self.file_requests.reason {
                preview["summary"] = json!(format!(
                    "{}\n{reason}",
                    preview["summary"].as_str().unwrap_or_default()
                ));
            }
            preview["authorizationScopes"] = if self.git_write_requested || self.is_host_process() {
                json!([])
            } else {
                json!(["runFiles", "sessionFiles"])
            };
        }
        preview
    }

    fn command_authorization_context(&self) -> Option<Value> {
        if !is_shell_tool(&self.operation) {
            return None;
        }
        let args = &self.canonical_invocation["arguments"];
        let mut context = json!({
            "workspaceId":self.workspace_id, "workspaceRoot":self.workspace_root,
            "environment": {"shell":self.generation.executor_config.shell_program,
                "wsl":self.generation.executor_config.wsl, "executionPath":self.generation.executor_config.execution_path,
                "executionScope":self.process_execution_scope,
                "networkAccess":self.is_host_process() || self.file_access.network_access},
            "toolName":self.operation, "command":args["command"], "cwd":self.workspace_root,
            "terminal":args["terminal"], "workspaceMode":self.process_workspace_mode,
        });
        if let Some(backend) = &self.generation.executor_config.sandbox_backend {
            context["environment"]["sandboxBackend"] = json!(backend);
        }
        if !self.permissions.constraints.allow_host_execution
            || !self.permissions.constraints.allow_external_tools
        {
            context["environment"]["policyConstraints"] = json!(self.permissions.constraints);
        }
        Some(context)
    }

    fn command_rule(&self) -> Option<&str> {
        if !is_shell_tool(&self.operation) {
            return None;
        }
        let context = self.authorization_context()?;
        self.permissions
            .command_rules
            .iter()
            .filter(|rule| rule.context == context)
            .max_by_key(|rule| match rule.decision.as_str() {
                "deny" => 3,
                "ask" => 2,
                _ => 1,
            })
            .map(|rule| rule.decision.as_str())
    }

    fn host_shell_authorization_context(&self) -> Option<Value> {
        if !is_shell_tool(&self.operation)
            || self.process_execution_scope.as_deref() != Some("host")
        {
            return None;
        }
        let mut context = self.command_authorization_context()?;
        for key in ["command", "cwd", "terminal", "workspaceMode", "toolName"] {
            context.as_object_mut().expect("shell context").remove(key);
        }
        Some(context)
    }
}

#[derive(Clone)]
struct LocalToolRecordStore {
    connection: Arc<Mutex<Connection>>,
    #[cfg(any(windows, test))]
    incarnation: String,
}

impl LocalToolRecordStore {
    fn open(path: &Path) -> Result<Self, LocalAgentKernelError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                LocalAgentKernelError::new(
                    "tool_record_directory_failed",
                    format!("Could not create the ToolRecord store directory: {error}"),
                )
            })?;
        }
        let existed = path.exists();
        let connection = Connection::open(path).map_err(|error| {
            LocalAgentKernelError::new(
                "tool_record_store_open_failed",
                format!("Could not open the ToolRecord store: {error}"),
            )
        })?;
        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| {
                LocalAgentKernelError::new("tool_record_store_pragma_failed", error.to_string())
            })?;
        connection
            .execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")
            .map_err(|error| {
                LocalAgentKernelError::new("tool_record_store_pragma_failed", error.to_string())
            })?;
        let version: u32 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| {
                LocalAgentKernelError::new("tool_record_store_version_failed", error.to_string())
            })?;
        match version {
            0 if !existed || sqlite_is_empty(&connection)? => {
                connection
                    .execute_batch(TOOL_RECORD_SCHEMA)
                    .map_err(|error| {
                        LocalAgentKernelError::new(
                            "tool_record_schema_failed",
                            format!("Could not create the ToolRecord schema: {error}"),
                        )
                    })?;
                verify_tool_record_store(&connection)?;
                verify_tool_record_store_version(&connection)?;
            }
            TOOL_RECORD_STORE_VERSION => {
                verify_tool_record_store(&connection)?;
                verify_tool_record_store_version(&connection)?;
            }
            other => {
                let message = format!(
                    "Unsupported ToolRecord schema {other}. Expected {TOOL_RECORD_STORE_VERSION}."
                );
                return Err(LocalAgentKernelError::new(
                    "tool_record_store_version_unsupported",
                    message,
                ));
            }
        }
        Self::initialize_cleanup_evidence(&connection)?;
        #[cfg(any(windows, test))]
        windows_owner::initialize(&connection)?;
        #[cfg(feature = "debug-control")]
        debug_operations::initialize_store(&connection)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            #[cfg(any(windows, test))]
            incarnation: random_id("owner")?,
        })
    }

    fn read(&self, call_id: &str) -> Result<Option<Value>, LocalAgentKernelError> {
        let connection = self.connection.lock().map_err(|_| {
            LocalAgentKernelError::new("tool_record_lock_failed", "ToolRecord store lock poisoned.")
        })?;
        let encoded = connection
            .query_row(
                "SELECT record_json FROM tool_records
                 WHERE call_id=?1 ORDER BY completed_at DESC, rowid DESC LIMIT 1",
                params![call_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| {
                LocalAgentKernelError::new("tool_record_read_failed", error.to_string())
            })?;
        encoded
            .map(|encoded| {
                serde_json::from_str(&encoded).map_err(|error| {
                    LocalAgentKernelError::new(
                        "tool_record_corrupt",
                        format!("Invalid ToolRecord JSON: {error}"),
                    )
                })
            })
            .transpose()
    }

    fn insert(&self, record: &Value) -> Result<(), LocalAgentKernelError> {
        let prepared = record
            .get("preparedEffect")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                LocalAgentKernelError::new(
                    "tool_record_invalid",
                    "Missing PreparedEffect in ToolRecord.",
                )
            })?;
        let encoded = serde_json::to_string(record).map_err(|error| {
            LocalAgentKernelError::new("tool_record_encode_failed", error.to_string())
        })?;
        self.connection
            .lock()
            .map_err(|_| {
                LocalAgentKernelError::new(
                    "tool_record_lock_failed",
                    "ToolRecord store lock poisoned.",
                )
            })?
            .execute(
                "INSERT INTO tool_records(
                     record_id, session_id, run_id, call_id, attempt_id, tool_name,
                     workspace_id, operation, logical_targets_json, authority_id,
                     outcome, record_json, started_at, completed_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    required_record_string(record, "recordId")?,
                    required_record_string(record, "sessionId")?,
                    required_record_string(record, "runId")?,
                    required_record_string(record, "callId")?,
                    required_record_string(record, "attemptId")?,
                    required_record_string(record, "toolName")?,
                    prepared.get("workspaceId").and_then(Value::as_str),
                    prepared.get("operation").and_then(Value::as_str),
                    serde_json::to_string(
                        prepared
                            .get("logicalTargets")
                            .unwrap_or(&Value::Array(Vec::new()))
                    )
                    .map_err(|error| LocalAgentKernelError::new(
                        "tool_record_encode_failed",
                        error.to_string(),
                    ))?,
                    record
                        .pointer("/authority/authorityId")
                        .and_then(Value::as_str),
                    required_record_string(record, "outcome")?,
                    encoded,
                    required_record_string(record, "startedAt")?,
                    required_record_string(record, "completedAt")?,
                ],
            )
            .map_err(|error| {
                LocalAgentKernelError::new("tool_record_append_failed", error.to_string())
            })?;
        Ok(())
    }
}

fn validate_request(request: &LocalToolExecutionRequest) -> Result<(), LocalAgentKernelError> {
    if request.schema_version != KERNEL_REQUEST_VERSION || request.request_type != "tool.execute" {
        return Err(LocalAgentKernelError::new(
            "kernel_request_version_invalid",
            "Invalid Kernel request protocol version or type.",
        ));
    }
    for (field, value) in [
        ("requestId", request.request_id.as_str()),
        ("sessionId", request.session_id.as_str()),
        ("runId", request.run_id.as_str()),
        (
            "extensionGenerationRef",
            request.extension_generation_ref.as_str(),
        ),
        (
            "kernelCatalogSnapshotRef",
            request.kernel_catalog_snapshot_ref.as_str(),
        ),
        ("toolBindingRef", request.tool_binding_ref.as_str()),
        ("callId", request.call_id.as_str()),
        ("attemptId", request.attempt_id.as_str()),
        ("toolName", request.tool_name.as_str()),
    ] {
        validate_id(field, value)?;
    }
    if !request.input.is_object() {
        return Err(LocalAgentKernelError::new(
            "tool_input_invalid",
            "Tool input must be a JSON object.",
        ));
    }
    let mut seen = HashSet::new();
    for workspace_id in &request.workspace_bindings {
        validate_id("workspaceId", workspace_id)?;
        if !seen.insert(workspace_id) {
            return Err(LocalAgentKernelError::new(
                "session_workspace_snapshot_invalid",
                "Duplicate workspaceBindings.",
            ));
        }
    }
    Ok(())
}

fn validate_id(field: &str, value: &str) -> Result<(), LocalAgentKernelError> {
    if !achbit_kernel_abi::valid_session_identity(value)
        || (field == "toolName" && value.len() > 128)
    {
        return Err(LocalAgentKernelError::new(
            "kernel_request_identity_invalid",
            format!("Invalid identifier for {field}."),
        ));
    }
    Ok(())
}

fn take_workspace_id(input: &mut Value) -> Result<String, LocalAgentKernelError> {
    let object = input.as_object_mut().ok_or_else(|| {
        LocalAgentKernelError::input(
            "$",
            "type",
            "Tool input must be an object.",
            Some(json!("object")),
        )
    })?;
    let value = object.remove("workspaceId").ok_or_else(|| {
        LocalAgentKernelError::input(
            "$.workspaceId",
            "required",
            "Workspace tools require an explicit workspaceId.",
            Some(json!("string")),
        )
    })?;
    let workspace_id = value.as_str().ok_or_else(|| {
        LocalAgentKernelError::input(
            "$.workspaceId",
            "type",
            "workspaceId must be a string.",
            Some(json!("string")),
        )
    })?;
    validate_id("workspaceId", workspace_id)?;
    Ok(workspace_id.to_string())
}

fn random_id(prefix: &str) -> Result<String, LocalAgentKernelError> {
    let mut entropy = [0u8; 16];
    getrandom::fill(&mut entropy).map_err(|_| {
        LocalAgentKernelError::new(
            "local_agent_entropy_failed",
            "Could not generate a local record ID.",
        )
    })?;
    let mut value = format!("{prefix}:");
    for byte in entropy {
        use std::fmt::Write as _;
        write!(&mut value, "{byte:02x}").expect("writing to String cannot fail");
    }
    Ok(value)
}

fn is_shell_tool(name: &str) -> bool {
    matches!(name, "bash" | "powershell")
}

fn is_confirmed_workspace_shell_cancellation(
    prepared: &PreparedEffect,
    result: &KernelToolExecutionResult,
) -> bool {
    // The Linux workspace executor returns this result only after process
    // reaping, output archival and temporary-directory cleanup have succeeded.
    // Other executors and cleanup errors retain the indeterminate outcome.
    cfg!(target_os = "linux")
        && prepared.source_binding.is_none()
        && matches!(
            &prepared.input,
            PreparedToolInput::Builtin(
                KernelCanonicalInvocation::ProcessShell {
                    execution_scope: KernelExecutionScope::Workspace,
                    ..
                } | KernelCanonicalInvocation::ProcessPowerShell {
                    execution_scope: KernelExecutionScope::Workspace,
                    ..
                }
            )
        )
        && result.outcome == KernelToolExecutionOutcome::Failed
        && result
            .error
            .as_ref()
            .is_some_and(|error| error.code == "tool_execution_cancelled")
}

#[cfg(test)]
mod attempt_control_tests;

/// Storage names are portable; logical content hashes retain their original format.
pub(crate) fn output_directory_key(identity: &str) -> String {
    achbit_kernel_tools::hash_bytes(identity.as_bytes()).replace(':', "-")
}

#[cfg(all(test, unix))]
mod container_lifecycle_tests;

#[cfg(test)]
mod output_directory_tests;
