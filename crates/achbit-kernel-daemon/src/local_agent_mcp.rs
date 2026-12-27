//! Run-scoped tools and views. Shared instances stop when their last view is released.

mod client;
mod discovery;
mod frame;
mod sources;
mod transport;
mod worker;

use crate::local_agent_cli::CliClient;
use achbit_kernel_runtime::executors::KernelToolExecutionContext;
use client::McpClient;
use discovery::{append_tools, discover_tools, DiscoveredTools};
use serde::Deserialize;
use serde_json::{json, Value};
#[cfg(any(target_os = "macos", windows, test))]
pub(crate) use sources::quoted_path_arg;
use sources::validate_server;
pub(crate) use sources::{
    available_server_sources, change_server, legacy_mcp_plugin_uri, mcp_plugin_uri, McpServerSource,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

const MAX_MCP_TOOLS: usize = 256;

#[derive(Debug, Clone)]
pub(crate) struct McpPluginDescriptor {
    pub(crate) uri: String,
    pub(crate) name: String,
    pub(crate) short_description: String,
    pub(crate) activation_media_types: Vec<String>,
    pub(crate) implementation: Value,
    pub(crate) content: Arc<[u8]>,
    pub(crate) provider_ref: String,
    pub(crate) capability_refs: Vec<String>,
    pub(crate) capability_summary: String,
    pub(crate) tool_prompt_provider: Option<Value>,
    pub(crate) enabled: bool,
    pub(crate) error: Option<McpRuntimeError>,
    pub(crate) management: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum McpToolEffectScope {
    WorkspaceRead,
    Network,
    External,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum McpToolBindingRequirement {
    None,
    WorkspacePath { argument: String },
}

#[derive(Debug, Clone)]
pub(crate) struct McpRuntimeError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl McpRuntimeError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct McpTool {
    pub(crate) public_name: String,
    pub(crate) previous_catalog_name: Option<String>,
    pub(crate) remote_name: String,
    pub(crate) description: String,
    pub(crate) input_schema: Value,
    pub(crate) target: String,
    pub(crate) plugin_uri: String,
    pub(crate) plugin_instance_ref: String,
    pub(crate) provider_ref: String,
    pub(crate) contribution_ref: String,
    pub(crate) effect_scope: McpToolEffectScope,
    pub(crate) binding_requirement: McpToolBindingRequirement,
    instance: Arc<ToolInstance>,
}

#[derive(Debug)]
pub(crate) struct McpToolCallResult {
    pub(crate) output: Value,
    pub(crate) failure: Option<McpToolCallFailure>,
}

#[derive(Debug)]
pub(crate) struct McpToolCallFailure {
    pub(crate) code: String,
    pub(crate) message: String,
}

impl McpTool {
    pub(crate) fn uses_cli(&self) -> bool {
        matches!(self.instance.client, ToolClient::Cli(_))
    }

    pub(crate) fn call(
        &self,
        mut input: Value,
        context: &KernelToolExecutionContext,
        cleanup: &mut Option<crate::local_agent_cli::StopFailure>,
    ) -> Result<McpToolCallResult, McpRuntimeError> {
        if self.plugin_uri == "plugin://chrome-devtools@builtin" && self.remote_name == "new_page" {
            if let Some(arguments) = input.as_object_mut() {
                arguments.entry("background").or_insert(json!(true));
            }
        }
        let mut metadata = match &self.binding_requirement {
            McpToolBindingRequirement::None => None,
            McpToolBindingRequirement::WorkspacePath { .. } => {
                let workspace_id = context.workspace_id.as_deref().ok_or_else(|| {
                    McpRuntimeError::new(
                        "mcp_workspace_binding_missing",
                        "First-party workspace tool lacks a prepared workspace identity.",
                    )
                })?;
                Some(json!({
                    "achbit": {
                        "workspaceId": workspace_id,
                        "resolvedWorkspaceTargets": context.private_resolved_targets,
                    }
                }))
            }
        };
        if self.plugin_uri == "plugin://github@first-party" || self.instance.paper_cache.is_some() {
            let dirs = achbit_host_connection::UserDirectories::resolve()
                .map_err(|e| McpRuntimeError::new("plugin_directory_unavailable", e.to_string()))?;
            let private = metadata.get_or_insert_with(|| json!({}));
            if let Some(cache) = &self.instance.paper_cache {
                private["achbit"]["arxivPaperCache"] = json!(cache.path());
                private["achbit"]["arxivRateDirectory"] = json!(dirs.cache_dir.join("arxiv"));
            } else {
                private["achbit"]["githubAccountFile"] = json!(
                    achbit_first_party_tools::github_account::binding_path(&dirs.config_dir)
                );
            }
        }
        let mut result = match &self.instance.client {
            ToolClient::Mcp(client) => {
                client.call_tool(&self.remote_name, input, metadata, &context.cancellation)
            }
            ToolClient::Cli(client) => {
                client.call(&self.remote_name, input, metadata, context, cleanup)
            }
        }?;
        if self.plugin_uri == "plugin://chrome-devtools@builtin" {
            if let Some(content) = result.output["content"].as_array_mut() {
                for block in content {
                    if block["type"] == "image" {
                        block["_meta"]["achbit"]["purpose"] = json!("observation");
                    }
                }
            }
        }
        Ok(result)
    }

    pub(crate) fn logical_targets(&self, input: &Value) -> Result<Vec<String>, McpRuntimeError> {
        if self.plugin_uri == "plugin://github@first-party"
            && self.effect_scope == McpToolEffectScope::External
        {
            // Show the actual destination and reviewed revision, not only api.github.com.
            let fields = [
                "account",
                "repository",
                "number",
                "state",
                "event",
                "head",
                "base",
                "headSha",
                "method",
                "allowBranchDeletion",
                "draft",
                "title",
            ];
            return Ok(fields
                .into_iter()
                .filter_map(|key| input.get(key).map(|v| format!("{key}={v}")))
                .collect());
        }
        if self.plugin_uri == "plugin://arxiv@first-party"
            && self.remote_name == "read"
            && input["view"] == "fullText"
        {
            return Ok(vec!["https://arxiv.org".to_owned()]);
        }
        match &self.binding_requirement {
            McpToolBindingRequirement::None => Ok(Vec::new()),
            McpToolBindingRequirement::WorkspacePath { argument } => {
                let target = input
                    .get(argument)
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        McpRuntimeError::new(
                            "mcp_workspace_target_invalid",
                            format!("Workspace tool requires logical path field {argument}."),
                        )
                    })?;
                Ok(vec![target.to_string()])
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteToolDefinition {
    name: String,
    description: Option<String>,
    #[serde(default = "default_input_schema")]
    input_schema: Value,
}

fn default_input_schema() -> Value {
    json!({ "type": "object" })
}

#[derive(Clone, Debug)]
enum ToolClient {
    Mcp(McpClient),
    Cli(CliClient),
}
impl ToolClient {
    fn tools_revision(&self) -> usize {
        match self {
            Self::Mcp(client) => client.tools_revision(),
            Self::Cli(_) => 0,
        }
    }

    fn shutdown(&self) -> Result<(), McpRuntimeError> {
        match self {
            Self::Mcp(client) => client.shutdown(),
            Self::Cli(_) => Ok(()),
        }
    }
}

#[derive(Clone)]
pub(crate) struct McpRuntime {
    tools: Arc<BTreeMap<(String, String), McpTool>>,
    view: Arc<McpView>,
    listed_revisions: Arc<BTreeMap<String, usize>>,
    // Frozen with the run, including before Chrome is activated in a later view.
    session_workdir: Option<PathBuf>,
}

pub(crate) fn session_workdir_for_run(
    catalog: &crate::conversation_catalog::ConversationCatalog,
    session_id: &str,
) -> Result<Option<PathBuf>, McpRuntimeError> {
    let Some(workspace) = catalog.workspaces.iter().find(|workspace| {
        workspace.session_workdir && workspace.owner_session_id.as_deref() == Some(session_id)
    }) else {
        return Ok(None);
    };
    let root = Path::new(&workspace.canonical_root)
        .canonicalize()
        .map_err(|error| {
            McpRuntimeError::new(
                "mcp_session_workdir_invalid",
                format!("Cannot resolve the private session directory: {error}"),
            )
        })?;
    if !root.is_dir() {
        return Err(McpRuntimeError::new(
            "mcp_session_workdir_invalid",
            "Private session workspace is not a directory.",
        ));
    }
    Ok(Some(root))
}

#[derive(Debug)]
struct ToolInstance {
    client: ToolClient,
    paper_cache: Option<tempfile::TempDir>,
    views: AtomicUsize,
}

#[derive(Default)]
struct McpView {
    instances: BTreeMap<String, Arc<ToolInstance>>,
    released: AtomicBool,
}

impl McpView {
    fn shutdown(&self) -> Result<(), McpRuntimeError> {
        if self.released.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let mut first_error = None;
        for instance in self.instances.values() {
            if instance.views.fetch_sub(1, Ordering::AcqRel) == 1 {
                if let Err(error) = instance.client.shutdown() {
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

impl Drop for McpView {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

impl Default for McpRuntime {
    fn default() -> Self {
        Self {
            tools: Arc::new(BTreeMap::new()),
            view: Arc::new(McpView::default()),
            listed_revisions: Arc::default(),
            session_workdir: None,
        }
    }
}

impl McpRuntime {
    fn from_parts(
        tools: BTreeMap<(String, String), McpTool>,
        instances: BTreeMap<String, Arc<ToolInstance>>,
        listed_revisions: BTreeMap<String, usize>,
        session_workdir: Option<PathBuf>,
    ) -> Self {
        for instance in instances.values() {
            instance.views.fetch_add(1, Ordering::Relaxed);
        }
        Self {
            tools: Arc::new(tools),
            view: Arc::new(McpView {
                instances,
                released: AtomicBool::new(false),
            }),
            listed_revisions: Arc::new(listed_revisions),
            session_workdir,
        }
    }

    pub(crate) fn has_catalog_changes(&self) -> bool {
        self.view.instances.iter().any(|(id, instance)| {
            self.listed_revisions.get(id).copied() != Some(instance.client.tools_revision())
        })
    }
    /// Reuse unchanged instances and prepare selected replacements; old views stay pinned.
    pub(crate) fn extend_selected_sources(
        &self,
        sources: &[McpServerSource],
        selected: &BTreeMap<String, String>,
    ) -> Result<Self, McpRuntimeError> {
        let additions = selected
            .iter()
            .filter(|(_, instance)| !self.view.instances.contains_key(*instance))
            .map(|(uri, instance)| (uri.clone(), instance.clone()))
            .collect();
        let added = Self::from_selected_sources(sources, &additions, self.session_workdir.clone())?;
        let refreshes = selected
            .iter()
            .filter_map(|(uri, id)| {
                let instance = self.view.instances.get(id)?;
                let revision = instance.client.tools_revision();
                (self.listed_revisions.get(id).copied() != Some(revision))
                    .then_some((id.clone(), (uri, instance, revision)))
            })
            .collect::<BTreeMap<_, _>>();
        let mut tools = self
            .tools
            .iter()
            .filter(|(_, tool)| selected.get(&tool.plugin_uri) == Some(&tool.plugin_instance_ref))
            .filter(|(_, tool)| !refreshes.contains_key(&tool.plugin_instance_ref))
            .map(|(name, tool)| (name.clone(), tool.clone()))
            .collect::<BTreeMap<_, _>>();
        let mut listed_revisions = self
            .listed_revisions
            .iter()
            .filter(|(id, _)| selected.values().any(|selected| selected == *id))
            .chain(added.listed_revisions.iter())
            .map(|(id, revision)| (id.clone(), *revision))
            .collect::<BTreeMap<_, _>>();
        for (id, (uri, instance, revision)) in refreshes {
            let server = sources
                .iter()
                .find(|server| server.setting.enabled && &server.descriptor.uri == uri)
                .ok_or_else(|| {
                    McpRuntimeError::new(
                        "plugin_selection_unavailable",
                        format!("Explicitly selected MCP-backed plugin unavailable: {uri}"),
                    )
                })?;
            let ToolClient::Mcp(client) = &instance.client else {
                unreachable!("CLI manifests do not emit tool list notifications");
            };
            let definitions = client.list_tools()?;
            append_tools(&mut tools, server, &id, instance, definitions)?;
            // Only acknowledge notifications observed before listing. Any notification
            // received during the request remains pending for the next boundary.
            listed_revisions.insert(id, revision);
        }
        // Additions and retained registrations have disjoint plugin URIs.
        tools.extend(
            added
                .tools
                .iter()
                .map(|(id, tool)| (id.clone(), tool.clone())),
        );
        if tools.len() > MAX_MCP_TOOLS {
            return Err(McpRuntimeError::new(
                "mcp_tool_limit_exceeded",
                format!("MCP tool count exceeds limit {MAX_MCP_TOOLS}"),
            ));
        }
        for (identity, tool) in &mut tools {
            if let Some(old) = self.tools.get(identity) {
                tool.previous_catalog_name
                    .clone_from(&old.previous_catalog_name);
            }
        }
        let instances = self
            .view
            .instances
            .iter()
            .chain(added.view.instances.iter())
            .filter(|(id, _)| selected.values().any(|selected| selected == *id))
            .map(|(id, instance)| (id.clone(), Arc::clone(instance)))
            .collect();
        Ok(Self::from_parts(
            tools,
            instances,
            listed_revisions,
            self.session_workdir.clone(),
        ))
    }

    pub(crate) fn from_selected_sources(
        sources: &[McpServerSource],
        selected_plugin_instances: &BTreeMap<String, String>,
        session_workdir: Option<PathBuf>,
    ) -> Result<Self, McpRuntimeError> {
        if selected_plugin_instances.is_empty() {
            return Ok(Self::from_parts(
                BTreeMap::new(),
                BTreeMap::new(),
                BTreeMap::new(),
                session_workdir,
            ));
        }
        let available = sources
            .iter()
            .filter(|server| server.setting.enabled)
            .map(|server| server.descriptor.uri.as_str())
            .collect::<BTreeSet<_>>();
        if let Some(missing) = selected_plugin_instances
            .keys()
            .find(|uri| !available.contains(uri.as_str()))
        {
            return Err(McpRuntimeError::new(
                "plugin_selection_unavailable",
                format!("Explicitly selected MCP-backed plugin unavailable: {missing}"),
            ));
        }
        Self::from_servers(
            sources
                .iter()
                .filter(|server| {
                    server.setting.enabled
                        && selected_plugin_instances.contains_key(&server.descriptor.uri)
                })
                .cloned()
                .collect(),
            selected_plugin_instances,
            session_workdir,
        )
    }

    fn from_servers(
        servers: Vec<McpServerSource>,
        selected_plugin_instances: &BTreeMap<String, String>,
        session_workdir: Option<PathBuf>,
    ) -> Result<Self, McpRuntimeError> {
        let mut sources_by_uri = BTreeMap::new();
        for server in servers {
            if let Some(error) = server.descriptor.error {
                return Err(error);
            }
            validate_server(&server.setting)?;
            let uri = server.descriptor.uri.clone();
            if sources_by_uri.insert(uri.clone(), server).is_some() {
                return Err(McpRuntimeError::new(
                    "mcp_server_duplicate",
                    format!("Duplicate MCP-backed plugin URI: {uri}"),
                ));
            }
        }
        let mut tools = BTreeMap::new();
        let mut instances = BTreeMap::new();
        let mut listed_revisions = BTreeMap::new();
        for (_, server) in sources_by_uri {
            let DiscoveredTools {
                client,
                definitions,
                revision,
            } = discover_tools(&server, session_workdir.as_deref())?;
            let plugin_instance_ref = selected_plugin_instances
                .get(&server.descriptor.uri)
                .expect("selected server has a plugin instance")
                .clone();
            let paper_cache = (server.descriptor.uri == "plugin://arxiv@first-party")
                .then(|| tempfile::tempdir())
                .transpose()
                .map_err(|e| McpRuntimeError::new("arxiv_cache_unavailable", e.to_string()))?;
            let instance = Arc::new(ToolInstance {
                client,
                paper_cache,
                views: AtomicUsize::new(0),
            });
            append_tools(
                &mut tools,
                &server,
                &plugin_instance_ref,
                &instance,
                definitions,
            )?;
            listed_revisions.insert(plugin_instance_ref.clone(), revision);
            instances.insert(plugin_instance_ref, instance);
        }
        Ok(Self::from_parts(
            tools,
            instances,
            listed_revisions,
            session_workdir,
        ))
    }

    pub(crate) fn tools(&self) -> impl Iterator<Item = &McpTool> {
        self.tools.values()
    }

    pub(crate) fn remember_catalog_names<'a>(
        &mut self,
        names: impl Iterator<Item = (&'a McpTool, &'a str)>,
    ) {
        let tools = Arc::make_mut(&mut self.tools);
        for (bound, name) in names {
            if let Some(tool) =
                tools.get_mut(&(bound.plugin_uri.clone(), bound.remote_name.clone()))
            {
                tool.previous_catalog_name = Some(name.to_owned());
            }
        }
    }

    pub(crate) fn shutdown(&self) -> Result<(), McpRuntimeError> {
        self.view.shutdown()
    }
}

#[cfg(test)]
pub(crate) const FIXTURE_PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

#[cfg(test)]
mod tests;
