use super::*;

/// Check the selected Windows shell through the same workspace launch, script,
/// environment and cleanup path as a tool call, without accessing a project.
pub(crate) fn probe_workspace_shell(
    shell: &ShellProgram,
    execution_path: &str,
    backend: &'static str,
) -> Result<(), String> {
    let scope = new_process_scope_id();
    let mut temporary =
        AgentShellTempDir::create(None, &scope).map_err(|error| error.to_string())?;
    let result = (|| {
        let root = temporary.path();
        let mut files = crate::file_access::FileAccessScope::workspace(root)?;
        files.sandbox_backend = Some(backend.into());
        let mut runtime_roots = std::env::split_paths(OsStr::new(execution_path))
            .filter(|path| path.is_absolute() && path.is_dir())
            .collect::<Vec<_>>();
        runtime_roots.extend(crate::shell_environment::windows_runtime_read_roots(
            &shell.executable,
        ));
        files.read.extend(runtime_roots.iter().cloned());
        files.best_effort_read = runtime_roots;
        files.home = Some(root.to_path_buf());
        let context = KernelToolExecutionContext {
            output_directory: Some(root.join("output")),
            workspace_root: Some(root.to_string_lossy().into_owned()),
            workspace_id: Some("shell-startup-check".into()),
            private_resolved_targets: vec![root.to_string_lossy().into_owned()],
            workspace_write_targets: None,
            file_access: files,
            cancellation: Default::default(),
            progress: Default::default(),
        };
        let input = KernelToolRegistry::new()
            .canonicalize(
                &shell.tool,
                serde_json::json!({"command":crate::workspace_sandbox::diagnostics::windows_program::probe_command(&shell.tool),"timeout":5}),
            )
            .map_err(|error| KernelError::Other(error.to_string()))?;
        let result = invoke_shell_in_temp(
            KernelToolInvocation {
                id: scope.clone(),
                input,
            },
            context,
            Some(shell),
            Some(execution_path),
            &temporary,
            root,
            // Windows certifies startup with its ordinary workspace environment,
            // including runtime variables required by the selected dialect.
            LaunchPurpose::Command,
            &mut Trace::prepared(backend, false),
        )?;
        crate::workspace_sandbox::diagnostics::windows_program::verify_probe(&result)
            .map_err(KernelError::Other)
    })();
    combine_shell_results(result, temporary.cleanup())
        .map(|((), ())| ())
        .map_err(|error| error.to_string())
}
