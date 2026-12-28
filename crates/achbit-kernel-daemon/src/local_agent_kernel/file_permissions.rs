use super::*;
use crate::host_inspection::selected_path;
use achbit_kernel_runtime::executors::WorkspaceWriteTarget;
use achbit_kernel_runtime::file_access::resolve_path;
use serde::Serialize;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RequestedFiles {
    #[serde(default)]
    pub read: Vec<PathBuf>,
    #[serde(default)]
    pub write: Vec<PathBuf>,
    // Named subsets, never model-supplied absolute gitdirs or arbitrary paths.
    #[serde(
        default,
        rename = "gitMetadataWrite",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub git_metadata_write: Vec<String>,
    pub reason: Option<String>,
}

impl RequestedFiles {
    pub fn is_empty(&self) -> bool {
        self.read.is_empty() && self.write.is_empty() && self.git_metadata_write.is_empty()
    }

    fn resolve(&mut self) -> Result<(), LocalAgentKernelError> {
        if self
            .reason
            .as_ref()
            .is_some_and(|reason| reason.trim().is_empty() || reason.len() > 4096)
        {
            return Err(LocalAgentKernelError::input(
                "$.requestFileAccess.reason",
                "length",
                "Use a short, nonempty access reason.",
                None,
            ));
        }
        for path in self.read.iter_mut().chain(&mut self.write) {
            *path = resolve_path(path).map_err(file_error)?;
        }
        self.read.sort();
        self.read.dedup();
        self.write.sort();
        self.write.dedup();
        Ok(())
    }

    pub fn display(&self) -> Value {
        json!({"read":self.read,"write":self.write})
    }

    fn apply(&self, scope: &mut FileAccessScope) {
        scope.read.extend(self.read.clone());
        scope.read.extend(self.write.clone());
        scope
            .write
            .extend(self.write.iter().map(|path| WorkspaceWriteTarget {
                path: path.clone(),
                directory: path.is_dir(),
            }));
    }
}

fn file_error(error: achbit_kernel_abi::KernelError) -> LocalAgentKernelError {
    LocalAgentKernelError::input("$.path", "fileAccess", &error.to_string(), None)
}

fn covers(root: &Path, path: &Path) -> bool {
    root == path || (root.is_dir() && path.starts_with(root))
}

fn overlaps_project(path: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| path.starts_with(root) || root.starts_with(path))
}

/// The native worker binds its Session/Run before it submits its first message.
/// The owning conversation and immutable workspace snapshot belong to that attempt.
pub(super) fn reads_assignment_workdir(
    db: &rusqlite::Connection,
    session: &str,
    run: &str,
    workspace: &str,
    owner: &str,
) -> rusqlite::Result<bool> {
    db.query_row("SELECT EXISTS(
        SELECT 1 FROM collab_scope_domains d
        JOIN collab_attempts a ON a.project=d.domain AND a.session=?1 AND a.run=?2
        JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        JOIN workspaces w ON w.workspace_id=?3 AND w.owner_session_id=d.session
        JOIN session_workdirs wd ON wd.workspace_id=w.workspace_id
        WHERE d.session=?4 AND t.data->>'$.ownerSessionId'=d.session
        AND t.status='running' AND a.status='running' AND coalesce(t.data->>'$.cancelRequested',0)=0
        AND a.data->>'$.registration.kind'='native'
        AND a.id=(SELECT id FROM collab_attempts WHERE project=a.project AND task=a.task ORDER BY rowid DESC LIMIT 1)
        AND EXISTS(SELECT 1 FROM json_each(a.data,'$.workspaceSnapshot.bindings') b
            WHERE b.value->>'$.workspaceId'=w.workspace_id))",
        rusqlite::params![session,run,workspace,owner], |r| r.get(0))
}

impl PreparedEffect {
    pub(super) fn assignment_workdir_root(&self, session: &str) -> Option<&Path> {
        match &self.workspace_binding.as_ref()?.access {
            WorkspaceAccess::SessionWorkdir(owner)
                if owner != session && self.operation == "fs.read" =>
            {
                self.workspace_root.as_deref().map(Path::new)
            }
            _ => None,
        }
    }
}

impl LocalAgentKernel {
    pub(super) fn prepare_file_permissions(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &mut PreparedEffect,
    ) -> Result<(), LocalAgentKernelError> {
        let Some(root) = prepared.workspace_root.as_deref() else {
            return Ok(());
        };
        let (working_directories, formal) =
            self.journal
                .run_workspace_scopes(&request.session_id, &request.run_id, i64::MAX)?;
        let id = prepared.workspace_id.as_ref().expect("prepared workspace");
        let binding = prepared
            .workspace_binding
            .as_ref()
            .expect("prepared workspace");
        if prepared.scope == PreparedEffectScope::WorkspaceRead
            && matches!(binding.access, WorkspaceAccess::Project)
            && working_directories.contains(id)
            && formal.contains(id)
        {
            // The execution root can follow a replacement link. The catalog
            // granted the original directory, including aliases inside it.
            if Path::new(root) != Path::new(&binding.root) {
                return Err(LocalAgentKernelError::new(
                    "workspace_root_unavailable",
                    "Workspace root no longer resolves to its registered directory.",
                ));
            }
            // A read within this project needs no other mount or sandbox metadata.
            if matches!(
                prepared.input,
                PreparedToolInput::Builtin(KernelCanonicalInvocation::FsRead { .. })
            ) && request.input.get("requestFileAccess").is_none()
                && matches!(prepared.private_resolved_targets.as_slice(), [target] if Path::new(target).starts_with(root))
            {
                return Ok(());
            }
        }
        let mut selected_reads = Vec::new();
        let mut bindings = Vec::new();
        let mut attachment = None;
        for id in &request.workspace_bindings {
            let binding = self.resolver.resolve(id)?;
            if binding
                .access
                .owner_session_id()
                .is_some_and(|owner| owner != request.session_id)
                || (!working_directories.contains(id) && !binding.access.read_only())
            {
                if prepared.workspace_id.as_ref() == Some(id) {
                    // The execution root may already follow a replacement link.
                    // Verify attachment permissions against the registered root.
                    attachment = Some((id, binding));
                }
                continue;
            }
            let root = Path::new(&binding.root);
            if matches!(binding.access, WorkspaceAccess::Project) && !formal.contains(id) {
                if let Ok(directory) = selected_path(root, ".", true) {
                    selected_reads.push(directory);
                }
            } else if binding.access.read_only() && selected_path(root, ".", true).is_err() {
                continue;
            } else {
                bindings.push(binding);
            }
        }
        if let Some(root) = prepared.assignment_workdir_root(&request.session_id) {
            // A dispatched read gets no workdir write scope or redirected HOME.
            selected_reads.push(root.to_owned());
        }
        if prepared.scope == PreparedEffectScope::WorkspaceRead {
            if let Some((workspace, binding)) = attachment {
                let root = Path::new(&binding.root);
                let owner = binding.access.owner_session_id();
                for relative in
                    self.journal
                        .attached_read_paths(&request.session_id, workspace, owner)?
                {
                    // The journal accepts "." only for an explicit directory.
                    let directory = relative == ".";
                    if !directory
                        && !prepared
                            .private_resolved_targets
                            .iter()
                            .any(|target| Path::new(target) == root.join(&relative))
                    {
                        continue;
                    }
                    if let Ok(path) = selected_path(root, &relative, directory) {
                        selected_reads.push(path);
                    }
                }
            }
            if let Some(directory) = prepared
                .private_resolved_targets
                .first()
                .map(Path::new)
                .filter(|p| p.is_dir())
            {
                if !bindings
                    .iter()
                    .any(|binding| directory.starts_with(&binding.root))
                    && !selected_reads.iter().any(|root| covers(root, directory))
                {
                    return Err(LocalAgentKernelError::input(
                        "$.path",
                        "unboundDirectory",
                        "Directory listing requires a bound workspace directory.",
                        None,
                    ));
                }
            }
        }
        prepare_file_access(
            prepared,
            bindings,
            selected_reads,
            self.session_output_directory(&request.session_id),
            self.journal.file_authorizations(
                &request.session_id,
                &request.run_id,
                &prepared.file_environment(),
            )?,
        )?;
        if let (Some(runtime), Some(cache)) = (
            self.output_root.parent(),
            prepared.file_access.cache.as_deref(),
        ) {
            crate::storage_management::register_caches(runtime, cache)
                .map_err(|error| LocalAgentKernelError::new("shell_cache_unavailable", error))?;
        }
        Ok(())
    }
}

pub(super) fn prepare_file_access(
    prepared: &mut PreparedEffect,
    bindings: Vec<ResolvedWorkspace>,
    selected_reads: Vec<PathBuf>,
    output_directory: PathBuf,
    authorizations: Vec<Value>,
) -> Result<(), LocalAgentKernelError> {
    let Some(workspace_root) = prepared.workspace_root.as_ref() else {
        return Ok(());
    };
    let root = Path::new(workspace_root);
    let mut files = FileAccessScope::default();
    files.read.extend(selected_reads);
    let mut project_roots = Vec::new();
    for binding in bindings {
        let path = resolve_path(Path::new(&binding.root)).map_err(file_error)?;
        if matches!(binding.access, WorkspaceAccess::Project) {
            if prepared.scope == PreparedEffectScope::WorkspaceRead
                && path != Path::new(&binding.root)
            {
                continue;
            }
            project_roots.push(path.clone());
        }
        let bound = FileAccessScope::workspace(&path).map_err(file_error)?;
        files.read.extend(bound.read);
        files.read_only.extend(bound.read_only);
        if matches!(binding.access, WorkspaceAccess::SessionWorkdir(_)) {
            files.write.push(WorkspaceWriteTarget {
                path: path.clone(),
                directory: true,
            });
            files.home = Some(path.join("home"));
        }
    }
    let archive = output_directory;
    std::fs::create_dir_all(&archive).map_err(|error| {
        LocalAgentKernelError::new("tool_output_directory_failed", error.to_string())
    })?;
    files.read.push(archive);
    let config = &prepared.generation.executor_config;
    files.read.extend(
        config
            .project_skill_reads
            .iter()
            .filter_map(|scope| scope.current_path().map(Path::to_owned)),
    );
    // Optional runtime roots let programs start; a sandbox that cannot grant one skips it.
    let mut best_effort = config.file_read_roots.clone();
    if let Some(path) = config.execution_path.as_ref() {
        best_effort
            .extend(std::env::split_paths(path).filter(|path| path.is_absolute() && path.is_dir()));
    }
    if let Some(roots) = prepared
        .permissions
        .settings
        .get("agent.permissions.runtimeReadRoots")
    {
        let roots: Vec<PathBuf> = serde_json::from_value(roots.clone()).map_err(|error| {
            LocalAgentKernelError::new("runtime_read_roots_invalid", error.to_string())
        })?;
        for path in roots {
            best_effort.push(resolve_path(&path).map_err(file_error)?);
        }
    }
    if is_shell_tool(&prepared.operation) {
        // HOME is redirected for workspace Shells: toolchains under the real home
        // (rustup, pyenv, Volta, Scoop) stay readable through their variables.
        best_effort.extend(
            achbit_kernel_runtime::shell_environment::toolchain_homes()
                .into_iter()
                .map(|(_, path)| path),
        );
        // One package cache shared by workspace Shells of every Session.
        if let Some(cache) = config.shell_cache_root.as_ref() {
            std::fs::create_dir_all(cache).map_err(|error| {
                LocalAgentKernelError::new("shell_cache_unavailable", error.to_string())
            })?;
            let cache = resolve_path(cache).map_err(file_error)?;
            files.write.push(WorkspaceWriteTarget {
                path: cache.clone(),
                directory: true,
            });
            files.cache = Some(cache);
        }
    }
    best_effort.sort();
    best_effort.dedup();
    files.read.extend(best_effort.iter().cloned());
    files.best_effort_read = best_effort;
    files.read.sort();
    files.read.dedup();
    files.read_only.sort();
    files.read_only.dedup();
    for grant in authorizations {
        let mut resources: RequestedFiles = serde_json::from_value(grant).map_err(|error| {
            LocalAgentKernelError::new("file_authority_invalid", error.to_string())
        })?;
        resources.resolve()?;
        // A resource later bound as a project follows that project's write policy.
        resources.read.extend(resources.write.clone());
        resources
            .write
            .retain(|path| !overlaps_project(path, &project_roots));
        resources.apply(&mut files);
    }
    prepared.file_requests.resolve()?;
    if !prepared.is_host_process() {
        for path in &prepared.file_requests.write {
            if overlaps_project(path, &project_roots)
                && (is_shell_tool(&prepared.operation) || !files.protects(path))
            {
                return Err(LocalAgentKernelError::input("$.requestFileAccess.write", "workspaceWriteScope",
                        "Remove the bound project path from requestFileAccess.write. Select the owning workspace for project edits; its write policy still applies.", None));
            }
        }
    }
    if !prepared.file_requests.git_metadata_write.is_empty() {
        let invalid = |message: &str| {
            LocalAgentKernelError::input(
                "$.requestFileAccess.gitMetadataWrite",
                "gitMetadataWriteScope",
                message,
                None,
            )
        };
        let backend = config
            .sandbox_backend
            .as_deref()
            .unwrap_or_else(|| achbit_kernel_runtime::workspace_sandbox::native_backend_id());
        let transaction = cfg!(all(windows, feature = "windows-mxc")) && backend == "windows-mxc";
        if !cfg!(windows)
            || config.wsl.is_some()
            || !(backend == "windows-lpac" || transaction)
            || !is_shell_tool(&prepared.operation)
            || prepared.is_host_process()
            || !prepared.workspace_policy.as_ref().is_some_and(|p| {
                matches!(p.access, WorkspaceAccess::Project)
                    && p.root == root
                    && Some(&p.id) == prepared.workspace_id.as_ref()
            })
            || !project_roots.iter().any(|p| p == root)
        {
            return Err(invalid("Git metadata authority requires a bound project root and a supported native Windows backend. No alternate execution target was selected."));
        }
        if prepared.file_requests.git_metadata_write.as_slice() != ["refs/tags"]
            || !prepared.file_requests.read.is_empty()
            || !prepared.file_requests.write.is_empty()
            || prepared
                .file_requests
                .reason
                .as_ref()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err(invalid(
                "Request only refs/tags and a reason. Request other file access separately.",
            ));
        }
        let creation = if transaction {
            let parsed = match &prepared.input {
                PreparedToolInput::Builtin(input) if prepared.network_request.is_none() => {
                    achbit_kernel_runtime::file_access::GitTagCreation::from_invocation(input)
                }
                _ => None,
            };
            Some(parsed.ok_or_else(||invalid("MXC accepts only offline, non-terminal workspace read calls of the form git tag NAME FULL_COMMIT_SHA1. Other Git metadata writes are unsupported."))?)
        } else {
            None
        };
        let metadata = root.join(".git");
        if !files.read_only.contains(&metadata)
            || !metadata.join("HEAD").is_file()
            || !metadata.join("refs").is_dir()
            || !metadata.join("objects").is_dir()
            || resolve_path(&metadata).map_err(file_error)? != metadata
            || metadata
                .join("commondir")
                .try_exists()
                .map_err(|_| invalid("Cannot verify the repository layout."))?
        {
            return Err(invalid("Only an ordinary in-project .git directory is supported. Shared and redirected metadata stay protected."));
        }
        for area in &prepared.file_requests.git_metadata_write {
            let path = metadata.join(area);
            if !achbit_kernel_runtime::file_access::git_metadata_area(area)
                || !path.is_dir()
                || resolve_path(&path).map_err(file_error)? != path
            {
                return Err(invalid("Select only the existing, non-redirected refs/tags directory. Other refs, objects, config, hooks, credentials and parent directories stay protected."));
            }
            if let Some(tag) = &creation {
                // The preview describes the complete mutation. Neither path
                // is added to any sandbox's write policy.
                prepared.file_requests.write.push(path.join(&tag.name));
                prepared
                    .file_requests
                    .write
                    .push(path.join(format!("{}.lock", tag.name)));
            } else {
                prepared.file_requests.write.push(path);
            }
        }
        prepared.file_requests.write.sort();
        prepared.file_requests.write.dedup();
        #[cfg(windows)]
        {
            let mut grant =
                achbit_kernel_runtime::workspace_sandbox::windows::capture_tag_grant(&metadata)
                    .map_err(|_| {
                        invalid(
                            "Cannot bind the approved tag directory to its ordinary repository.",
                        )
                    })?;
            grant.creation = creation;
            files.git_tag_grant = Some(grant);
        }
    }
    if matches!(
        prepared.scope,
        PreparedEffectScope::WorkspaceRead | PreparedEffectScope::WorkspaceMutation
    ) {
        for target in &prepared.private_resolved_targets {
            let path = PathBuf::from(target);
            let in_project_scope = prepared
                .workspace_policy
                .as_ref()
                .is_some_and(|policy| path.starts_with(&policy.root));
            if prepared.scope != PreparedEffectScope::WorkspaceRead
                && !in_project_scope
                && overlaps_project(&path, &project_roots)
            {
                return Err(LocalAgentKernelError::input("$.workspaceId", "workspaceWriteScope",
                        "This target belongs to another bound project. Select that project's workspace handle so its write policy applies.", None));
            }
            if prepared.scope == PreparedEffectScope::WorkspaceRead {
                if !files.read.iter().any(|root| covers(root, &path)) {
                    prepared.file_requests.read.push(path);
                }
            } else if !in_project_scope || files.protects(&path) {
                prepared.file_requests.write.push(path);
            } else if prepared.operation == "fs.delete" && path.is_dir() {
                // Deleting a project tree also deletes its otherwise read-only Git metadata.
                prepared.file_requests.write.extend(
                    files
                        .read_only
                        .iter()
                        .filter(|metadata| metadata.starts_with(&path))
                        .cloned(),
                );
            }
        }
    }
    if is_shell_tool(&prepared.operation) && !files.read.iter().any(|allowed| covers(allowed, root))
    {
        // Selecting a referenced directory as cwd still needs an external read grant.
        prepared.file_requests.read.push(root.to_path_buf());
    }
    prepared.git_write_requested = prepared
        .file_requests
        .write
        .iter()
        .any(|path| files.protects(path));
    prepared.file_authority_required = prepared.git_write_requested
        || prepared
            .file_requests
            .read
            .iter()
            .any(|path| !files.read.iter().any(|root| covers(root, path)))
        || prepared
            .file_requests
            .write
            .iter()
            .any(|path| !files.write.iter().any(|root| covers(&root.path, path)));
    prepared.file_access = files;
    Ok(())
}

impl PreparedEffect {
    /// The session's full-access settings authorize reading one named external file,
    /// not a reusable grant for its directory. Network permission is independent.
    pub(super) fn full_access_covers_file_read(&self) -> bool {
        let [target] = self.private_resolved_targets.as_slice() else {
            return false;
        };
        let target = Path::new(target);
        matches!(
            self.input,
            PreparedToolInput::Builtin(KernelCanonicalInvocation::FsRead { .. })
        ) && self.permissions.shell_full_access
            && self.permissions.shell == ShellApprovalMode::Allow
            && self.permissions.external == PermissionMode::Allow
            && self.permissions.constraints.allow_host_execution
            && self.permissions.constraints.allow_external_tools
            && self.file_requests.write.is_empty()
            && self.file_requests.git_metadata_write.is_empty()
            && !self.file_requests.read.is_empty()
            && self.file_requests.read.iter().all(|path| path == target)
            && target.is_file()
    }

    pub(super) fn file_environment(&self) -> Value {
        json!({"workspaceId":self.workspace_id,"workspaceRoot":self.workspace_root,
            "shell":self.generation.executor_config.shell_program,
            "wsl":self.generation.executor_config.wsl,
            "executionPath":self.generation.executor_config.execution_path})
    }

    pub(super) fn authorization_context(&self) -> Option<Value> {
        if let PreparedToolInput::Container { target, .. } = &self.input {
            return Some(json!({"container":target}));
        }

        if self.scope == PreparedEffectScope::Network {
            return Some(json!({"networkEnvironment":{"kind":"networkTools"}}));
        }
        // Host execution already carries the host user's network access. Keep the
        // original request in the ToolRecord, but do not mint a second sandbox
        // network binding that was never part of the actual execution boundary.
        let sandbox_network = self.network_request.is_some() && !self.is_host_process();
        if self.file_requests.is_empty() && !sandbox_network {
            return self.command_authorization_context();
        }
        let mut context = self
            .command_authorization_context()
            .unwrap_or_else(|| json!({"toolName":self.operation}));
        if sandbox_network {
            context["networkEnvironment"] = self.file_environment();
        }
        context["fileEnvironment"] = self.file_environment();
        context["fileAccess"] = self.file_requests.display();
        if let Some(grant) = &self.file_access.git_tag_grant {
            // The journal compares this Kernel-only context again on dispatch.
            context["gitTagDirectoryIds"] = json!(grant.directory_ids);
            if let Some(tag) = &grant.creation {
                context["gitTagCreation"] = json!(tag);
            }
        }
        Some(context)
    }

    pub(super) fn external_file_target(&self) -> bool {
        self.operation.starts_with("fs.")
            && (self.workspace_policy.is_none()
                || self.workspace_policy.as_ref().is_some_and(|policy| {
                    self.private_resolved_targets
                        .iter()
                        .any(|path| !Path::new(path).starts_with(&policy.root))
                }))
    }

    pub(super) fn execution_file_access(&self) -> FileAccessScope {
        let mut files = self.file_access.clone();
        if files
            .git_tag_grant
            .as_ref()
            .is_some_and(|g| g.creation.is_some())
        {
            return files;
        }
        self.file_requests.apply(&mut files);
        if self.git_write_requested && self.file_requests.git_metadata_write.is_empty() {
            files.read_only.retain(|path| {
                !self
                    .file_requests
                    .write
                    .iter()
                    .any(|allowed| covers(allowed, path))
            });
        }
        files
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_agent_kernel::attempt_control_tests::{
        enable_manual_plan, kernel_with_request, SHELL_TOOL,
    };

    struct Resources(PathBuf);
    impl WorkspaceResolverPort for Resources {
        fn resolve(&self, id: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            let path = match id {
                "workspace:test" => "project",
                "resource:subdir" => "project/src",
                "resource:private" | "resource:outside" => "outside",
                _ => return Err(LocalAgentKernelError::new("workspace_not_found", id)),
            };
            Ok(ResolvedWorkspace {
                root: self.0.join(path).to_string_lossy().into(),
                access: if id == "resource:private" {
                    WorkspaceAccess::SessionInput("session:source".into())
                } else {
                    WorkspaceAccess::Project
                },
            })
        }
    }
    impl Drop for Resources {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn resources() -> Arc<Resources> {
        let root =
            std::env::temp_dir().join(random_id("reference-policy").unwrap().replace(':', "-"));
        for path in ["project/src", "outside"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
            std::fs::write(root.join(path).join("target.txt"), "original").unwrap();
        }
        Arc::new(Resources(root.canonicalize().unwrap()))
    }

    #[cfg(unix)]
    #[test]
    fn project_reads_accept_internal_aliases_but_reject_a_redirected_root() {
        use crate::local_agent_kernel::attempt_control_tests::kernel_with_workspaces;
        use std::os::unix::fs::symlink;
        let dirs = resources();
        let root = dirs.0.join("project");
        symlink("src/target.txt", root.join("alias")).unwrap();
        let (kernel, mut read, _) = kernel_with_workspaces(
            dirs.clone(),
            "fs.read",
            json!({"workspaceId":"workspace:test","path":"alias"}),
            crate::local_agent_product_tools::test_product_tools(),
            KernelExecutorConfig::default(),
            json!([{"workspaceId":"workspace:test","displayName":"A"},
                {"workspaceId":"resource:outside","displayName":"B"}]),
        );
        let result = kernel.execute(read.clone()).unwrap();
        assert_eq!(result["record"]["output"]["content"], "original");
        assert_eq!(
            result["record"]["output"]["verifiedProjectPath"],
            "src/target.txt"
        );

        let other = dirs.0.join("replacement");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("alias"), "different project").unwrap();
        std::fs::rename(&root, dirs.0.join("moved")).unwrap();
        symlink(&other, &root).unwrap();
        read.call_id = "call:redirected".into();
        read.attempt_id = "attempt:redirected".into();
        assert_eq!(
            kernel.execute(read.clone()).unwrap_err().code,
            "workspace_root_unavailable"
        );

        // A different project remains usable but cannot inherit the redirected root.
        read.call_id = "call:other-project-external".into();
        read.attempt_id = "attempt:other-project-external".into();
        read.input = json!({"workspaceId":"resource:outside","path":other.join("alias")});
        assert_eq!(
            kernel.execute(read.clone()).unwrap()["status"],
            "approvalRequired"
        );
        read.call_id = "call:other-project-local".into();
        read.attempt_id = "attempt:other-project-local".into();
        read.input["path"] = json!("target.txt");
        assert_eq!(
            kernel.execute(read).unwrap()["record"]["output"]["content"],
            "original"
        );
    }

    #[test]
    fn bound_file_read_needs_only_its_selected_project() {
        use crate::local_agent_kernel::attempt_control_tests::kernel_with_workspaces;
        let dirs = resources();
        let (kernel, mut read, _) = kernel_with_workspaces(
            dirs.clone(),
            "fs.read",
            json!({"workspaceId":"workspace:test","path":"src/target.txt"}),
            crate::local_agent_product_tools::test_product_tools(),
            KernelExecutorConfig::default(),
            json!([{"workspaceId":"workspace:test","displayName":"A"},
                {"workspaceId":"resource:outside","displayName":"B"}]),
        );
        let other = dirs.0.join("outside");
        let renamed = dirs.0.join("moved");
        std::fs::rename(&other, &renamed).unwrap();
        let mut missing = read.clone();
        missing.input["workspaceId"] = json!("resource:outside");
        assert_eq!(
            kernel.execute(missing).unwrap_err().code,
            "workspace_root_unavailable"
        );
        let result = kernel.execute(read.clone()).unwrap();
        assert_eq!(result["record"]["output"]["content"], "original");
        std::fs::rename(&renamed, &other).unwrap();
        std::fs::write(other.join(".git"), "malformed").unwrap();
        read.call_id = "call:second".into();
        read.attempt_id = "attempt:second".into();
        let result = kernel.execute(read.clone()).unwrap();
        assert_eq!(
            result["record"]["output"]["content"], "original",
            "{result}"
        );
        std::fs::remove_file(other.join(".git")).unwrap();
        let runtime = dirs.0.join("runtime");
        std::fs::create_dir_all(runtime.join("tools")).unwrap();
        update_permissions(
            &kernel,
            &read,
            json!({"agent.permissions.runtimeReadRoots":[runtime.join("tools")]}),
        );
        std::fs::rename(&runtime, dirs.0.join("old-runtime")).unwrap();
        std::fs::write(&runtime, "no longer a directory").unwrap();
        read.call_id = "call:third".into();
        read.attempt_id = "attempt:third".into();
        let result = kernel.execute(read).unwrap();
        assert_eq!(
            result["record"]["output"]["content"], "original",
            "{result}"
        );
    }

    #[test]
    fn native_assignment_reads_only_its_current_frozen_owner_workdir() {
        use crate::local_agent_kernel::attempt_control_tests::kernel_with_workspaces;

        struct Member {
            dirs: Arc<Resources>,
            db: Mutex<rusqlite::Connection>,
        }
        impl WorkspaceResolverPort for Member {
            fn resolve(&self, id: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
                if id == "workspace:dispatch" {
                    Ok(ResolvedWorkspace {
                        root: self.dirs.0.join("outside").to_string_lossy().into(),
                        access: WorkspaceAccess::SessionWorkdir("session:owner".into()),
                    })
                } else {
                    self.dirs.resolve(id)
                }
            }
            fn reads_assignment_workdir(
                &self,
                session: &str,
                run: &str,
                workspace: &str,
                owner: &str,
            ) -> Result<bool, LocalAgentKernelError> {
                Ok(reads_assignment_workdir(
                    &self.db.lock().unwrap(),
                    session,
                    run,
                    workspace,
                    owner,
                )
                .unwrap())
            }
        }
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(r#"
            CREATE TABLE collab_scope_domains(session TEXT,domain TEXT);
            CREATE TABLE collab_attempts(project TEXT,id TEXT,task TEXT,status TEXT,session TEXT,run TEXT,data TEXT);
            CREATE TABLE collab_tasks(project TEXT,id TEXT,status TEXT,data TEXT);
            CREATE TABLE workspaces(workspace_id TEXT,owner_session_id TEXT);
            CREATE TABLE session_workdirs(workspace_id TEXT);
            INSERT INTO collab_scope_domains VALUES('session:owner','scope:team');
            INSERT INTO workspaces VALUES('workspace:dispatch','session:owner');
            INSERT INTO session_workdirs VALUES('workspace:dispatch');
            INSERT INTO collab_tasks VALUES('scope:team','task','running','{"ownerSessionId":"session:owner"}');
            INSERT INTO collab_attempts VALUES('scope:team','one','task','running',NULL,NULL,
                '{"registration":{"kind":"native"},"workspaceSnapshot":{"bindings":[{"workspaceId":"workspace:dispatch"}]}}');
        "#).unwrap();
        let member = Arc::new(Member {
            dirs: resources(),
            db: Mutex::new(db),
        });
        let bindings = json!([{"workspaceId":"workspace:test","displayName":"Project"},
            {"workspaceId":"workspace:dispatch","displayName":"Dispatch"}]);
        let setup = |name: &str, args: Value| {
            kernel_with_workspaces(
                member.clone(),
                name,
                args,
                crate::local_agent_product_tools::test_product_tools(),
                KernelExecutorConfig::default(),
                bindings.clone(),
            )
        };
        let (kernel, mut read, _) = setup(
            "fs.read",
            json!({"workspaceId":"workspace:dispatch","path":"target.txt"}),
        );
        assert!(kernel.prepare_tool(&read).is_err());
        let change = |sql: &str| member.db.lock().unwrap().execute_batch(sql).unwrap();
        change("UPDATE collab_attempts SET session='session:reject',run='run:reject'");
        for path in ["target.txt", "."] {
            read.input["path"] = json!(path);
            let effect = kernel.prepare_tool(&read).unwrap();
            assert!(!effect.file_authority_required && effect.workspace_policy.is_none());
            assert!(matches!(
                kernel.admit(&read, &effect).unwrap(),
                Admission::Allowed(_)
            ));
            assert!(effect.execution_file_access().write.is_empty());
            assert!(effect.execution_file_access().home.is_none());
        }
        read.input["path"] = json!(member.dirs.0.join("project/src/target.txt"));
        assert!(kernel.prepare_tool(&read).is_err());
        let (writer, write, _) = setup(
            "fs.write",
            json!({"workspaceId":"workspace:dispatch","path":"target.txt","content":"changed"}),
        );
        assert!(writer.prepare_tool(&write).is_err());
        read.input["path"] = json!("target.txt");
        for sql in [
            "UPDATE collab_attempts SET run='other'",
            "UPDATE collab_attempts SET session='other'",
            "UPDATE collab_attempts SET status='succeeded'",
            "UPDATE collab_attempts SET data=json_set(data,'$.workspaceSnapshot.bindings',json('[]'))",
            "UPDATE collab_attempts SET data=json_set(data,'$.registration.kind','codex')",
            "UPDATE collab_tasks SET data=json_set(data,'$.cancelRequested',1)",
            "UPDATE collab_tasks SET data=json_set(data,'$.ownerSessionId','other')",
            "INSERT INTO collab_attempts VALUES('scope:team','two','task','queued',NULL,NULL,'{}')",
        ] {
            change("SAVEPOINT isolate");
            change(sql);
            assert!(kernel.prepare_tool(&read).is_err(),"{sql}");
            change("ROLLBACK TO isolate; RELEASE isolate");
        }
    }

    #[test]
    fn project_skill_read_authority_is_only_the_entry_or_its_own_bundle() {
        use crate::local_agent_kernel::attempt_control_tests::kernel_with_workspaces;
        use achbit_kernel_runtime::file_access::SkillReadScope;
        let resources = resources();
        let collection = resources.0.canonicalize().unwrap().join(".agents/skills");
        let bundle = collection.join("bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        let flat = collection.join("flat.md");
        let sibling = collection.join("sibling.md");
        let reference = bundle.join("reference.md");
        for path in [&flat, &sibling, &reference] {
            std::fs::write(path, "Fixture").unwrap();
        }
        for (scope, target, needs_authority) in [
            (SkillReadScope::Entry(flat.clone()), &flat, false),
            (SkillReadScope::Entry(flat.clone()), &sibling, true),
            (SkillReadScope::Bundle(bundle.clone()), &reference, false),
            (SkillReadScope::Bundle(bundle), &sibling, true),
        ] {
            let (kernel, request, _) = kernel_with_workspaces(
                resources.clone(),
                "fs.read",
                json!({"workspaceId":"workspace:test", "path":target}),
                crate::local_agent_product_tools::test_product_tools(),
                KernelExecutorConfig {
                    project_skill_reads: vec![scope],
                    ..Default::default()
                },
                json!([{"workspaceId":"workspace:test","displayName":"Project"}]),
            );
            let effect = kernel.prepare_tool(&request).unwrap();
            assert_eq!(
                effect.file_authority_required,
                needs_authority,
                "{}",
                target.display()
            );
            assert_eq!(
                matches!(
                    kernel.admit(&request, &effect).unwrap(),
                    Admission::ApprovalRequired
                ),
                needs_authority
            );
        }
    }

    #[test]
    fn attached_file_never_grants_parent_sibling_or_replacement_directory() {
        let resources = resources();
        let (kernel, mut read, _) = kernel_with_request(
            resources.clone(),
            "fs.read",
            json!({"workspaceId":"resource:outside","path":"target.txt"}),
        );
        read.workspace_bindings.push("resource:outside".into());
        let file = json!({"referenceId":"ref:active","workspaceId":"resource:outside","logicalPath":"target.txt",
            "displayName":"target.txt","kind":"file","mediaType":"text/plain","byteLength":8});
        kernel.journal.append(&json!({"type":"message.committed","sessionId":read.session_id,
            "payload":{"messageId":"msg:attached","role":"user","content":"check","filesystemReferences":[file]}})).unwrap();
        let outside = resources.0.join("outside");
        std::fs::write(outside.join("sibling.txt"), "sibling").unwrap();
        assert!(!kernel.prepare_tool(&read).unwrap().file_authority_required);
        read.input["path"] = json!("sibling.txt");
        assert!(kernel.prepare_tool(&read).unwrap().file_authority_required);
        read.input["path"] = json!(".");
        assert!(kernel.prepare_tool(&read).is_err());
        let selected = outside.join("target.txt");
        std::fs::remove_file(&selected).unwrap();
        std::fs::create_dir(&selected).unwrap();
        std::fs::write(selected.join("child.txt"), "child").unwrap();
        read.input["path"] = json!("target.txt/child.txt");
        assert!(kernel.prepare_tool(&read).unwrap().file_authority_required);
        read.input["path"] = json!("target.txt");
        assert!(kernel.prepare_tool(&read).is_err());
        #[cfg(unix)]
        {
            std::fs::remove_file(selected.join("child.txt")).unwrap();
            std::fs::remove_dir(&selected).unwrap();
            std::os::unix::fs::symlink("sibling.txt", &selected).unwrap();
            read.input["path"] = json!("sibling.txt");
            assert!(kernel.prepare_tool(&read).unwrap().file_authority_required);
        }
    }

    #[cfg(unix)]
    #[test]
    fn attachment_read_permissions_stay_at_the_registered_root() {
        for kind in ["file", "directory", "directory-index", "private"] {
            let resources = resources();
            let workspace = if kind == "private" {
                "resource:private"
            } else {
                "resource:outside"
            };
            let (kernel, mut read, _) = kernel_with_request(
                resources.clone(),
                "fs.read",
                json!({"workspaceId":workspace, "path":"target.txt"}),
            );
            read.workspace_bindings.push(workspace.into());
            if kind == "directory-index" {
                kernel.journal.append(&json!({"type":"session.directory-index.attached","sessionId":read.session_id,
                    "payload":{"commandId":"attach","workspaceBinding":{"workspaceId":workspace,"displayName":"outside"}}})).unwrap();
            } else {
                let reference = if kind == "directory" {
                    json!({"referenceId":"ref:dir","workspaceId":workspace,"logicalPath":".","displayName":"outside","kind":"directory"})
                } else {
                    json!({"referenceId":"ref:file","workspaceId":workspace,"logicalPath":"target.txt",
                        "displayName":"target.txt","kind":"file","mediaType":"text/plain","byteLength":8})
                };
                if kind == "private" {
                    kernel
                        .journal
                        .create_session("session:source", "Owner", &json!([]), None, None)
                        .unwrap();
                    kernel.journal.append(&json!({"type":"message.committed","sessionId":"session:source",
                        "payload":{"messageId":"msg:original","role":"user","content":"private","filesystemReferences":[reference]}})).unwrap();
                }
                kernel.journal.append(&json!({"type":"message.committed","sessionId":read.session_id,
                    "payload":{"messageId":"msg:read","assignmentTaskId":"task:assigned","role":"user","content":"read","filesystemReferences":[reference]}})).unwrap();
            }
            assert!(
                !kernel.prepare_tool(&read).unwrap().file_authority_required,
                "{kind}"
            );
            let root = resources.0.join("outside");
            let replacement = resources.0.join("replacement");
            std::fs::create_dir(&replacement).unwrap();
            std::fs::write(replacement.join("target.txt"), "not selected").unwrap();
            std::fs::rename(&root, resources.0.join("original")).unwrap();
            std::os::unix::fs::symlink(&replacement, &root).unwrap();
            let effect = kernel.prepare_tool(&read).unwrap();
            assert!(effect.file_authority_required, "{kind}");
            assert_eq!(
                effect.file_requests.read,
                vec![replacement.join("target.txt")]
            );
            assert!(matches!(
                kernel.admit(&read, &effect).unwrap(),
                Admission::ApprovalRequired
            ));
            read.input = json!({"workspaceId":"workspace:test", "path":"src/target.txt"});
            assert!(
                !kernel.prepare_tool(&read).unwrap().file_authority_required,
                "{kind}"
            );
        }
    }

    #[test]
    fn forwarded_private_input_and_external_directory_have_precise_read_access() {
        let resources = resources();
        let (kernel, mut read, catalog) = kernel_with_request(
            resources.clone(),
            "fs.read",
            json!({"workspaceId":"resource:private","path":"target.txt"}),
        );
        kernel
            .journal
            .create_session("session:source", "Attachment owner", &json!([]), None, None)
            .unwrap();
        let file = json!({"referenceId":"ref:private","workspaceId":"resource:private","logicalPath":"target.txt",
            "displayName":"target.txt","kind":"file","mediaType":"text/plain","byteLength":8,"source":"pastedText"});
        let directory = json!({"referenceId":"ref:dir","workspaceId":"resource:outside","logicalPath":".","displayName":"outside","kind":"directory"});
        read.workspace_bindings.push("resource:private".into());
        assert!(kernel.prepare_tool(&read).is_err());
        kernel.journal.append(&json!({"type":"message.committed","sessionId":"session:source",
            "payload":{"messageId":"msg:source","role":"user","content":"private","filesystemReferences":[file]}})).unwrap();
        assert!(kernel.prepare_tool(&read).is_err());
        kernel.journal.append(&json!({"type":"message.committed","sessionId":read.session_id,
            "payload":{"messageId":"msg:delegated","assignmentTaskId":"task:assigned","role":"user","content":"check","filesystemReferences":[file,directory]}})).unwrap();
        assert!(!kernel.prepare_tool(&read).unwrap().file_authority_required);
        read.input["path"] = json!("other.txt");
        assert!(kernel.prepare_tool(&read).is_err());
        read.input = json!({"workspaceId":"resource:outside","path":"."});
        read.workspace_bindings.push("resource:outside".into());
        assert!(!kernel.prepare_tool(&read).unwrap().file_authority_required);
        read.tool_name = "fs.write".into();
        read.tool_binding_ref = catalog["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "fs.write")
            .unwrap()["toolBindingRef"]
            .as_str()
            .unwrap()
            .to_owned();
        read.input =
            json!({"workspaceId":"resource:outside","path":"target.txt","content":"unapproved"});
        let write = kernel.prepare_tool(&read).unwrap();
        assert!(write.file_authority_required && write.workspace_policy.is_none());
        read.input["workspaceId"] = json!("resource:private");
        assert!(kernel.prepare_tool(&read).is_err());
    }

    #[test]
    fn attaching_an_external_directory_keeps_writes_on_the_file_authority_path() {
        let resources = resources();
        let (kernel, mut write, _) = kernel_with_request(
            resources.clone(),
            "fs.write",
            json!({"workspaceId":"resource:outside","path":"target.txt","content":"changed"}),
        );
        kernel.journal.append(&json!({"type":"session.directory-index.attached","sessionId":write.session_id,
            "payload":{"commandId":"attach","workspaceBinding":{"workspaceId":"resource:outside","displayName":"external inputs"}}})).unwrap();
        write.workspace_bindings.push("resource:outside".into());
        let effect = kernel.prepare_tool(&write).unwrap();
        assert!(effect.workspace_policy.is_none());
        assert!(effect.file_authority_required);
        assert_eq!(
            effect.file_requests.write,
            vec![resources.0.join("outside/target.txt")]
        );
        assert!(matches!(
            kernel.admit(&write, &effect).unwrap(),
            Admission::ApprovalRequired
        ));
    }

    #[test]
    fn resource_addresses_do_not_grant_external_reads_or_writes() {
        let resources = resources();
        for tool in ["fs.read", "fs.write", SHELL_TOOL] {
            let input = match tool {
                "fs.read" => json!({"workspaceId":"resource:outside", "path":"target.txt"}),
                "fs.write" => {
                    json!({"workspaceId":"resource:outside", "path":"target.txt", "content":"changed"})
                }
                _ => json!({"workspaceId":"resource:outside", "command":"pwd"}),
            };
            let (mut kernel, mut request, _) = kernel_with_request(resources.clone(), tool, input);
            kernel.output_root = resources.0.join("outputs");
            request.workspace_bindings.push("resource:outside".into());
            let effect = kernel.prepare_tool(&request).unwrap();
            assert!(effect.workspace_policy.is_none());
            assert!(effect.file_authority_required);
            assert!(matches!(
                kernel.admit(&request, &effect).unwrap(),
                Admission::ApprovalRequired
            ));
            let target = resources.0.join("outside/target.txt");
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
            assert!(!effect
                .file_access
                .read
                .iter()
                .any(|root| covers(root, &target)));
            if tool == "fs.write" {
                assert_eq!(effect.file_requests.write, vec![target]);
            }
        }
    }

    #[test]
    fn selected_reads_reuse_only_the_reviewed_run_scope_and_keep_other_gates() {
        let resources = resources();
        let outside = resources.0.join("outside");
        let target = outside.join("target.txt");
        let (kernel, mut request, catalog) = kernel_with_request(
            resources.clone(),
            SHELL_TOOL,
            json!({"workspaceId":"workspace:test", "command":"cat reference",
                "requestFileAccess":{"read":[outside]}}),
        );
        kernel.journal.append(&json!({"type":"session.permissions.updated","sessionId":request.session_id,
            "payload":{"commandId":"command:review","patches":{"agent.permissions.shell":"review","agent.permissions.workspaceMutation":"allow"}}})).unwrap();
        let original = request.clone();
        let effect = kernel.prepare_tool(&request).unwrap();
        assert!(matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::ApprovalRequired
        ));
        let preview = approval_reply(&kernel, &request, &effect).unwrap()["preview"].clone();
        assert_eq!(preview["reviewPolicy"]["reviewGrant"], "runFiles");
        let environment = effect.file_environment();
        kernel.journal.append(&json!({"type":"tool.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"providerCallId":"provider:read","attemptId":request.attempt_id,"toolName":request.tool_name,"input":request.input}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":"approval:read","preview":preview}})).unwrap();
        kernel.journal.append(&json!({"type":"provider.turn.settled","sessionId":request.session_id,"runId":request.run_id,
            "payload":{"providerRequestId":"provider:read-review","purpose":"approvalReview","providerRuntimeRef":"runtime:review","outcome":"completed","orderedCallIds":[]}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.reviewed","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":"approval:read","providerRequestId":"provider:read-review","decision":"allow","reason":"The supplied directory is needed throughout this task."}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":"approval:read","commandId":"decision:read","authorityId":"authority:read","decision":"allow","source":"agent","authorizationScope":"runFiles"}})).unwrap();
        let authorized = kernel
            .journal
            .file_authorizations(&request.session_id, &request.run_id, &environment)
            .unwrap();
        assert_eq!(authorized, vec![json!({"read":[outside],"write":[]})]);
        assert!(kernel
            .journal
            .file_authorizations(&request.session_id, "run:other", &environment)
            .unwrap()
            .is_empty());
        assert!(kernel
            .journal
            .file_authorizations("session:other", &request.run_id, &environment)
            .unwrap()
            .is_empty());
        let mut other_environment = environment.clone();
        other_environment["executionPath"] = json!("other-toolchain");
        assert!(kernel
            .journal
            .file_authorizations(&request.session_id, &request.run_id, &other_environment)
            .unwrap()
            .is_empty());
        request.non_workspace_authority = Some(NonWorkspaceAuthority {
            authority_id: "authority:read".into(),
            decision: "allow".into(),
        });
        assert!(effect.file_authority_required);
        assert!(matches!(kernel.admit(&request, &effect).unwrap(),
            Admission::Allowed(fact) if fact["externalAuthority"]["source"] == "agent"
                && fact["externalAuthority"]["authorityId"] == "authority:read"));
        let resumed = kernel.prepare_tool(&request).unwrap();
        assert!(matches!(
            kernel.admit(&request, &resumed).unwrap(),
            Admission::Allowed(_)
        ));
        request = original.clone();
        request.call_id = "call:repeat".into();
        for input in [
            json!({"workspaceId":"workspace:test","command":"read another reference","requestFileAccess":{"read":[outside]}}),
            json!({"workspaceId":"workspace:test","command":"read a reference without another permission request"}),
        ] {
            request.input = input;
            let repeated = kernel.prepare_tool(&request).unwrap();
            assert!(!repeated.file_authority_required);
            assert!(repeated
                .execution_file_access()
                .read
                .iter()
                .any(|root| covers(root, &target)));
            assert!(matches!(
                kernel.admit(&request, &repeated).unwrap(),
                Admission::Allowed(_)
            ));
        }
        let set_tool = |request: &mut LocalToolExecutionRequest, name: &str| {
            request.tool_name = name.into();
            request.tool_binding_ref = catalog["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap()["toolBindingRef"]
                .as_str()
                .unwrap()
                .into();
        };
        set_tool(&mut request, "fs.read");
        request.input = json!({"workspaceId":"workspace:test","path":target});
        let read = kernel.prepare_tool(&request).unwrap();
        assert!(!read.file_authority_required);
        assert!(matches!(
            kernel.admit(&request, &read).unwrap(),
            Admission::Allowed(_)
        ));
        let repeat_read = request.clone();
        std::fs::create_dir(resources.0.join("sibling")).unwrap();
        let sibling = resources.0.join("sibling/target.txt");
        std::fs::write(&sibling, "not granted").unwrap();
        request.input["path"] = json!(sibling);
        let other = kernel.prepare_tool(&request).unwrap();
        assert!(matches!(
            kernel.admit(&request, &other).unwrap(),
            Admission::ApprovalRequired
        ));
        for (name, input) in [
            (
                "fs.write",
                json!({"workspaceId":"workspace:test","path":target,"content":"not authorized"}),
            ),
            (
                SHELL_TOOL,
                json!({"workspaceId":"workspace:test","command":"host check","requestHostPermission":"Need Host"}),
            ),
            (
                SHELL_TOOL,
                json!({"workspaceId":"workspace:test","command":"network check","requestNetworkPermission":"Need network"}),
            ),
            (
                SHELL_TOOL,
                json!({"workspaceId":"workspace:test","command":"mixed file access","requestFileAccess":{"read":[outside],"write":[outside]}}),
            ),
        ] {
            set_tool(&mut request, name);
            request.input = input;
            let other = kernel.prepare_tool(&request).unwrap();
            assert!(matches!(
                kernel.admit(&request, &other).unwrap(),
                Admission::ApprovalRequired
            ));
            assert_eq!(
                approval_reply(&kernel, &request, &other).unwrap()["preview"]["reviewPolicy"]
                    ["reviewGrant"],
                "thisCallOnly"
            );
        }
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
        kernel.journal.append(&json!({"type":"approval.revoked","sessionId":request.session_id,"runId":request.run_id,
            "payload":{"authorityId":"authority:read","commandId":"command:revoke"}})).unwrap();
        let revoked = kernel.prepare_tool(&repeat_read).unwrap();
        assert!(revoked.file_authority_required);
        assert!(matches!(
            kernel.admit(&repeat_read, &revoked).unwrap(),
            Admission::ApprovalRequired
        ));
    }

    #[test]
    fn referenced_subdirectory_uses_its_project_read_scope_and_plan() {
        let resources = resources();
        let (mut kernel, mut read, _) = kernel_with_request(
            resources.clone(),
            "fs.read",
            json!({"workspaceId":"resource:subdir", "path":"target.txt"}),
        );
        kernel.output_root = resources.0.join("outputs");
        read.workspace_bindings.push("resource:subdir".into());
        let effect = kernel.prepare_tool(&read).unwrap();
        assert!(!effect.file_authority_required);
        assert!(matches!(
            kernel.admit(&read, &effect).unwrap(),
            Admission::Allowed(_)
        ));

        for (plan_workspace, target, directory) in [
            ("workspace:test", "src/target.txt", false),
            ("resource:subdir", "target.txt", false),
            ("resource:subdir", "nested", true),
        ] {
            let path = if directory {
                "nested/target.txt"
            } else {
                "target.txt"
            };
            let (mut kernel, mut request, _) = kernel_with_request(
                resources.clone(),
                "fs.write",
                json!({"workspaceId":"resource:subdir", "path":path, "content":"changed"}),
            );
            enable_manual_plan(&kernel, &request);
            kernel.output_root = resources.0.join("outputs");
            request.workspace_bindings.push("resource:subdir".into());
            let effect = kernel.prepare_tool(&request).unwrap();
            assert!(
                matches!(kernel.admit(&request, &effect).unwrap(), Admission::Denied { error, .. } if error["code"] == "plan_scope_required")
            );
            let mut authority = json!({"authorityId":"authority:plan", "planId":"plan:reference", "revision":1,
                "decisionId":"decision:plan", "sessionId":request.session_id, "runId":request.run_id,
                "workspaceId":plan_workspace, "coveredOperations":[{"workspaceId":plan_workspace, "operation":"fs.write", "target":target}]});
            if directory {
                authority["coveredOperations"][0]["targetKind"] = json!("directoryTree");
            }
            kernel.journal.append(&json!({"type":"plan.published", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:plan",
                "payload":{"providerCallId":"provider:plan", "planId":"plan:reference", "revision":1, "title":"Edit supplied target", "summary":"Edit one project file", "steps":[{"stepId":"write", "title":"Write", "details":"Edit target.txt"}], "mutationManifest":authority["coveredOperations"]}})).unwrap();
            kernel.journal.append(&json!({"type":"plan.confirmed", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:plan",
                "payload":{"planId":"plan:reference", "revision":1, "commandId":"command:plan", "decisionId":"decision:plan", "authorities":[authority]}})).unwrap();
            request.plan_authorities = vec![authority];
            assert!(
                matches!(kernel.admit(&request, &effect).unwrap(), Admission::Allowed(authority) if authority["workspaceId"] == "workspace:test")
            );
            request.input = json!({"workspaceId":"workspace:test", "path":format!("src/{path}"), "content":"changed"});
            let primary = kernel.prepare_tool(&request).unwrap();
            assert!(matches!(
                kernel.admit(&request, &primary).unwrap(),
                Admission::Allowed(_)
            ));
            request.input["path"] = json!("src/unplanned.txt");
            let unplanned = kernel.prepare_tool(&request).unwrap();
            assert!(
                matches!(kernel.admit(&request, &unplanned).unwrap(), Admission::Denied { error, .. } if error["code"] == "plan_scope_required")
            );
            assert_eq!(
                std::fs::read_to_string(resources.0.join("project/src/target.txt")).unwrap(),
                "original"
            );
        }
    }

    fn update_permissions(
        kernel: &LocalAgentKernel,
        request: &LocalToolExecutionRequest,
        patches: Value,
    ) {
        kernel
            .journal
            .append(
                &json!({"type":"session.permissions.updated", "sessionId":request.session_id,
            "payload":{"commandId":random_id("command").unwrap(), "patches":patches}}),
            )
            .unwrap();
    }

    fn full_access() -> Value {
        json!({"agent.permissions.shell":"allow", "agent.permissions.shellAccess":"full",
            "agent.permissions.networkRead":"allow", "agent.permissions.external":"allow"})
    }

    #[test]
    fn full_access_reads_successive_external_screenshots_without_a_reusable_grant() {
        let resources = resources();
        let dir = resources.0.join("outside");
        let (a, b) = (dir.join("shot-a.png"), dir.join("shot-b.png"));
        for path in [&a, &b] {
            image::GrayImage::new(1, 1).save(path).unwrap();
        }
        let (kernel, mut read, _) =
            crate::local_agent_kernel::attempt_control_tests::kernel_with_workspaces(
                resources,
                "fs.read",
                json!({"workspaceId":"workspace:test", "path":a}),
                crate::local_agent_product_tools::test_product_tools(),
                KernelExecutorConfig {
                    read_images: true,
                    ..Default::default()
                },
                json!([{"workspaceId":"workspace:test", "displayName":"Project"}]),
            );
        assert_eq!(
            kernel.execute(read.clone()).unwrap()["status"],
            "approvalRequired"
        );
        update_permissions(
            &kernel,
            &read,
            json!({"agent.permissions.external":"allow"}),
        );
        assert_eq!(
            kernel.execute(read.clone()).unwrap()["status"],
            "approvalRequired"
        );
        update_permissions(&kernel, &read, full_access());
        for (name, path) in [("a", &a), ("b", &b)] {
            read.call_id = format!("call:shot-{name}");
            read.attempt_id = format!("attempt:shot-{name}");
            read.input["path"] = json!(path);
            if name == "b" {
                read.input["requestFileAccess"] =
                    json!({"read":[path], "reason":"Read this screenshot"});
            }
            let reply = kernel.execute(read.clone()).unwrap();
            assert_eq!(reply["status"], "completed", "{reply}");
            assert_eq!(reply["record"]["authority"]["source"], "userSetting");
            assert_eq!(
                reply["record"]["output"]["artifacts"][0]["contentType"],
                "image/png"
            );
        }
        let environment = kernel.prepare_tool(&read).unwrap().file_environment();
        assert!(kernel
            .journal
            .file_authorizations(&read.session_id, &read.run_id, &environment)
            .unwrap()
            .is_empty());
        // A fresh call after switching back must not inherit either read.
        update_permissions(
            &kernel,
            &read,
            json!({"agent.permissions.shellAccess":"workspace"}),
        );
        read.call_id = "call:after-switch".into();
        read.attempt_id = "attempt:after-switch".into();
        assert_eq!(kernel.execute(read).unwrap()["status"], "approvalRequired");
    }

    #[test]
    fn full_access_read_does_not_authorize_broader_scopes_or_writes() {
        let resources = resources();
        let dir = resources.0.join("outside");
        let file = dir.join("target.txt");
        let (kernel, mut read, _) = kernel_with_request(
            resources.clone(),
            "fs.read",
            json!({"workspaceId":"workspace:test", "path":file}),
        );
        update_permissions(&kernel, &read, full_access());
        for extra in [json!({"read":[dir]}), json!({"write":[file]})] {
            read.input["requestFileAccess"] = extra;
            let effect = kernel.prepare_tool(&read).unwrap();
            assert!(matches!(
                kernel.admit(&read, &effect).unwrap(),
                Admission::ApprovalRequired
            ));
        }
        let (kernel, write, _) = kernel_with_request(
            resources,
            "fs.write",
            json!({"workspaceId":"workspace:test", "path":file, "content":"changed"}),
        );
        update_permissions(&kernel, &write, full_access());
        assert_eq!(kernel.execute(write).unwrap()["status"], "approvalRequired");
        assert_eq!(std::fs::read_to_string(file).unwrap(), "original");
    }
}
