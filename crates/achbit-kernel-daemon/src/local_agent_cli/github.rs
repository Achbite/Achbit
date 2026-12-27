//! The subprocess proposes a scoped operation. Only the Host can spend it.
//! A receipt for a write is final and never goes through plugin code again.
use super::*;
use achbit_first_party_tools::{
    github_account,
    github_request::{self, Reply},
    ToolError,
};
use achbit_host_connection::{plugin_artifact::NativePlugin, UserDirectories};

impl NativeBinding {
    pub(super) fn github(&self) -> bool {
        matches!(
            self,
            Self::Bundled {
                plugin: NativePlugin::Github,
                ..
            } | Self::Installed {
                plugin: NativePlugin::Github,
                ..
            }
        )
    }
}

impl CliClient {
    pub(super) fn github_call(
        &self,
        binding: &NativeBinding,
        name: &str,
        arguments: Value,
        context: &KernelToolExecutionContext,
        cleanup: &mut Option<StopFailure>,
    ) -> Result<McpToolCallResult, McpRuntimeError> {
        let plan = self.run_process(
            name,
            arguments.clone(),
            Some(json!({"phase":"github.plan.v1"})),
            context,
            cleanup,
        )?;
        if plan.failure.is_some() {
            return Ok(plan);
        }
        if cleanup.is_some() {
            return Err(McpRuntimeError::new(
                "github_plan_cleanup_failed",
                "GitHub planner did not close cleanly. No request was sent.",
            ));
        }
        let dirs = UserDirectories::resolve().map_err(|error| {
            McpRuntimeError::new("plugin_directory_unavailable", error.to_string())
        })?;
        let account = github_account::binding_path(&dirs.config_dir);
        let authorize = || {
            if context.cancellation.is_cancelled() {
                return Err(ToolError::new("tool_cancelled", "GitHub call cancelled"));
            }
            let revoked = |message| ToolError::new("native_plugin_unavailable", message);
            let _guard = crate::managed_plugins::launch_guard().map_err(revoked)?;
            binding
                .authorize(std::path::Path::new(&self.command))
                .map_err(revoked)
        };
        let invoke =
            || github_request::execute(name, &arguments, &plan.output, Some(&account), &authorize);
        // reqwest's blocking client must never run on an async runtime thread.
        let reply = if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|scope|scope.spawn(invoke).join()).map_err(|_|McpRuntimeError::new("github_request_unconfirmed","The Host request did not finish. Check the remote state before retrying a write."))?
        } else {
            invoke()
        };
        match reply {
            Ok(Reply::Projection(data)) => self.run_process(
                name,
                arguments,
                Some(json!({"phase":"github.project.v1","response":data})),
                context,
                cleanup,
            ),
            Ok(Reply::Receipt(output)) => Ok(McpToolCallResult {
                output,
                failure: None,
            }),
            Err(error) => Ok(McpToolCallResult {
                output: json!({"error":{"code":error.code,"message":error.message}}),
                failure: Some(McpToolCallFailure {
                    code: error.code.into(),
                    message: error.message,
                }),
            }),
        }
    }
}
