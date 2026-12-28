use crate::local_agent_mcp::{McpRuntime, McpTool, McpToolEffectScope};
use crate::local_agent_product_tools::{is_setup, ProductTools};
use crate::local_agent_recipe::ToolSelection;
use achbit_first_party_tools::documents::{self, DocumentContext, DocumentInput};
use achbit_kernel_runtime::executors::{
    builtin_executors, web_search_availability, KernelExecutorConfig, KernelExecutorRegistry,
    KernelToolExecutionContext, KernelToolExecutionFailure, KernelToolExecutionOutcome,
    KernelToolExecutionResult, KernelToolInvocation, SecretProvider,
};
use achbit_kernel_tools::kernel_internal::{KernelCanonicalInvocation, KernelDeleteTarget};
use achbit_kernel_tools::{
    KernelToolCatalogError, KernelToolRegistry, ToolAvailability, ToolEffectClass, ToolEffectScope,
    ToolInputIssue,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub(crate) struct ToolCatalogError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) input_issues: Option<Vec<ToolInputIssue>>,
}

impl ToolCatalogError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            input_issues: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogEffectScope {
    LocalRead,
    WorkspaceRead,
    WorkspaceMutation,
    Process,
    Network,
    External,
}

#[derive(Clone)]
enum ToolExecutorBinding {
    Builtin {
        registry: Arc<KernelToolRegistry>,
        executors: Arc<KernelExecutorRegistry>,
    },
    Mcp(Box<McpTool>),
    Product(Arc<ProductTools>),
    Artifact,
    Process,
    Browser(Value),
    Desktop(crate::desktop_tools::DesktopRun),
    Unavailable,
    Container(Arc<crate::container_tools::Containers>),
    Document {
        renderer: crate::local_agent_cli::NativeExecutable,
    },
}

fn supports_background(name: &str, binding: &ToolExecutorBinding) -> bool {
    // Remote mutations require a foreground, per-operation user decision.
    if matches!(binding, ToolExecutorBinding::Mcp(tool) if tool.plugin_uri == "plugin://github@first-party" && tool.effect_scope == McpToolEffectScope::External)
    {
        return false;
    }
    matches!(
        binding,
        ToolExecutorBinding::Mcp(_) | ToolExecutorBinding::Container(_)
    ) || matches!(binding, ToolExecutorBinding::Builtin { .. })
        && matches!(name, "bash" | "powershell")
}

struct PendingToolContribution {
    origin: &'static str,
    provider_ref: String,
    plugin_uri: Option<String>,
    plugin_instance_ref: Option<String>,
    contribution_ref: String,
    name: String,
    description: String,
    input_schema: Value,
    effect_class: Option<ToolEffectClass>,
    effect_scope: CatalogEffectScope,
    availability: ToolAvailability,
    availability_reason: Option<Value>,
    runtime_status: Option<Value>,
    logical_target: Option<String>,
    binding: ToolExecutorBinding,
}

fn tool_name_priority(tool: &PendingToolContribution) -> (u8, &str, &str) {
    match &tool.binding {
        ToolExecutorBinding::Mcp(binding) => {
            let fixed = binding.plugin_uri.ends_with("@first-party")
                || binding.plugin_uri.ends_with("@builtin");
            (
                if fixed {
                    1
                } else if binding.previous_catalog_name.is_some() {
                    2
                } else {
                    3
                },
                &binding.plugin_uri,
                &binding.remote_name,
            )
        }
        _ => (0, "", ""),
    }
}

type ExactDisposer = Box<dyn FnOnce() -> Result<(), ToolCatalogError> + Send>;

#[derive(Debug, Clone)]
pub(crate) enum PreparedToolInput {
    Builtin(KernelCanonicalInvocation),
    Document(DocumentInput),
    Process(crate::managed_processes::Input),
    Container {
        input: crate::container_tools::Input,
        target: Value,
    },
    Dynamic {
        arguments: Value,
        targets: Vec<String>,
    },
}

impl PreparedToolInput {
    pub(crate) fn arguments(&self) -> Value {
        match self {
            Self::Builtin(input) => input.executor_arguments(),
            Self::Process(input) => {
                json!({"action":input.action,"jobId":input.job_id,"waitSeconds":input.wait_seconds})
            }
            Self::Container { input, target } => json!({"request":input,"target":target}),
            Self::Document(input) => serde_json::to_value(input).expect("DocumentInput serializes"),
            Self::Dynamic { arguments, .. } => arguments.clone(),
        }
    }

    pub(crate) fn logical_targets(&self) -> Vec<String> {
        match self {
            Self::Builtin(input) => match input {
                KernelCanonicalInvocation::FsRead { path, .. }
                | KernelCanonicalInvocation::FsWrite { path, .. }
                | KernelCanonicalInvocation::FsEdit { path, .. }
                | KernelCanonicalInvocation::FsDelete(KernelDeleteTarget::File { path })
                | KernelCanonicalInvocation::FsDelete(KernelDeleteTarget::DirectoryTree { path }) =>
                {
                    vec![path.clone()]
                }
                KernelCanonicalInvocation::ProcessShell { .. }
                | KernelCanonicalInvocation::ProcessPowerShell { .. } => vec![".".into()],
                KernelCanonicalInvocation::WebFetch { url, .. } => vec![url.clone()],
                KernelCanonicalInvocation::WebSearch { .. } => Vec::new(),
            },
            Self::Process(_) => vec![],
            Self::Container { .. } => vec![".".into()],
            Self::Document(input) => vec![input.path.clone()],
            Self::Dynamic { targets, .. } => targets.clone(),
        }
    }
}

struct InstalledToolProvider {
    tools: Vec<PendingToolContribution>,
    dispose: ExactDisposer,
}

trait ToolProvider: Send {
    fn install(self: Box<Self>) -> Result<InstalledToolProvider, ToolCatalogError>;
}

struct ProductToolProvider(Arc<ProductTools>);

pub(crate) const DOCUMENT_RENDER_TOOL: &str = "document.render";

struct DocumentToolProvider {
    instance: String,
    renderer: crate::local_agent_cli::NativeExecutable,
}

impl ToolProvider for DocumentToolProvider {
    fn install(self: Box<Self>) -> Result<InstalledToolProvider, ToolCatalogError> {
        Ok(InstalledToolProvider {
            tools: vec![PendingToolContribution {
                origin: "extension",
                provider_ref: "achbit:documents".into(),
                plugin_uri: Some("plugin://documents@builtin".into()),
                plugin_instance_ref: Some(self.instance.clone()),
                contribution_ref: format!("{}/{DOCUMENT_RENDER_TOOL}", self.instance),
                name: DOCUMENT_RENDER_TOOL.into(),
                description: "Create and archive a document in the selected workspace. Supply complete HTML or Markdown, or self-contained Typst source for PDF. PDF images use inline bytes; its renderer reads the supplied source rather than external files or imports. Returns the file result and artifactId; use artifact.present to deliver it. Source limit: 1 MiB; PDF limit: 32 MiB.".into(),
                input_schema: documents::input_schema(),
                effect_class: None,
                effect_scope: CatalogEffectScope::WorkspaceMutation,
                availability: ToolAvailability::Callable,
                availability_reason: None, runtime_status: None, logical_target: None,
                binding: ToolExecutorBinding::Document { renderer: self.renderer },
            }],
            dispose: Box::new(|| Ok(())),
        })
    }
}

impl ToolProvider for ProductToolProvider {
    fn install(self: Box<Self>) -> Result<InstalledToolProvider, ToolCatalogError> {
        let mut tools: Vec<_> = self
            .0
            .bound_definitions()
            .into_iter()
            .map(
                |(name, description, input_schema)| PendingToolContribution {
                    origin: "coreBuiltin",
                    provider_ref: "achbit:product".into(),
                    plugin_uri: None,
                    plugin_instance_ref: None,
                    contribution_ref: format!("achbit:product/{name}"),
                    name: name.into(),
                    description,
                    input_schema,
                    effect_class: Some(if is_setup(name) {
                        ToolEffectClass::Mutation
                    } else {
                        ToolEffectClass::Read
                    }),
                    effect_scope: if is_setup(name) {
                        CatalogEffectScope::External
                    } else {
                        CatalogEffectScope::LocalRead
                    },
                    availability: ToolAvailability::Callable,
                    availability_reason: None,
                    runtime_status: None,
                    logical_target: None,
                    binding: ToolExecutorBinding::Product(Arc::clone(&self.0)),
                },
            )
            .collect();
        if let Some((session_id, instance)) = &self.0.diagnostics {
            tools.push(PendingToolContribution {
                origin: "extension", provider_ref: "achbit:session-diagnostics".into(),
                plugin_uri: Some(crate::local_agent_plugins::SESSION_DIAGNOSTICS_URI.into()), plugin_instance_ref: Some(instance.clone()),
                contribution_ref:"achbit:session-diagnostics/read".into(), name:"session.diagnostics".into(),
                description:"Inspect the current session's recorded run, context or reasoning. Omit view for a summary.".into(),
                input_schema: crate::local_agent_product_tools::session_diagnostics_schema(),
                effect_class:Some(ToolEffectClass::Read), effect_scope:CatalogEffectScope::LocalRead,
                availability:ToolAvailability::Callable, availability_reason:None, runtime_status:None,
                logical_target:Some(session_id.clone()), binding:ToolExecutorBinding::Product(Arc::clone(&self.0)),
            });
        }
        for (name, field, description, scope) in [
            ("artifact.prepare", "path", "Archive an existing file in the selected workspace, including an HTML interactive preview, as an immutable version. For a new standalone HTML, PDF or Markdown document, prefer the Documents plugin when available; its renderer writes the file and archives it. Re-prepare changed files to update their version.", CatalogEffectScope::WorkspaceRead),
            ("artifact.preview", "url", "Register an HTTP(S) live preview reference without fetching or verifying it. Call after updating the preview to record its latest presentation version.", CatalogEffectScope::LocalRead),
        ] {
            tools.push(PendingToolContribution {
                origin: "coreBuiltin", provider_ref: "achbit:resources".into(), plugin_uri: None, plugin_instance_ref: None,
                contribution_ref: format!("achbit:resources/{name}"), name: name.into(),
                description: format!("{description} This does not add it to user outputs. Use artifact.present for requested results or review materials. Temporary scripts, logs and observation images stay intermediate unless explicitly presented."),
                input_schema: crate::artifact_resources::schema(field), effect_class: Some(ToolEffectClass::Read),
                effect_scope: scope, availability: ToolAvailability::Callable, availability_reason: None, runtime_status: None, logical_target: None, binding: ToolExecutorBinding::Artifact,
            });
        }
        if let Some(instance) = self.0.computer_use_instance.as_ref() {
            let browser_status = self
                .0
                .browser_binding
                .as_ref()
                .map(crate::browser_tools::host_status);
            let desktop_status = self.0.desktop.as_ref().map(|run| run.status());
            for (name, description, input_schema) in crate::browser_tools::definitions() {
                let (available, runtime_status, binding) = if name == "computer.control" {
                    let available = desktop_status
                        .as_ref()
                        .ok_or("No desktop executor is attached to this Host.")
                        .and_then(|status| {
                            status
                                .as_ref()
                                .map(|_| ())
                                .map_err(|error| error.message.as_str())
                        });
                    (
                        available,
                        desktop_status
                            .as_ref()
                            .and_then(|status| status.as_ref().ok())
                            .cloned(),
                        self.0
                            .desktop
                            .clone()
                            .map(ToolExecutorBinding::Desktop)
                            .unwrap_or(ToolExecutorBinding::Unavailable),
                    )
                } else {
                    let available = browser_status
                        .as_ref()
                        .ok_or("This run has no GUI window for embedded browser tools.")
                        .and_then(|status| status.as_ref().map_err(String::as_str))
                        .and_then(|status| status.check_tool(name));
                    (
                        available,
                        None,
                        self.0
                            .browser_binding
                            .clone()
                            .map(ToolExecutorBinding::Browser)
                            .unwrap_or(ToolExecutorBinding::Unavailable),
                    )
                };
                tools.push(PendingToolContribution {
                    origin: "extension",
                    provider_ref: "achbit:computer-use".into(),
                    plugin_uri: Some("plugin://computer-use@builtin".into()),
                    plugin_instance_ref: Some(instance.clone()),
                    contribution_ref: format!("achbit:computer-use/{name}"),
                    name: name.into(), description: description.into(), input_schema,
                    effect_class: None,
                    effect_scope: match name {
                        "browser.open" => CatalogEffectScope::WorkspaceRead,
                        "browser.capture" => CatalogEffectScope::WorkspaceMutation,
                        _ => CatalogEffectScope::External,
                    },
                    availability: if available.is_ok() { ToolAvailability::Callable } else { ToolAvailability::Blocked },
                    availability_reason: available.err().map(|message| json!({
                        "code": if name == "computer.control" { "desktop_executor_unavailable" } else { "gui_browser_unavailable" },
                        "message": message,
                    })),
                    runtime_status, logical_target: None, binding,
                });
            }
        }
        Ok(InstalledToolProvider {
            tools,
            dispose: Box::new(|| Ok(())),
        })
    }
}

struct ContainerToolProvider {
    instance: String,
    adapter: Arc<crate::container_tools::Containers>,
    run_owned: bool,
}
impl ToolProvider for ContainerToolProvider {
    fn install(self: Box<Self>) -> Result<InstalledToolProvider, ToolCatalogError> {
        // Temporary containers belong to the run, not this replaceable tool view.
        // Standalone Debug controls keep their existing catalog-owned cleanup.
        let cleanup = (!self.run_owned).then(|| Arc::clone(&self.adapter));
        Ok(InstalledToolProvider { tools:vec![PendingToolContribution {
            origin:"extension" , provider_ref:"achbit:containers".into(), plugin_uri:Some("plugin://containers@builtin".into()),
            plugin_instance_ref:Some(self.instance.clone()), contribution_ref:format!("{}/container",self.instance),
            name:"container".into(), description:"Run Shell commands in an approved Docker container, inspect it, or create an independent temporary test container. Creation mounts the selected project read-only at /project and writable session test files at /work. Approval can cover this task or conversation; temporary containers are cleaned at task end. Existing containers keep their mounts and network. Linux images need sh and setsid.".into(),
            input_schema:crate::container_tools::input_schema(), effect_class:None,effect_scope:CatalogEffectScope::Process,
            availability:ToolAvailability::Callable,availability_reason:None,runtime_status:None,logical_target:None,binding:ToolExecutorBinding::Container(self.adapter),
        }], dispose:Box::new(move || cleanup.map_or(Ok(()), |adapter|
            adapter.dispose().map_err(|e| ToolCatalogError::new("container_cleanup_failed",e)))) })
    }
}

struct BuiltinToolProvider {
    registry: Arc<KernelToolRegistry>,
    executors: Arc<KernelExecutorRegistry>,
    web_search_availability: ToolAvailability,
    read_images: bool,
    shell_tool: String,
}

impl BuiltinToolProvider {
    fn prepare(
        executor_config: KernelExecutorConfig,
        secret_provider: Arc<dyn SecretProvider>,
        enable_web_search: bool,
    ) -> Result<Self, ToolCatalogError> {
        let web_search_availability = if enable_web_search {
            web_search_availability(&executor_config)
        } else {
            ToolAvailability::Blocked
        };
        let shell_tool = executor_config
            .shell_program
            .as_ref()
            .map(|shell| shell.tool.clone())
            .unwrap_or_else(|| if cfg!(windows) { "powershell" } else { "bash" }.into());
        let read_images = executor_config.read_images;
        let registry = Arc::new(KernelToolRegistry::new());
        let executors = Arc::new(KernelExecutorRegistry::from_executors(builtin_executors(
            registry.as_ref(),
            executor_config,
            secret_provider,
        )));
        Ok(Self {
            registry,
            executors,
            web_search_availability,
            read_images,
            shell_tool,
        })
    }
}

impl ToolProvider for BuiltinToolProvider {
    fn install(self: Box<Self>) -> Result<InstalledToolProvider, ToolCatalogError> {
        let mut tools: Vec<_> = self
            .registry
            .descriptors()
            .map(|descriptor| PendingToolContribution {
                origin: "coreBuiltin",
                provider_ref: "tool-provider:core-builtin".to_string(),
                plugin_uri: None,
                plugin_instance_ref: None,
                contribution_ref: format!("tool-contribution:builtin:{}", descriptor.name),
                name: descriptor.name.clone(),
                description: if descriptor.name == "fs.read" && self.read_images {
                    format!(
                        "{} PNG, JPEG, GIF and WebP files are returned as model images.",
                        descriptor.description
                    )
                } else {
                    descriptor.description.clone()
                },
                input_schema: descriptor.input_schema.clone(),
                effect_class: Some(descriptor.effect_class),
                effect_scope: match descriptor.effect_scope {
                    ToolEffectScope::WorkspaceRead => CatalogEffectScope::WorkspaceRead,
                    ToolEffectScope::WorkspaceWrite => CatalogEffectScope::WorkspaceMutation,
                    ToolEffectScope::NetworkRead => CatalogEffectScope::Network,
                    ToolEffectScope::Process => CatalogEffectScope::Process,
                },
                availability: if descriptor.name == "web.search" {
                    self.web_search_availability
                } else if matches!(descriptor.name.as_str(), "bash" | "powershell")
                    && descriptor.name != self.shell_tool
                {
                    ToolAvailability::Blocked
                } else {
                    descriptor.availability
                },
                availability_reason: None,
                runtime_status: None,
                logical_target: None,
                binding: ToolExecutorBinding::Builtin {
                    registry: Arc::clone(&self.registry),
                    executors: Arc::clone(&self.executors),
                },
            })
            .collect();
        tools.push(PendingToolContribution {
            origin: "coreBuiltin",
            provider_ref: "achbit:processes".into(),
            plugin_uri: None,
            plugin_instance_ref: None,
            contribution_ref: "achbit:processes/process".into(),
            name: "process".into(),
            description: "Manage owned commands.".into(),
            input_schema: crate::managed_processes::schema(&[]),
            effect_class: None,
            effect_scope: CatalogEffectScope::Process,
            availability: ToolAvailability::Callable,
            availability_reason: None,
            runtime_status: None,
            logical_target: None,
            binding: ToolExecutorBinding::Process,
        });
        Ok(InstalledToolProvider {
            tools,
            dispose: Box::new(|| Ok(())),
        })
    }
}

struct McpToolProvider {
    runtime: McpRuntime,
}

impl McpToolProvider {
    fn prepare(runtime: McpRuntime) -> Result<Self, ToolCatalogError> {
        Ok(Self { runtime })
    }
}

impl ToolProvider for McpToolProvider {
    fn install(self: Box<Self>) -> Result<InstalledToolProvider, ToolCatalogError> {
        let tools = self
            .runtime
            .tools()
            .map(|tool| PendingToolContribution {
                origin: "extension",
                provider_ref: tool.provider_ref.clone(),
                plugin_uri: Some(tool.plugin_uri.clone()),
                plugin_instance_ref: Some(tool.plugin_instance_ref.clone()),
                contribution_ref: tool.contribution_ref.clone(),
                name: tool.public_name.clone(),
                description: tool.description.clone(),
                input_schema: tool.input_schema.clone(),
                effect_class: None,
                effect_scope: match tool.effect_scope {
                    McpToolEffectScope::WorkspaceRead => CatalogEffectScope::WorkspaceRead,
                    McpToolEffectScope::Network => CatalogEffectScope::Network,
                    McpToolEffectScope::External => CatalogEffectScope::External,
                },
                availability: ToolAvailability::Callable,
                availability_reason: None,
                runtime_status: None,
                logical_target: Some(tool.target.clone()),
                binding: ToolExecutorBinding::Mcp(Box::new(tool.clone())),
            })
            .collect();
        let runtime = self.runtime.clone();
        Ok(InstalledToolProvider {
            tools,
            dispose: Box::new(move || {
                runtime
                    .shutdown()
                    .map_err(|error| ToolCatalogError::new(error.code, error.message))
            }),
        })
    }
}

struct CatalogResources {
    state: Mutex<CatalogResourceState>,
}

struct CatalogResourceState {
    disposers: Vec<ExactDisposer>,
    active_attempts: usize,
    retired: bool,
    disposal: Option<Result<(), ToolCatalogError>>,
}

impl CatalogResources {
    fn new(disposers: Vec<ExactDisposer>) -> Self {
        Self {
            state: Mutex::new(CatalogResourceState {
                disposers,
                active_attempts: 0,
                retired: false,
                disposal: None,
            }),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, CatalogResourceState>, ToolCatalogError> {
        self.state.lock().map_err(|_| {
            ToolCatalogError::new(
                "tool_provider_disposer_lock_failed",
                "ToolProvider disposer state lock poisoned.",
            )
        })
    }

    fn acquire(&self) -> Result<(), ToolCatalogError> {
        let mut state = self.lock()?;
        if state.retired {
            return Err(ToolCatalogError::new(
                "tool_catalog_retired",
                "Retired tool view cannot admit new physical calls.",
            ));
        }
        state.active_attempts += 1;
        Ok(())
    }

    fn release(&self) -> Result<(), ToolCatalogError> {
        let mut state = self.lock()?;
        debug_assert!(
            state.active_attempts > 0,
            "physical attempt lease underflow"
        );
        state.active_attempts -= 1;
        if state.retired && state.active_attempts == 0 {
            return Self::dispose_locked(&mut state);
        }
        Ok(())
    }

    fn retire(&self) -> Result<(), ToolCatalogError> {
        let mut state = self.lock()?;
        state.retired = true;
        if state.active_attempts == 0 {
            return Self::dispose_locked(&mut state);
        }
        Ok(())
    }

    fn dispose(&self) -> Result<(), ToolCatalogError> {
        let mut state = self.lock()?;
        if state.active_attempts != 0 {
            return Err(ToolCatalogError::new(
                "tool_catalog_generation_busy",
                "Kernel catalog generation still holds physical attempt leases.",
            ));
        }
        state.retired = true;
        Self::dispose_locked(&mut state)
    }

    fn dispose_locked(state: &mut CatalogResourceState) -> Result<(), ToolCatalogError> {
        if let Some(result) = &state.disposal {
            return result.clone();
        }
        let mut errors = Vec::new();
        for dispose in std::mem::take(&mut state.disposers).into_iter().rev() {
            if let Err(error) = dispose() {
                errors.push(error);
            }
        }
        let result = if errors.is_empty() {
            Ok(())
        } else {
            let message = errors
                .iter()
                .map(|error| format!("{}: {}", error.code, error.message))
                .collect::<Vec<_>>()
                .join("; ");
            Err(ToolCatalogError::new(
                "tool_provider_dispose_failed",
                message,
            ))
        };
        state.disposal = Some(result.clone());
        result
    }
}

/** Retains only physical cleanup ownership/results, not the old catalog or execution bindings. */
#[derive(Clone)]
pub(crate) struct CatalogRetirement(Arc<CatalogResources>);

impl CatalogRetirement {
    pub(crate) fn retire(&self) -> Result<(), ToolCatalogError> {
        self.0.retire()
    }

    pub(crate) fn finish(&self) -> Result<(), ToolCatalogError> {
        self.0.dispose()
    }
}

impl Drop for CatalogResources {
    fn drop(&mut self) {
        let _ = self.dispose();
    }
}

struct CatalogToolEntry {
    origin: &'static str,
    provider_ref: String,
    plugin_uri: Option<String>,
    plugin_instance_ref: Option<String>,
    contribution_ref: String,
    binding_ref: String,
    name: String,
    description: String,
    input_schema: Value,
    effect_class: Option<ToolEffectClass>,
    effect_scope: CatalogEffectScope,
    availability: ToolAvailability,
    availability_reason: Option<Value>,
    runtime_status: Option<Value>,
    logical_target: Option<String>,
    binding: ToolExecutorBinding,
}

pub(crate) struct ToolCatalogSnapshot {
    extension_generation_ref: String,
    snapshot_ref: String,
    tools: BTreeMap<String, CatalogToolEntry>,
    bindings: BTreeMap<String, String>,
    resources: Arc<CatalogResources>,
}

impl ToolCatalogSnapshot {
    pub(crate) fn container_runtime(&self) -> Option<Arc<crate::container_tools::Containers>> {
        match &self.tools.get("container")?.binding {
            ToolExecutorBinding::Container(adapter) => Some(Arc::clone(adapter)),
            _ => None,
        }
    }

    pub(crate) fn prepare(
        extension_generation_ref: &str,
        executor_config: KernelExecutorConfig,
        secret_provider: Arc<dyn SecretProvider>,
        mcp: McpRuntime,
        enable_web_search: bool,
        product: Arc<ProductTools>,
        selection: &ToolSelection,
    ) -> Result<Arc<Self>, ToolCatalogError> {
        validate_ref("extensionGenerationRef", extension_generation_ref)?;
        let container_provider = product
            .container_instance
            .as_ref()
            .map(|instance| {
                let adapter = match &product.container_runtime {
                    Some(adapter) => Arc::clone(adapter),
                    None => Arc::new(
                        crate::container_tools::Containers::new(
                            executor_config.execution_path.as_deref().unwrap_or(""),
                        )
                        .map_err(|error| {
                            ToolCatalogError::new("container_plugin_unavailable", error)
                        })?,
                    ),
                };
                Ok::<_, ToolCatalogError>(ContainerToolProvider {
                    instance: instance.clone(),
                    adapter,
                    run_owned: product.container_runtime.is_some(),
                })
            })
            .transpose()?;
        let document_provider = product
            .document_instance
            .as_ref()
            .map(|(instance, renderer)| DocumentToolProvider {
                instance: instance.clone(),
                renderer: renderer.clone(),
            });
        let builtin =
            BuiltinToolProvider::prepare(executor_config, secret_provider, enable_web_search)?;
        let mut providers: Vec<Box<dyn ToolProvider>> = vec![
            Box::new(builtin),
            Box::new(McpToolProvider::prepare(mcp)?),
            Box::new(ProductToolProvider(product)),
        ];
        if let Some(provider) = container_provider {
            providers.push(Box::new(provider));
        }
        if let Some(provider) = document_provider {
            providers.push(Box::new(provider));
        }
        Self::from_selected_providers(extension_generation_ref, providers, selection)
    }

    #[cfg(test)]
    fn from_providers(
        extension_generation_ref: &str,
        providers: Vec<Box<dyn ToolProvider>>,
    ) -> Result<Arc<Self>, ToolCatalogError> {
        Self::from_selected_providers(
            extension_generation_ref,
            providers,
            &ToolSelection::default(),
        )
    }

    fn from_selected_providers(
        extension_generation_ref: &str,
        providers: Vec<Box<dyn ToolProvider>>,
        selection: &ToolSelection,
    ) -> Result<Arc<Self>, ToolCatalogError> {
        let mut pending = Vec::new();
        let mut disposers = Vec::new();
        for provider in providers {
            let installed = match provider.install() {
                Ok(installed) => installed,
                Err(error) => return Err(rollback_installation(error, disposers)),
            };
            disposers.push(installed.dispose);
            pending.extend(
                installed
                    .tools
                    .into_iter()
                    .filter(|tool| match tool.origin {
                        "coreBuiltin" => selection.allows_kernel(&tool.name),
                        "extension" => selection.plugins,
                        _ => true,
                    }),
            );
        }
        // Keep every advertised name when possible. Fixed Kernel and first-party names
        // have callers in recipes and tool prompts. Other ties use the registration
        // URI and the exact declared remote name, independent of discovery order.
        pending.sort_by(|a, b| tool_name_priority(a).cmp(&tool_name_priority(b)));
        let declared: std::collections::BTreeSet<_> =
            pending.iter().map(|tool| tool.name.clone()).collect();
        let mut contributions = BTreeMap::new();
        for mut contribution in pending {
            if let ToolExecutorBinding::Mcp(tool) = &contribution.binding {
                if let Some(old) = &tool.previous_catalog_name {
                    if !declared.contains(old) && !contributions.contains_key(old) {
                        contribution.name.clone_from(old);
                    }
                }
            }
            if contributions.contains_key(&contribution.name) {
                let ToolExecutorBinding::Mcp(tool) = &contribution.binding else {
                    return Err(rollback_installation(
                        ToolCatalogError::new(
                            "tool_catalog_name_conflict",
                            "Multiple ToolProviders registered the same canonical tool name.",
                        ),
                        disposers,
                    ));
                };
                use sha2::{Digest, Sha256};
                let identity = serde_json::to_vec(&(&tool.plugin_uri, &tool.remote_name))
                    .expect("tool identity serializes");
                let hash = format!("{:x}", Sha256::digest(identity));
                for attempt in 0_u32.. {
                    let suffix = if attempt == 0 {
                        format!("__{}", &hash[..16])
                    } else {
                        format!("__{}_{attempt}", &hash[..16])
                    };
                    let prefix =
                        &contribution.name[..contribution.name.len().min(128 - suffix.len())];
                    let candidate = format!("{prefix}{suffix}");
                    if !declared.contains(&candidate) && !contributions.contains_key(&candidate) {
                        contribution.name = candidate;
                        break;
                    }
                }
            }
            contributions.insert(contribution.name.clone(), contribution);
        }

        let process_targets: Vec<String> = contributions
            .values()
            .filter(|tool| {
                tool.availability == ToolAvailability::Callable
                    && supports_background(&tool.name, &tool.binding)
            })
            .map(|tool| tool.name.clone())
            .collect();
        let process_target_names: Vec<&str> = process_targets.iter().map(String::as_str).collect();
        if let Some(process) = contributions.get_mut("process") {
            process.input_schema = crate::managed_processes::schema(&process_target_names);
            let start_description = if process_targets.is_empty() {
                "Manage existing commands: ".to_string()
            } else {
                format!("Shell commands automatically continue as managed jobs when long-running; independent sibling calls still execute. Use action=start to explicitly start background work. Each run admits up to {} active jobs; completed jobs release capacity. ", crate::managed_processes::MAX_ACTIVE_JOBS_PER_RUN)
            };
            process.description = format!("{start_description}action=wait with jobId waits at a dependency; action=cancel stops that job; action=status inspects once. Terminal results arrive automatically and resume the task; no polling or output-collection call is required. Use status only when a current snapshot is needed.");
        }

        if let Some(names) = &selection.kernel {
            // A recipe allows setup while targets exist. Once the last target
            // changes, rebuilding the view must not require the spent action.
            let conditional_setup = matches!(
                contributions.get("plugin.search").map(|tool| &tool.binding),
                Some(ToolExecutorBinding::Product(product)) if product.supports_plugin_setup()
            );
            if let Some(name) = names.iter().find(|name| {
                !contributions.contains_key(*name) && !(conditional_setup && is_setup(name))
            }) {
                return Err(rollback_installation(
                    ToolCatalogError::new(
                        "task_tool_unavailable",
                        format!("Task tool {name} is not installed"),
                    ),
                    disposers,
                ));
            }
        }
        let snapshot_ref = match crate::new_runtime_ref("kernel-catalog") {
            Ok(reference) => reference,
            Err(message) => {
                return Err(rollback_installation(
                    ToolCatalogError::new("tool_catalog_identity_failed", message),
                    disposers,
                ));
            }
        };

        let mut tools = BTreeMap::new();
        let mut bindings = BTreeMap::new();
        for (_, contribution) in contributions {
            let binding_ref = format!("tool-binding:{}:{}", snapshot_ref, tools.len());
            bindings.insert(binding_ref.clone(), contribution.name.clone());
            tools.insert(
                contribution.name.clone(),
                CatalogToolEntry {
                    origin: contribution.origin,
                    provider_ref: contribution.provider_ref,
                    plugin_uri: contribution.plugin_uri,
                    plugin_instance_ref: contribution.plugin_instance_ref,
                    contribution_ref: contribution.contribution_ref,
                    binding_ref,
                    name: contribution.name,
                    description: contribution.description,
                    input_schema: contribution.input_schema,
                    effect_class: contribution.effect_class,
                    effect_scope: contribution.effect_scope,
                    availability: contribution.availability,
                    availability_reason: contribution.availability_reason,
                    runtime_status: contribution.runtime_status,
                    logical_target: contribution.logical_target,
                    binding: contribution.binding,
                },
            );
        }

        Ok(Arc::new(Self {
            extension_generation_ref: extension_generation_ref.to_string(),
            snapshot_ref,
            tools,
            bindings,
            resources: Arc::new(CatalogResources::new(disposers)),
        }))
    }

    pub(crate) fn extension_generation_ref(&self) -> &str {
        &self.extension_generation_ref
    }

    pub(crate) fn snapshot_ref(&self) -> &str {
        &self.snapshot_ref
    }

    pub(crate) fn mcp_tool_names(&self) -> impl Iterator<Item = (&McpTool, &str)> {
        self.tools
            .values()
            .filter_map(|entry| match &entry.binding {
                ToolExecutorBinding::Mcp(tool) => Some((tool.as_ref(), entry.name.as_str())),
                _ => None,
            })
    }

    pub(crate) fn provider_view(&self) -> Value {
        Value::Array(
            self.tools
                .values()
                .map(|tool| {
                    let mut view = json!({
                        "toolBindingRef": tool.binding_ref,
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": tool.input_schema,
                        "possibleEffects": possible_effects(tool.effect_class, tool.effect_scope),
                        "availability": availability_name(tool.availability),
                        "origin": tool.origin,
                    });
                    if let Some(reason) = &tool.availability_reason {
                        view["availabilityReason"] = reason.clone();
                    }
                    if let Some(status) = &tool.runtime_status {
                        view["runtimeStatus"] = status.clone();
                    }
                    if let Some(plugin_uri) = &tool.plugin_uri {
                        view["pluginUri"] = json!(plugin_uri);
                    }
                    view
                })
                .collect(),
        )
    }

    pub(crate) fn has_process_control(&self) -> bool {
        self.tools.get("process").is_some_and(|tool| {
            tool.availability == ToolAvailability::Callable
                && matches!(&tool.binding, ToolExecutorBinding::Process)
        })
    }

    pub(crate) fn binding_for_name(
        self: &Arc<Self>,
        name: &str,
    ) -> Result<PreparedCatalogBinding, ToolCatalogError> {
        let entry = self.tools.get(name).ok_or_else(|| {
            ToolCatalogError::new(
                "tool_not_found",
                format!("Execution tool {name} is not activated"),
            )
        })?;
        self.binding(&entry.binding_ref, name)
    }

    pub(crate) fn binding(
        self: &Arc<Self>,
        binding_ref: &str,
        tool_name: &str,
    ) -> Result<PreparedCatalogBinding, ToolCatalogError> {
        let bound_name = self.bindings.get(binding_ref).ok_or_else(|| {
            ToolCatalogError::new(
                "tool_binding_not_found",
                "toolBindingRef does not belong to this kernel catalog snapshot.",
            )
        })?;
        if bound_name != tool_name {
            return Err(ToolCatalogError::new(
                "tool_binding_identity_mismatch",
                "toolBindingRef differs from the canonical tool name.",
            ));
        }
        Ok(PreparedCatalogBinding {
            snapshot: Arc::clone(self),
            binding_ref: binding_ref.to_string(),
        })
    }

    pub(crate) fn retirement(&self) -> CatalogRetirement {
        CatalogRetirement(Arc::clone(&self.resources))
    }

    pub(crate) fn dispose(&self) -> Result<(), ToolCatalogError> {
        self.resources.dispose()
    }
}

#[derive(Clone)]
pub(crate) struct PreparedCatalogBinding {
    snapshot: Arc<ToolCatalogSnapshot>,
    binding_ref: String,
}

pub(crate) fn builtin_failure(
    invocation_id: &str,
    error: achbit_kernel_abi::KernelError,
) -> KernelToolExecutionResult {
    let (code, output) = match &error {
        achbit_kernel_abi::KernelError::Structured {
            code,
            stage,
            details,
            ..
        } => (
            (*code).to_string(),
            json!({"stage":stage,"details":details}),
        ),
        _ => ("tool_execution_failed".to_string(), Value::Null),
    };
    KernelToolExecutionResult {
        invocation_id: invocation_id.to_string(),
        outcome: KernelToolExecutionOutcome::Failed,
        output,
        error: Some(KernelToolExecutionFailure {
            code,
            message: error.to_string(),
        }),
    }
}

impl PreparedCatalogBinding {
    fn entry(&self) -> &CatalogToolEntry {
        let name = self
            .snapshot
            .bindings
            .get(&self.binding_ref)
            .expect("prepared binding belongs to snapshot");
        self.snapshot
            .tools
            .get(name)
            .expect("prepared binding names a catalog entry")
    }

    pub(crate) fn binding_ref(&self) -> &str {
        &self.binding_ref
    }

    pub(crate) fn extension_generation_ref(&self) -> &str {
        self.snapshot.extension_generation_ref()
    }

    pub(crate) fn snapshot_ref(&self) -> &str {
        self.snapshot.snapshot_ref()
    }

    pub(crate) fn contribution_ref(&self) -> &str {
        &self.entry().contribution_ref
    }

    pub(crate) fn origin(&self) -> &str {
        self.entry().origin
    }

    pub(crate) fn provider_ref(&self) -> &str {
        &self.entry().provider_ref
    }

    pub(crate) fn plugin_instance_ref(&self) -> Option<&str> {
        self.entry().plugin_instance_ref.as_deref()
    }

    pub(crate) fn tool_name(&self) -> &str {
        &self.entry().name
    }

    pub(crate) fn is_process(&self) -> bool {
        matches!(&self.entry().binding, ToolExecutorBinding::Process)
    }

    pub(crate) fn supports_background(&self) -> bool {
        supports_background(self.tool_name(), &self.entry().binding)
    }

    pub(crate) fn uses_cli(&self) -> bool {
        matches!(&self.entry().binding, ToolExecutorBinding::Mcp(tool) if tool.uses_cli())
    }

    pub(crate) fn uses_external_runtime(&self) -> bool {
        matches!(&self.entry().binding, ToolExecutorBinding::Mcp(_))
    }

    /// Some workspace and read tools launch a separate executable only for
    /// specific inputs. Keep their write scope and background semantics intact.
    pub(crate) fn starts_document_process(&self, input: &PreparedToolInput) -> bool {
        match (&self.entry().binding, input) {
            (ToolExecutorBinding::Document { .. }, PreparedToolInput::Document(doc)) => {
                doc.needs_renderer()
            }
            (
                ToolExecutorBinding::Product(product),
                PreparedToolInput::Dynamic { arguments, .. },
            ) => {
                self.tool_name() == "skill.read"
                    && arguments["name"] == "achbit-documents"
                    && product.independent_guide().is_some()
            }
            _ => false,
        }
    }

    pub(crate) fn container_adapter(&self) -> Option<&crate::container_tools::Containers> {
        match &self.entry().binding {
            ToolExecutorBinding::Container(adapter) => Some(adapter),
            _ => None,
        }
    }

    pub(crate) fn is_browser_page(&self) -> bool {
        matches!(&self.entry().binding, ToolExecutorBinding::Browser(_))
            && self.tool_name() == "browser.page"
    }

    pub(crate) fn is_browser_service(&self) -> bool {
        matches!(&self.entry().binding, ToolExecutorBinding::Browser(_))
            && self.tool_name() == "browser.service"
    }

    pub(crate) fn is_internal_preview(&self) -> bool {
        matches!(&self.entry().binding, ToolExecutorBinding::Browser(_))
            && matches!(
                self.tool_name(),
                "browser.open" | "browser.page" | "browser.observe"
            )
    }

    pub(crate) fn effect_scope(
        &self,
        input: &Value,
    ) -> Result<CatalogEffectScope, ToolCatalogError> {
        if self.is_process() {
            return Ok(CatalogEffectScope::LocalRead);
        }
        if let ToolExecutorBinding::Browser(host) = &self.entry().binding {
            let action = input["action"].as_str().unwrap_or("");
            let network = |url: &str| {
                if url.starts_with("http://") || url.starts_with("https://") {
                    CatalogEffectScope::Network
                } else {
                    CatalogEffectScope::LocalRead
                }
            };
            match (self.tool_name(), action) {
                (
                    "browser.page",
                    "openSelf" | "list" | "status" | "setViewport" | "activate" | "close"
                    | "refreshInterface",
                ) => return Ok(CatalogEffectScope::LocalRead),
                ("browser.page", "reload") => {
                    let page = crate::browser_tools::call(
                        host,
                        &json!({"action":"status","previewId":input["previewId"]}),
                    )
                    .map_err(|error| {
                        let message = error.message;
                        let input_issues = (message == "native_browser_page_closed"
                            || message.starts_with("native_browser_page_closed:"))
                        .then(|| {
                            vec![ToolInputIssue::new(
                                "$.previewId",
                                "pageClosed",
                                "The page is closed. List the current pages and select an open previewId.",
                                None,
                            )]
                        });
                        ToolCatalogError {
                            code: "native_browser_failed",
                            message,
                            input_issues,
                        }
                    })?;
                    let url = page["url"].as_str().ok_or_else(|| {
                        ToolCatalogError::new(
                            "native_browser_page_invalid",
                            "Browser status is missing its URL",
                        )
                    })?;
                    return Ok(network(url));
                }
                ("browser.page", "act")
                    if matches!(input["operation"].as_str(), Some("inspect" | "scroll")) =>
                {
                    return Ok(CatalogEffectScope::LocalRead)
                }
                ("browser.page", "open" | "navigate") => {
                    return Ok(input["url"]
                        .as_str()
                        .map(network)
                        .unwrap_or(CatalogEffectScope::LocalRead))
                }
                ("browser.service", "list" | "status" | "stop") => {
                    return Ok(CatalogEffectScope::LocalRead)
                }
                _ => {}
            }
        }
        Ok(self.entry().effect_scope)
    }

    pub(crate) fn availability(&self) -> ToolAvailability {
        self.entry().availability
    }

    pub(crate) fn logical_target(&self) -> Option<&str> {
        self.entry().logical_target.as_deref()
    }

    pub(crate) fn canonicalize(
        &self,
        raw_arguments: Value,
    ) -> Result<PreparedToolInput, ToolCatalogError> {
        match &self.entry().binding {
            ToolExecutorBinding::Artifact => {
                let targets = crate::artifact_resources::targets(self.tool_name(), &raw_arguments)
                    .map_err(|message| ToolCatalogError::new("tool_input_invalid", message))?;
                Ok(PreparedToolInput::Dynamic {
                    arguments: raw_arguments,
                    targets,
                })
            }
            ToolExecutorBinding::Process => crate::managed_processes::parse(raw_arguments)
                .map(PreparedToolInput::Process)
                .map_err(|message| ToolCatalogError::new("tool_input_invalid", message)),
            ToolExecutorBinding::Builtin { registry, .. } => registry
                .canonicalize(self.tool_name(), raw_arguments)
                .map(PreparedToolInput::Builtin)
                .map_err(|error| {
                    let message = error.to_string();
                    match error {
                        KernelToolCatalogError::InvalidArguments { issues, .. } => {
                            ToolCatalogError {
                                code: "tool_input_invalid",
                                message,
                                input_issues: Some(issues),
                            }
                        }
                        _ => ToolCatalogError::new("tool_catalog_invalid", message),
                    }
                }),
            ToolExecutorBinding::Mcp(tool) => {
                let targets = tool
                    .logical_targets(&raw_arguments)
                    .map_err(|error| ToolCatalogError::new(error.code, error.message))?;
                Ok(PreparedToolInput::Dynamic {
                    arguments: raw_arguments,
                    targets,
                })
            }
            ToolExecutorBinding::Browser(_) | ToolExecutorBinding::Desktop(_) => {
                let targets = browser_targets(self.tool_name(), &raw_arguments)?;
                Ok(PreparedToolInput::Dynamic {
                    arguments: raw_arguments,
                    targets,
                })
            }
            ToolExecutorBinding::Unavailable => Err(ToolCatalogError::new(
                "tool_blocked",
                "Execution dependency is unavailable.",
            )),
            ToolExecutorBinding::Container(_) => crate::container_tools::parse(raw_arguments)
                .map(|input| PreparedToolInput::Container {
                    input,
                    target: Value::Null,
                })
                .map_err(|message| ToolCatalogError {
                    code: "tool_input_invalid",
                    input_issues: Some(vec![ToolInputIssue::new(
                        "$",
                        "containerInput",
                        &message,
                        None,
                    )]),
                    message,
                }),
            ToolExecutorBinding::Document { .. } => documents::prepare(raw_arguments)
                .map(PreparedToolInput::Document)
                .map_err(|error| ToolCatalogError::new(error.code, error.message)),
            ToolExecutorBinding::Product(product) => {
                let targets = if is_setup(self.tool_name()) {
                    vec![product
                        .setup_target(self.tool_name(), &raw_arguments)
                        .map_err(|message| ToolCatalogError {
                            code: "tool_input_invalid",
                            input_issues: Some(vec![ToolInputIssue::new(
                                "$",
                                "pluginSetup",
                                &message,
                                None,
                            )]),
                            message,
                        })?]
                } else if let Some(target) = self.logical_target() {
                    vec![target.to_owned()]
                } else {
                    product_logical_targets(self.tool_name(), &raw_arguments)?
                };
                Ok(PreparedToolInput::Dynamic {
                    arguments: raw_arguments,
                    targets,
                })
            }
        }
    }

    pub(crate) fn invoke(
        &self,
        invocation_id: &str,
        input: PreparedToolInput,
        context: KernelToolExecutionContext,
        cleanup: &mut Option<crate::local_agent_cli::StopFailure>,
    ) -> Result<KernelToolExecutionResult, ToolCatalogError> {
        match (&self.entry().binding, input) {
            (ToolExecutorBinding::Artifact, PreparedToolInput::Dynamic { arguments, .. }) => {
                let result =
                    crate::artifact_resources::prepare(invocation_id, &arguments, &context);
                Ok(match result {
                    Ok(output) => KernelToolExecutionResult {
                        invocation_id: invocation_id.into(),
                        outcome: KernelToolExecutionOutcome::Completed,
                        output,
                        error: None,
                    },
                    Err(message) => KernelToolExecutionResult {
                        invocation_id: invocation_id.into(),
                        outcome: KernelToolExecutionOutcome::Failed,
                        output: Value::Null,
                        error: Some(KernelToolExecutionFailure {
                            code: "artifact_prepare_failed".into(),
                            message,
                        }),
                    },
                })
            }

            (
                ToolExecutorBinding::Container(adapter),
                PreparedToolInput::Container { input, target },
            ) => adapter
                .invoke(invocation_id, &input, &target, &context)
                .map_err(|error| ToolCatalogError::new("container_execution_failed", error)),
            (
                ToolExecutorBinding::Browser(binding),
                PreparedToolInput::Dynamic {
                    arguments: input, ..
                },
            ) => {
                let result = crate::browser_tools::execute(
                    binding,
                    self.tool_name(),
                    input,
                    &context,
                    invocation_id,
                );
                Ok(crate::browser_tools::execution_result(
                    invocation_id,
                    result,
                ))
            }
            (ToolExecutorBinding::Desktop(run), PreparedToolInput::Dynamic { arguments, .. }) => {
                Ok(crate::browser_tools::execution_result(
                    invocation_id,
                    run.execute(arguments, &context, invocation_id),
                ))
            }
            (ToolExecutorBinding::Document { renderer }, PreparedToolInput::Document(input)) => {
                let workspace_id = context.workspace_id.as_deref().ok_or_else(|| {
                    ToolCatalogError::new(
                        "workspace_binding_required",
                        "Document output requires a prepared workspace.",
                    )
                })?;
                let [target] = context.private_resolved_targets.as_slice() else {
                    return Err(ToolCatalogError::new(
                        "workspace_binding_invalid",
                        "Document output requires exactly one prepared destination.",
                    ));
                };
                let before = achbit_kernel_runtime::executors::capture_file_change_side(
                    std::path::Path::new(target),
                    &context,
                    0,
                    "before",
                );
                let result = renderer.render_document(
                    &input,
                    DocumentContext {
                        invocation_id,
                        workspace_id,
                        target: std::path::Path::new(target),
                        renderer: &renderer.executable,
                        cancelled: &|| context.cancellation.is_cancelled(),
                    },
                );
                Ok(match result {
                    Ok(mut output) => {
                        let error = archive_saved_document(
                            invocation_id,
                            &context,
                            std::path::Path::new(target),
                            &input.path,
                            before,
                            &mut output,
                        )
                        .err()
                        .map(|error| KernelToolExecutionFailure {
                            code: error.code.into(),
                            message: error.message,
                        });
                        KernelToolExecutionResult {
                            invocation_id: invocation_id.into(),
                            outcome: if error.is_some() {
                                KernelToolExecutionOutcome::Failed
                            } else {
                                KernelToolExecutionOutcome::Completed
                            },
                            output,
                            error,
                        }
                    }
                    Err(error) => KernelToolExecutionResult {
                        invocation_id: invocation_id.into(),
                        outcome: KernelToolExecutionOutcome::Failed,
                        output: Value::Null,
                        error: Some(KernelToolExecutionFailure {
                            code: error.code.into(),
                            message: error.message,
                        }),
                    },
                })
            }
            (ToolExecutorBinding::Builtin { executors, .. }, PreparedToolInput::Builtin(input)) => {
                let read_context = matches!(&input, KernelCanonicalInvocation::FsRead { .. })
                    .then(|| context.clone());
                executors
                    .invoke(
                        KernelToolInvocation {
                            id: invocation_id.to_string(),
                            input,
                        },
                        context,
                    )
                    .map(|result| match read_context {
                        Some(context) if result.output["content"].is_array() => {
                            crate::tool_images::archive_result_images(result, &context)
                        }
                        _ => result,
                    })
                    .or_else(|error| Ok(builtin_failure(invocation_id, error)))
            }
            (
                ToolExecutorBinding::Product(product),
                PreparedToolInput::Dynamic {
                    arguments: input, ..
                },
            ) => {
                let result = if is_setup(self.tool_name()) {
                    product.apply_setup(self.tool_name(), &input, &context.cancellation)
                } else {
                    product.call_with_execution(
                        self.tool_name(),
                        input,
                        &context.cancellation,
                        cleanup,
                    )
                };
                Ok(match result {
                    Ok(output) => KernelToolExecutionResult {
                        invocation_id: invocation_id.into(),
                        outcome: KernelToolExecutionOutcome::Completed,
                        output,
                        error: None,
                    },
                    Err(error) => KernelToolExecutionResult {
                        invocation_id: invocation_id.into(),
                        outcome: KernelToolExecutionOutcome::Failed,
                        output: Value::Null,
                        error: Some(KernelToolExecutionFailure {
                            code: error.code,
                            message: error.message,
                        }),
                    },
                })
            }
            (
                ToolExecutorBinding::Mcp(tool),
                PreparedToolInput::Dynamic {
                    arguments: input, ..
                },
            ) => tool
                .call(input, &context, cleanup)
                .map(|result| {
                    let error = result.failure.map(|failure| KernelToolExecutionFailure {
                        code: failure.code,
                        message: failure.message,
                    });
                    crate::tool_images::archive_result_images(
                        KernelToolExecutionResult {
                            invocation_id: invocation_id.into(),
                            outcome: if error.is_some() {
                                KernelToolExecutionOutcome::Failed
                            } else {
                                KernelToolExecutionOutcome::Completed
                            },
                            output: result.output,
                            error,
                        },
                        &context,
                    )
                })
                .or_else(|error| {
                    if error.code != "mcp_tool_cancelled" {
                        return Err(ToolCatalogError::new(error.code, error.message));
                    }
                    // MCP emits this code only before dispatch or after confirmed cleanup.
                    Ok(KernelToolExecutionResult {
                        invocation_id: invocation_id.into(),
                        outcome: KernelToolExecutionOutcome::Failed,
                        output: Value::Null,
                        error: Some(KernelToolExecutionFailure {
                            code: "tool_execution_cancelled".into(),
                            message: error.message,
                        }),
                    })
                }),
            _ => Err(ToolCatalogError::new(
                "tool_binding_mismatch",
                "Prepared input does not match its executor binding.",
            )),
        }
    }

    pub(crate) fn begin_attempt(&self) -> Result<PhysicalAttemptLease, ToolCatalogError> {
        self.snapshot.resources.acquire()?;
        Ok(PhysicalAttemptLease {
            snapshot: Arc::clone(&self.snapshot),
        })
    }
}

fn archive_saved_document(
    invocation_id: &str,
    context: &KernelToolExecutionContext,
    target: &std::path::Path,
    logical_path: &str,
    before: Value,
    output: &mut Value,
) -> Result<(), ToolCatalogError> {
    // The renderer supplies a live file descriptor. Publish it only once the fixed copy exists.
    let mut artifacts = output
        .as_object_mut()
        .expect("document result")
        .remove("artifacts")
        .expect("rendered document descriptor");
    let directory = context.output_directory.as_ref().ok_or_else(|| {
        ToolCatalogError::new(
            "artifact_storage_unavailable",
            "Document archive is unavailable.",
        )
    })?;
    let filename = target.file_name().ok_or_else(|| {
        ToolCatalogError::new("artifact_target_invalid", "Document filename is missing.")
    })?;
    let archived = directory.join(filename);
    std::fs::create_dir_all(directory)
        .and_then(|_| std::fs::copy(target, &archived))
        .map_err(|error| ToolCatalogError::new("artifact_archive_failed", error.to_string()))?;
    artifacts[0]["contentRef"] = json!(archived);
    artifacts[0]["contentMode"] = json!("fixed");
    artifacts[0]["uri"] = json!(format!("artifact://artifact:{invocation_id}"));
    output["artifacts"] = artifacts;
    let after = json!({"exists":true,"contentRef":archived,"sizeBytes":output["sizeBytes"]});
    let fact =
        achbit_kernel_runtime::executors::file_change_fact(context, logical_path, before, after)
            .map_err(|error| ToolCatalogError::new("file_change_failed", error.to_string()))?;
    output["fileChanges"] = json!([fact]);
    Ok(())
}

pub(crate) struct PhysicalAttemptLease {
    snapshot: Arc<ToolCatalogSnapshot>,
}

impl Drop for PhysicalAttemptLease {
    fn drop(&mut self) {
        // release caches the original disposal result. The next retire or final run release
        // reports it without changing this attempt's canonical effect outcome.
        let _ = self.snapshot.resources.release();
    }
}

fn browser_targets(name: &str, input: &Value) -> Result<Vec<String>, ToolCatalogError> {
    let text = |key: &str| {
        input[key]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                ToolCatalogError::new("tool_input_invalid", format!("{key} is required"))
            })
    };
    let object = input.as_object().ok_or_else(|| {
        ToolCatalogError::new("tool_input_invalid", "Browser arguments must be an object.")
    })?;
    if name == "browser.open" {
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "path" | "viewport"))
        {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "Only a workspace-relative path and optional viewport are accepted.",
            ));
        }
        return Ok(vec![text("path")?.into()]);
    }
    if name == "browser.observe" {
        if object.keys().any(|key| key != "previewId") {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "Only previewId is accepted.",
            ));
        }
        return Ok(vec![format!("browser:{}", text("previewId")?)]);
    }
    if name == "computer.control" {
        crate::browser_tools::validate_computer_input(input)
            .map_err(|error| ToolCatalogError::new("tool_input_invalid", error))?;
        return Ok(vec![format!(
            "computer:{}",
            input["app"].as_str().unwrap_or("desktop")
        )]);
    }
    if name == "browser.service" {
        if object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "action" | "serviceId" | "directory" | "command" | "args" | "url"
            )
        }) {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "Unsupported service argument.",
            ));
        }
        let action = text("action")?;
        if !matches!(action, "start" | "stop" | "list" | "status") {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "Unsupported service action.",
            ));
        }
        if action == "start" {
            text("command")?;
            text("directory")?;
            text("url")?;
            if input.get("args").is_some_and(|value| {
                !value
                    .as_array()
                    .is_some_and(|args| args.iter().all(Value::is_string))
            }) {
                return Err(ToolCatalogError::new(
                    "tool_input_invalid",
                    "args must be an array of strings.",
                ));
            }
        } else if action != "list" {
            text("serviceId")?;
        }
        return Ok(vec![format!(
            "browser:service:{}",
            input["serviceId"].as_str().unwrap_or(action)
        )]);
    }
    if name == "browser.capture" {
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "previewId" | "path"))
        {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "Unsupported capture argument.",
            ));
        }
        text("previewId")?;
        let path = text("path")?;
        if !path.to_ascii_lowercase().ends_with(".png") {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "Screenshot path must end in .png.",
            ));
        }
        return Ok(vec![path.into()]);
    }
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "action"
                | "viewport"
                | "previewId"
                | "url"
                | "filePath"
                | "serviceId"
                | "operation"
                | "selector"
                | "text"
                | "x"
                | "y"
        )
    }) {
        return Err(ToolCatalogError::new(
            "tool_input_invalid",
            "Unsupported browser argument.",
        ));
    }
    let action = text("action")?;
    if !matches!(
        action,
        "open"
            | "openSelf"
            | "setViewport"
            | "list"
            | "status"
            | "activate"
            | "navigate"
            | "reload"
            | "act"
            | "close"
            | "refreshInterface"
    ) {
        return Err(ToolCatalogError::new(
            "tool_input_invalid",
            "Unsupported browser action.",
        ));
    }
    if (input.get("viewport").is_some() && !matches!(action, "open" | "openSelf" | "setViewport"))
        || (action == "setViewport" && input.get("viewport").is_none())
    {
        return Err(ToolCatalogError::new(
            "tool_input_invalid",
            "viewport belongs to open/openSelf or setViewport; setViewport requires it.",
        ));
    }
    if matches!(action, "open" | "navigate") && !input["serviceId"].is_string() {
        if input["filePath"].is_string() {
            text("filePath")?;
        } else {
            text("url")?;
        }
    }
    if !matches!(action, "open" | "openSelf" | "list" | "refreshInterface") {
        text("previewId")?;
    }
    if action == "act" {
        let operation = text("operation")?;
        if !matches!(operation, "inspect" | "click" | "type" | "scroll") {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "Unsupported browser operation.",
            ));
        }
        if operation == "type" || (operation == "click" && input["selector"].is_string()) {
            text("selector")?;
        }
        for axis in ["x", "y"] {
            let required = operation == "click" && !input["selector"].is_string();
            if (required || input.get(axis).is_some())
                && !input[axis].as_f64().is_some_and(|value| {
                    value.is_finite() && (operation != "click" || value >= 0.0)
                })
            {
                return Err(ToolCatalogError::new(
                    "tool_input_invalid",
                    format!("{axis} must be a finite viewport coordinate"),
                ));
            }
        }
        if operation == "type" && !input["text"].is_string() {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "text is required",
            ));
        }
    }
    Ok(vec![format!(
        "browser:{}",
        input["previewId"].as_str().unwrap_or("pages")
    )])
}

fn product_logical_targets(name: &str, input: &Value) -> Result<Vec<String>, ToolCatalogError> {
    if name == "plugin.search" {
        return Ok(vec!["plugin-catalog".into()]);
    }
    if name == "session.read" && input["view"] == "search" {
        if input.get("sessionId").is_some()
            || input["query"].as_str().is_none_or(|s| s.trim().is_empty())
        {
            return Err(ToolCatalogError::new(
                "tool_input_invalid",
                "search requires query and no sessionId",
            ));
        }
        return Ok(vec!["session-history:authorized".into()]);
    }
    let field = if name == "session.read" {
        "sessionId"
    } else {
        "name"
    };
    let id = input
        .get(field)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            ToolCatalogError::new("tool_input_invalid", format!("{field} is required"))
        })?;
    Ok(vec![if name == "session.read" {
        id.to_string()
    } else {
        format!("skill:{id}")
    }])
}

fn possible_effects(
    effect_class: Option<ToolEffectClass>,
    scope: CatalogEffectScope,
) -> Vec<&'static str> {
    match scope {
        CatalogEffectScope::LocalRead => vec!["localRead"],
        CatalogEffectScope::WorkspaceRead => vec!["workspaceRead"],
        CatalogEffectScope::WorkspaceMutation => vec!["workspaceMutation"],
        CatalogEffectScope::Process => vec!["process", "workspaceMutation", "external"],
        CatalogEffectScope::Network => match effect_class {
            Some(ToolEffectClass::Mutation) => vec!["network", "external"],
            _ => vec!["network"],
        },
        CatalogEffectScope::External => vec!["external"],
    }
}

fn availability_name(availability: ToolAvailability) -> &'static str {
    match availability {
        ToolAvailability::Callable => "callable",
        ToolAvailability::Blocked => "blocked",
    }
}

fn rollback_installation(
    mut failure: ToolCatalogError,
    disposers: Vec<ExactDisposer>,
) -> ToolCatalogError {
    for dispose in disposers.into_iter().rev() {
        if let Err(error) = dispose() {
            failure.message.push_str(&format!(
                ". Initialization rollback cleanup failed {}: {}",
                error.code, error.message
            ));
        }
    }
    failure
}

fn validate_ref(field: &str, value: &str) -> Result<(), ToolCatalogError> {
    if value.is_empty() || value.len() > 192 || value.chars().any(char::is_control) {
        return Err(ToolCatalogError::new(
            "tool_catalog_identity_invalid",
            format!("Invalid identifier in {field}."),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
