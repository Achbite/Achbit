//! Use the selected interpreter and the production policy compiler, environment,
//! runner and reaper. Never bind a user's workspace, home or package cache.
use super::*;

pub(crate) fn probe_workspace_shell(
    shell: &ShellProgram,
    execution_path: &str,
) -> Result<(), String> {
    let scope = new_process_scope_id();
    let mut fixture = AgentShellTempDir::create(None, &scope).map_err(|error| error.to_string())?;
    let result = check(&fixture, shell, execution_path);
    combine_shell_results(result, fixture.cleanup())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn check(
    fixture: &AgentShellTempDir,
    shell: &ShellProgram,
    execution_path: &str,
) -> KernelResult<()> {
    let base = fixture.path();
    let scope = fixture.scope.as_str();
    let project = base.join("project");
    let output = project.join("allowed");
    let scratch = base.join("scratch");
    let home = base.join("home");
    let sentinel = project.join("read-only.txt");
    let fixture_error =
        |e: std::io::Error| KernelError::Other(format!("Sandbox check fixture: {e}"));
    for directory in [&output, &scratch, &home] {
        fs::create_dir_all(directory).map_err(fixture_error)?;
    }
    // Start from an existing, host-writable file (not ENOENT or a Unix mode denial).
    fs::write(&sentinel, "before\n")
        .and_then(|()| fs::write(&sentinel, "expected\n"))
        .map_err(fixture_error)?;
    let mut files = crate::file_access::FileAccessScope::workspace(&project)?;
    files.read.extend(
        crate::shell_environment::unix_runtime_read_roots(&shell.executable)
            .map_err(fixture_error)?,
    );
    files.home = Some(home.clone());
    files.write = vec![
        WorkspaceWriteTarget {
            path: home,
            directory: true,
        },
        WorkspaceWriteTarget {
            path: output.clone(),
            directory: true,
        },
    ];
    let context = KernelToolExecutionContext {
        output_directory: Some(base.join("archive")),
        workspace_root: Some(project.to_string_lossy().into_owned()),
        workspace_id: Some("sandbox-health-check".into()),
        private_resolved_targets: vec![project.to_string_lossy().into_owned()],
        workspace_write_targets: None,
        file_access: files,
        cancellation: Default::default(),
        progress: Default::default(),
    };
    // Bash builtins: the negative check cannot pass just because an external utility is missing.
    const SCRIPT: &str = r#"IFS= read -r line < read-only.txt && printf '%s\n' "$line" > allowed/proof || exit 21
if (printf 'changed\n' > read-only.txt); then exit 22; fi
exit 0"#;
    let input = KernelToolRegistry::new()
        .canonicalize(
            &shell.tool,
            serde_json::json!({ "command": SCRIPT, "timeout": 5 }),
        )
        .map_err(|e| KernelError::Other(e.to_string()))?;
    // Bypass only the probe gate (which would reacquire the cache lock), not the runner.
    let result = invoke_shell_in_temp(
        KernelToolInvocation {
            id: scope.into(),
            input,
        },
        context,
        Some(shell),
        Some(execution_path),
        fixture,
        &scratch,
        LaunchPurpose::HealthCheck,
        &mut Trace::native(false),
    )?;
    if fs::read(&sentinel).map_err(fixture_error)? != b"expected\n" {
        return Err(KernelError::Other(
            "Sandbox isolation check failed: the read-only sample changed".into(),
        ));
    }
    if result.output["success"] != true {
        return Err(KernelError::Other(format!(
            "Sandbox selected-shell check failed (exit {}): {}",
            result.output["exitCode"],
            result
                .error
                .as_ref()
                .map(|e| e.message.as_str())
                .unwrap_or("no exit evidence")
        )));
    }
    let proof = fs::read(output.join("proof")).map_err(|e| {
        KernelError::Other(format!("Selected shell returned success but the allowed-write sample could not be verified: {e}"))
    })?;
    if proof != b"expected\n" {
        return Err(KernelError::Other(
            "Sandbox selected-shell check did not prove the allowed read and write".into(),
        ));
    }
    Ok(())
}
