//! Documents keeps its original workspace-write and artifact contract. The
//! approved process receives only Typst source or a named static reference.
use super::{CliClient, KernelToolExecutionContext, NativeBinding, NativeExecutable};
use crate::{managed_plugins, session_service::SessionServiceError};
use achbit_first_party_tools::{
    documents::{self, DocumentContext, DocumentInput},
    ToolError,
};
use achbit_host_connection::plugin_artifact::NativePlugin;
use achbit_kernel_runtime::executors::KernelCancellationToken;
use serde_json::{json, Value};
use std::process::Command;

impl NativeExecutable {
    pub(crate) fn documents() -> Result<Option<Self>, String> {
        let plugin = NativePlugin::Documents;
        Ok(Self::from_selection(
            plugin,
            managed_plugins::selection(plugin)?,
            &crate::local_agent_first_party_plugins::provider_binary()?,
        ))
    }

    pub(crate) fn is_independent(&self) -> bool {
        matches!(self.binding, NativeBinding::Installed { .. })
    }

    pub(crate) fn render_document(
        &self,
        input: &DocumentInput,
        context: DocumentContext<'_>,
    ) -> Result<Value, ToolError> {
        let denied = |message| ToolError::new("document_renderer_unavailable", message);
        let image = if input.needs_renderer() {
            self.binding
                .image(&self.executable)
                .map_err(|error| denied(error.message))?
        } else {
            None
        };
        let command = match &image {
            Some(image) => image.command(),
            None => Command::new(&self.executable),
        };
        documents::render_bound(input, context, command, || {
            let guard = managed_plugins::launch_guard().map_err(denied)?;
            self.binding.authorize(&self.executable).map_err(denied)?;
            Ok(guard)
        })
    }
}

pub(crate) fn has_document_guide() -> bool {
    matches!(
        managed_plugins::selection(NativePlugin::Documents),
        Ok(managed_plugins::Selection::Installed { .. })
    ) && managed_plugins::enabled(NativePlugin::Documents).unwrap_or(false)
}

#[path = "../../../../plugins/native-support/document_guide.rs"]
mod document_guide;

fn guide_path(path: &str) -> bool {
    macro_rules! declared {
        ($($name:literal,)*) => {matches!(path, $($name)|*)};
    }
    document_guide::document_guide_paths!(declared)
}

pub(crate) fn read_document_guide(
    prepared: Option<&NativeExecutable>,
    path: &str,
    cancellation: &KernelCancellationToken,
    cleanup: &mut Option<super::StopFailure>,
) -> Result<String, SessionServiceError> {
    let unavailable = |message: &str| SessionServiceError::new("skill_resource_not_found", message);
    if !guide_path(path) {
        return Err(unavailable("Unknown Documents guide path"));
    }
    // The prepared view already owns the selected lease. Never resolve
    // a newly installed release from a previous read-only tool view.
    let Some(bound) = prepared.filter(|bound| bound.is_independent()).cloned() else {
        return Err(unavailable("Independent Documents plugin is unavailable."));
    };
    let client = CliClient {
        command: bound
            .executable
            .into_os_string()
            .into_string()
            .map_err(|_| unavailable("Documents path is not UTF-8"))?,
        args: vec!["--read-skill".into()],
        reader: Some(bound.binding),
        entry: None,
    };
    let context = KernelToolExecutionContext {
        output_directory: None,
        workspace_root: None,
        workspace_id: None,
        private_resolved_targets: Vec::new(),
        workspace_write_targets: Some(Vec::new()),
        file_access: Default::default(),
        cancellation: cancellation.clone(),
        progress: Default::default(),
    };
    let result = client
        .call("skill.read", json!({"path":path}), None, &context, cleanup)
        .map_err(|error| SessionServiceError::new(error.code, error.message))?;
    if let Some(error) = result.failure {
        return Err(SessionServiceError::new(error.code, error.message));
    }
    result.output["text"]
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= 512 * 1024)
        .map(str::to_owned)
        .ok_or_else(|| unavailable("Invalid Documents guide"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_guide_allows_only_declared_files() {
        for path in [
            "../SKILL.md",
            "/tmp/SKILL.md",
            "assets/../SKILL.md",
            "unknown",
            "--render-pdf",
        ] {
            assert_eq!(
                read_document_guide(None, path, &Default::default(), &mut None)
                    .unwrap_err()
                    .message,
                "Unknown Documents guide path"
            );
        }
        assert!(guide_path("assets/document.typ"));
        assert_eq!(
            read_document_guide(None, "SKILL.md", &Default::default(), &mut None)
                .unwrap_err()
                .message,
            "Independent Documents plugin is unavailable."
        );
    }
}
