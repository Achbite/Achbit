//! Platform implementations of the existing workspace Shell policy.
pub(crate) mod diagnostics;
use achbit_kernel_abi::{KernelError, KernelResult};
use serde::{Deserialize, Serialize};
#[cfg(any(target_os = "linux", target_os = "macos", windows, test))]
use std::path::Path;
#[cfg(any(target_os = "linux", windows, test))]
use std::path::PathBuf;

pub fn validate_backend_id(id: &str) -> Result<(), String> {
    #[cfg(all(windows, feature = "windows-mxc"))]
    if id == windows_mxc::ID {
        return Ok(());
    }
    if matches!(
        id,
        "platform-default" | "windows-lpac" | "sandbox-exec" | "bubblewrap"
    ) {
        Ok(())
    } else {
        Err(format!("sandbox_backend_unknown:{id}"))
    }
}

pub fn native_backend_id() -> &'static str {
    if cfg!(windows) {
        "windows-lpac"
    } else if cfg!(target_os = "macos") {
        "sandbox-exec"
    } else if cfg!(target_os = "linux") {
        "bubblewrap"
    } else {
        "unavailable"
    }
}

/// A backend owns the entire launch/wait/cancel/cleanup sequence. Windows LPAC
/// cannot be represented as an ordinary Command without losing its token checks.
pub struct SandboxProcessRequest<'a> {
    pub invocation: crate::executors::KernelToolInvocation,
    pub context: crate::executors::KernelToolExecutionContext,
    pub shell: Option<&'a crate::shell_environment::ShellProgram>,
    pub execution_path: Option<&'a str>,
    pub temporary_root: Option<&'a std::path::Path>,
}

pub trait SandboxBackend: Send + Sync {
    fn id(&self) -> &str;
    fn probe(&self) -> SandboxStatus;
    /// Check the already admitted request, without executing it or changing its
    /// grants. Backends with per-launch enforcement must check the real process
    /// in execute even if their environment probe succeeded.
    fn check_support(
        &self,
        _request: &SandboxProcessRequest<'_>,
        _environment_revision: u64,
    ) -> Result<(), String> {
        self.probe().require(self.id())
    }
    fn execute(
        &self,
        request: SandboxProcessRequest<'_>,
    ) -> achbit_kernel_abi::KernelResult<crate::executors::KernelToolExecutionResult>;
}

pub struct SandboxBackendRegistry {
    backends: Vec<Box<dyn SandboxBackend>>,
}

impl std::fmt::Debug for SandboxBackendRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_list()
            .entries(self.backends.iter().map(|backend| backend.id()))
            .finish()
    }
}

impl SandboxBackendRegistry {
    pub(crate) fn execute(
        &self,
        request: SandboxProcessRequest<'_>,
        environment_revision: u64,
    ) -> KernelResult<crate::executors::KernelToolExecutionResult> {
        use diagnostics::{Phase, Trace};
        let files = &request.context.file_access;
        let selected = files
            .sandbox_backend
            .as_deref()
            .unwrap_or("platform-default");
        let backend = self.resolve(selected).map_err(|error| {
            if cfg!(any(windows, target_os = "macos")) {
                Trace::selected(selected, files.network_access).error(error)
            } else {
                error
            }
        })?;
        if let Err(reason) = backend.check_support(&request, environment_revision) {
            let mut trace = Trace::selected(backend.id(), files.network_access);
            trace.at(Phase::Resolve, "healthCheck");
            return Err(trace.error(unavailable(
                request.invocation.input.tool_id().as_str(),
                format!(
                    "Workspace command not launched: selected environment check failed: {reason}"
                ),
            )));
        }
        backend.execute(request)
    }

    pub fn new(backends: Vec<Box<dyn SandboxBackend>>) -> Result<Self, String> {
        let mut ids = std::collections::BTreeSet::new();
        for backend in &backends {
            if backend.id().is_empty()
                || backend.id() == "platform-default"
                || !ids.insert(backend.id().to_string())
            {
                return Err("sandbox_backend_duplicate_or_invalid".into());
            }
        }
        Ok(Self { backends })
    }

    pub fn resolve(&self, id: &str) -> achbit_kernel_abi::KernelResult<&dyn SandboxBackend> {
        let id = if id == "platform-default" {
            native_backend_id()
        } else {
            id
        };
        self.backends
            .iter()
            .find(|backend| backend.id() == id)
            .map(|backend| backend.as_ref())
            .ok_or_else(|| achbit_kernel_abi::KernelError::Structured {
                code: "sandbox_backend_unavailable",
                stage: "execution",
                message: format!(
                    "Sandbox backend {id} is not registered for this execution environment."
                ),
                details: serde_json::json!({"backendId":id}),
            })
    }
}

impl Default for SandboxBackendRegistry {
    fn default() -> Self {
        Self {
            backends: vec![
                Box::new(NativeSandboxBackend),
                #[cfg(all(windows, feature = "windows-mxc"))]
                Box::new(windows_mxc::Backend),
            ],
        }
    }
}

struct NativeSandboxBackend;
impl SandboxBackend for NativeSandboxBackend {
    fn id(&self) -> &str {
        native_backend_id()
    }
    fn probe(&self) -> SandboxStatus {
        probe()
    }
    fn check_support(
        &self,
        request: &SandboxProcessRequest<'_>,
        _environment_revision: u64,
    ) -> Result<(), String> {
        if !cfg!(windows) && request.context.file_access.git_tag_grant.is_some() {
            return Err("This sandbox cannot enforce a Windows one-call Git tag grant.".into());
        }
        #[cfg(target_os = "macos")]
        {
            let shell = request.shell.ok_or("Prepared shell is missing")?;
            let path = request
                .execution_path
                .ok_or("Prepared execution PATH is missing")?;
            if shell.tool != request.invocation.input.tool_id().as_str() {
                return Err("Shell does not match the prepared execution environment".into());
            }
            probe_for_revision(_environment_revision, shell, path).require(self.id())?;
        }
        // LPAC verifies the actual suspended token and grants on each call.
        // Bubblewrap sets up namespaces for the actual command. Preserve their
        // native errors rather than substituting a cached environment warning.
        Ok(())
    }
    fn execute(
        &self,
        request: SandboxProcessRequest<'_>,
    ) -> achbit_kernel_abi::KernelResult<crate::executors::KernelToolExecutionResult> {
        crate::executors::execute_workspace_shell(request)
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(any(target_os = "macos", all(unix, test)))]
mod macos;
/// Fixed across the workspace launcher, both guardians and Debug Git. Each
/// consumer still owns its own policy. Never resolve the launcher on PATH.
#[cfg(unix)]
pub const MACOS_SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
#[cfg(windows)]
pub mod windows;
#[cfg(all(windows, feature = "windows-mxc"))]
pub(crate) mod windows_mxc;
#[cfg(any(windows, test))]
mod windows_policy;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxStatus {
    pub backend: String,
    pub available: bool,
    pub reason: Option<String>,
}

impl SandboxStatus {
    fn require(self, selected: &str) -> Result<(), String> {
        if self.backend != selected {
            return Err(format!(
                "Check reported backend {} instead of {selected}",
                self.backend
            ));
        }
        if !self.available {
            return Err(self.reason.unwrap_or_else(|| "unconfirmed".into()));
        }
        Ok(())
    }

    pub(crate) fn observed(backend: &str, result: Result<(), String>) -> Self {
        Self {
            backend: backend.into(),
            available: result.is_ok(),
            reason: result.err(),
        }
    }
}

struct ShellProbe {
    #[cfg(target_os = "macos")]
    programs: [macos::Executable; 2],
    revision: u64,
    shell: crate::shell_environment::ShellProgram,
    execution_path: String,
    status: SandboxStatus,
}

static PROBED: std::sync::Mutex<Option<ShellProbe>> = std::sync::Mutex::new(None);

/// The support check starts a real sandboxed process. Settings reads and new runs
/// reuse its result until the environment, Darwin executables or setup changes.
pub fn probe_for_revision(
    revision: u64,
    shell: &crate::shell_environment::ShellProgram,
    execution_path: &str,
) -> SandboxStatus {
    probe_for_backend(native_backend_id(), revision, shell, execution_path)
}

pub fn probe_for_backend(
    backend: &'static str,
    revision: u64,
    shell: &crate::shell_environment::ShellProgram,
    execution_path: &str,
) -> SandboxStatus {
    if backend != native_backend_id() {
        if let Err(error) = SandboxBackendRegistry::default().resolve(backend) {
            return SandboxStatus::observed(backend, Err(error.to_string()));
        }
    }
    let mut probed = PROBED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    #[cfg(target_os = "macos")]
    let programs = match macos::probe_programs(&shell.executable) {
        Ok(programs) => programs,
        Err(reason) => {
            *probed = None;
            return SandboxStatus::observed(native_backend_id(), Err(reason));
        }
    };
    if let Some(cached) = probed.as_ref() {
        #[cfg(target_os = "macos")]
        let current = cached.programs == programs;
        #[cfg(not(target_os = "macos"))]
        let current = true;
        if current
            && cached.status.backend == backend
            && cached.revision == revision
            && cached.shell == *shell
            && cached.execution_path == execution_path
        {
            return cached.status.clone();
        }
    }
    // This process-local cache cannot survive a binary/embedded policy update.
    #[cfg(any(windows, target_os = "macos"))]
    let status = SandboxStatus::observed(
        backend,
        crate::executors::probe_workspace_shell(
            shell,
            execution_path,
            #[cfg(windows)]
            backend,
        ),
    );
    #[cfg(not(any(windows, target_os = "macos")))]
    let status = probe();
    #[cfg(target_os = "macos")]
    if macos::probe_programs(&shell.executable).as_ref() != Ok(&programs) {
        *probed = None;
        return SandboxStatus::observed(
            native_backend_id(),
            Err(status.reason.unwrap_or_else(|| {
                "The selected shell or sandbox launcher changed during the isolation check.".into()
            })),
        );
    }
    *probed = Some(ShellProbe {
        #[cfg(target_os = "macos")]
        programs,
        revision,
        shell: shell.clone(),
        execution_path: execution_path.into(),
        status: status.clone(),
    });
    status
}

/// Forget the cached support check, e.g. after an explicit setup request.
pub fn invalidate_probe() {
    *PROBED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Capture at an environment boundary, never per LLM/tool round.
pub fn probe() -> SandboxStatus {
    #[cfg(target_os = "linux")]
    {
        linux::probe()
    }
    #[cfg(windows)]
    {
        windows::probe()
    }
    #[cfg(target_os = "macos")]
    {
        let selected = crate::shell_environment::discover("bash").and_then(|shell| {
            crate::shell_environment::resolved_agent_shell_path().map(|path| (shell, path))
        });
        match selected {
            Ok((shell, path)) => probe_for_revision(0, &shell, &path.to_string_lossy()),
            Err(error) => SandboxStatus::observed(native_backend_id(), Err(error.to_string())),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        SandboxStatus::observed(
            "unavailable",
            Err("Workspace Shell is not implemented on this platform.".into()),
        )
    }
}

pub(crate) fn unavailable(tool: &str, message: impl Into<String>) -> KernelError {
    KernelError::Structured {
        code: if tool == "powershell" {
            "powershell_workspace_sandbox_unavailable"
        } else {
            "bash_workspace_sandbox_unavailable"
        },
        stage: "execution",
        message: message.into(),
        details: serde_json::json!({"toolId": tool}),
    }
}

/// All backends use positive write grants. A writable ancestor cannot exclude a
/// protected subtree on every platform; require a narrower scope before launch.
/// Explicit resource grants within a protected tree remain scoped exceptions.
#[cfg(any(target_os = "linux", target_os = "macos", windows, test))]
pub(crate) fn validate_write_scope(
    root: &Path,
    mode: &str,
    targets: Option<&[crate::executors::WorkspaceWriteTarget]>,
    temporary: &Path,
    files: &crate::file_access::FileAccessScope,
) -> KernelResult<()> {
    let mut writes = vec![temporary];
    if mode == "write" {
        match targets {
            Some(targets) => writes.extend(targets.iter().map(|target| target.path.as_path())),
            None => writes.push(root),
        }
    }
    writes.extend(files.write.iter().map(|target| target.path.as_path()));
    writes.extend(files.home.as_deref());
    files.validate_sandbox_write_roots(writes)
}

/// Directory grants may create the authorized output directory. File grants do
/// not implicitly authorize creating or renaming entries in their parent.
#[cfg(any(target_os = "linux", windows, test))]
pub(crate) fn writable_paths(
    root: &Path,
    mode: &str,
    targets: Option<&[crate::executors::WorkspaceWriteTarget]>,
) -> KernelResult<Vec<PathBuf>> {
    if mode == "read" {
        return Ok(Vec::new());
    }
    let Some(targets) = targets else {
        return Ok(vec![root.to_path_buf()]);
    };
    targets.iter().map(|target| {
        if target.directory {
            std::fs::create_dir_all(&target.path).map_err(|error| KernelError::Other(format!("Create authorized Shell output directory: {error}")))?;
        } else if !target.path.is_file() {
            return Err(KernelError::Structured {
                code: "workspace_shell_write_target_unavailable", stage: "execution",
                message: "A file-level Shell grant requires an existing file. Use fs.write to create the file, or request its output directory for a generator/build command.".into(),
                details: serde_json::json!({"path": target.path}),
            });
        }
        target.path.canonicalize().map_err(|error| KernelError::Other(format!("Resolve Shell write target: {error}")))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{executors::WorkspaceWriteTarget, file_access::FileAccessScope};

    #[test]
    fn every_sandbox_write_source_must_preserve_the_kernel_protected_scope() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join("achbit-scope-policy");
        let protected = root.join("workspace/.git");
        let workspace = root.join("workspace");
        let scratch = root.join("scratch");
        let files = FileAccessScope {
            read_only: vec![protected],
            ..Default::default()
        };
        let broad = WorkspaceWriteTarget {
            path: workspace.clone(),
            directory: true,
        };
        let verify = |files: &FileAccessScope,
                      mode,
                      targets: Option<&[WorkspaceWriteTarget]>,
                      temp: &Path| {
            let error = validate_write_scope(&workspace, mode, targets, temp, files).unwrap_err();
            assert!(matches!(
                error,
                KernelError::Structured {
                    code: "workspace_shell_write_scope_protected",
                    ..
                }
            ));
        };
        verify(&files, "write", None, &scratch);
        verify(
            &files,
            "write",
            Some(std::slice::from_ref(&broad)),
            &scratch,
        );
        let mut resource = files.clone();
        resource.write.push(broad);
        verify(&resource, "read", None, &scratch);
        let mut home = files.clone();
        home.home = Some(workspace.clone());
        verify(&home, "read", None, &scratch);
        verify(&files, "read", None, &workspace);
        let output = [WorkspaceWriteTarget {
            path: workspace.join("output"),
            directory: true,
        }];
        validate_write_scope(&workspace, "write", Some(&output), &scratch, &files).unwrap();
    }
}
