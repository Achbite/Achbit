use super::admission::{authority_covers, plan_operation_covers};
use super::*;

pub(super) const SHELL_TOOL: &str = if cfg!(windows) { "powershell" } else { "bash" };

struct CurrentWorkspace(WorkspaceAccess);

impl WorkspaceResolverPort for CurrentWorkspace {
    fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
        Ok(ResolvedWorkspace {
            root: std::env::current_dir().unwrap().to_string_lossy().into(),
            access: self.0.clone(),
        })
    }
}

fn fixture_shell() -> achbit_kernel_runtime::shell_environment::ShellProgram {
    let (executable, dialect) = if cfg!(windows) {
        ("pwsh.exe", "powershell7")
    } else {
        ("bash", "bash")
    };
    achbit_kernel_runtime::shell_environment::ShellProgram {
        tool: SHELL_TOOL.into(),
        executable: executable.into(),
        dialect: dialect.into(),
    }
}

pub(super) fn kernel_with_request(
    resolver: Arc<dyn WorkspaceResolverPort>,
    tool_name: &str,
    input: Value,
) -> (LocalAgentKernel, LocalToolExecutionRequest, Value) {
    kernel_with_product_tools(
        resolver,
        tool_name,
        input,
        crate::local_agent_product_tools::test_product_tools(),
    )
}

pub(super) fn enable_manual_plan(kernel: &LocalAgentKernel, request: &LocalToolExecutionRequest) {
    kernel.journal.append(&json!({
        "type": "session.permissions.updated", "sessionId": request.session_id,
        "payload": {"commandId":"explicit-manual-plan","patches":{"agent.permissions.workspaceMutation":"plan"}}
    })).unwrap();
}

fn kernel_with_product_tools(
    resolver: Arc<dyn WorkspaceResolverPort>,
    tool_name: &str,
    input: Value,
    product: Arc<crate::local_agent_product_tools::ProductTools>,
) -> (LocalAgentKernel, LocalToolExecutionRequest, Value) {
    kernel_with_executor(
        resolver,
        tool_name,
        input,
        product,
        KernelExecutorConfig::default(),
    )
}

fn kernel_with_executor(
    resolver: Arc<dyn WorkspaceResolverPort>,
    tool_name: &str,
    input: Value,
    product: Arc<crate::local_agent_product_tools::ProductTools>,
    config: KernelExecutorConfig,
) -> (LocalAgentKernel, LocalToolExecutionRequest, Value) {
    let bindings = json!([{"workspaceId":"workspace:test", "displayName":"Fixture"}]);
    kernel_with_workspaces(resolver, tool_name, input, product, config, bindings)
}

pub(super) fn kernel_with_workspaces(
    resolver: Arc<dyn WorkspaceResolverPort>,
    tool_name: &str,
    input: Value,
    product: Arc<crate::local_agent_product_tools::ProductTools>,
    config: KernelExecutorConfig,
    bindings: Value,
) -> (LocalAgentKernel, LocalToolExecutionRequest, Value) {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:reject", "Input rejection", &bindings, None, None)
        .unwrap();
    let mut kernel =
        LocalAgentKernel::open(Path::new(":memory:"), journal.clone(), resolver).unwrap();
    // An in-memory record store has no sibling directory; ":memory:.outputs" is
    // a relative path on Unix and an invalid file name on Windows.
    let output = tempfile::Builder::new()
        .prefix("kernel-test-outputs-")
        .tempdir()
        .unwrap();
    kernel.output_root = output.path().to_owned();
    kernel._fixture_output = Some(Arc::new(output));
    let generation = LocalAgentKernel::prepare_generation(
        "extension:test",
        config,
        Arc::new(achbit_kernel_runtime::executors::EmptySecretProvider),
        McpRuntime::default(),
        LocalAgentPermissionPolicy::from_settings(&json!({})).unwrap(),
        &Default::default(),
        false,
        product,
    )
    .unwrap();
    let catalog = kernel
        .bind_run_catalog(
            PrepareToolCatalogRequest::new("session:reject", "run:reject", "extension:test"),
            generation,
        )
        .unwrap();
    let tools = catalog["tools"].as_array().unwrap();
    let binding =
        tools.iter().find(|tool| tool["name"] == tool_name).unwrap()["toolBindingRef"].clone();
    let mut aliases: Vec<Value> = tools.iter().filter(|tool| tool["availability"] == "callable").map(|tool| json!({"canonicalName":tool["name"],"wireName":tool["name"].as_str().unwrap().replace('.', "_")})).collect();
    aliases.extend([
        json!({"canonicalName":"interaction.request","wireName":"interaction_request"}),
        json!({"canonicalName":"plan.publish","wireName":"plan_publish"}),
    ]);
    journal.append(&json!({
        "type":"run.started", "sessionId":"session:reject", "runId":"run:reject",
        "payload":{"inputMessageId":"message:reject", "workspaceBindings":bindings,
            "runtimeSnapshot":{
                "agentCapabilities":{"messaging":true,"continuation":true,"delegation":true},
                "permissions":crate::settings_api::permission_settings(&json!({})),
                "contextManagement":{"enabled":false,"thresholdTokens":500_000},
                "runRuntimeSnapshotRef":"runtime:test", "extensionGenerationRef":"extension:test",
                "kernelCatalogSnapshotRef":catalog["kernelCatalogSnapshotRef"],
                "provider":{"providerRuntimeRef":"provider:test", "profileId":"profile:test", "contextWindowTokens":4096, "maxOutputTokens":512, "apiSurface":"chatCompletions", "hostedWebSearch":"none"},
                "webSearch":{"owner":"unavailable"}, "environment":{"os":"fixture","arch":"fixture","locale":null,"responseLanguage":null,"userShell":null,"executionTarget":{"kind":"native"},"shell":fixture_shell(),"executionPath":"fixture-bin","shellAvailable":true,"workspaceShellSupported":true,"developerCommands":[]}, "instructions":[], "tools":tools,
                "toolPromptContributions":[], "providerToolAliases":aliases,
                "selectedPlugins":{"catalogRevision":"plugins:test","plugins":[]}
            }}
    })).unwrap();
    let request: LocalToolExecutionRequest = serde_json::from_value(json!({
        "schemaVersion":KERNEL_REQUEST_VERSION, "type":"tool.execute", "requestId":"request:reject", "sessionId":"session:reject", "runId":"run:reject",
        "extensionGenerationRef":"extension:test", "kernelCatalogSnapshotRef":catalog["kernelCatalogSnapshotRef"],
        "toolBindingRef":binding, "callId":"call:reject", "attemptId":"attempt:reject", "toolName":tool_name,
        "workspaceBindings":bindings.as_array().unwrap().iter().map(|binding| binding["workspaceId"].clone()).collect::<Vec<_>>(), "input":input
    })).unwrap();
    (kernel, request, catalog)
}

mod batch_reads;
mod deleted_resources;
mod execution;
mod plans;
mod processes;
mod recovery;
