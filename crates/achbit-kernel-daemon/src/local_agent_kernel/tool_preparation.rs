use super::*;

impl LocalAgentKernel {
    pub(super) fn validate_session_snapshot(
        &self,
        request: &LocalToolExecutionRequest,
    ) -> Result<(), LocalAgentKernelError> {
        if !self.journal.has_workspace_binding_view(
            &request.session_id,
            &request.run_id,
            &request.workspace_bindings,
        )? {
            return Err(LocalAgentKernelError::new(
                "session_workspace_snapshot_mismatch",
                "Kernel workspaceBindings are outside the committed resource view for this run.",
            ));
        }
        Ok(())
    }

    pub(super) fn prepare_tool(
        &self,
        request: &LocalToolExecutionRequest,
    ) -> Result<PreparedEffect, LocalAgentKernelError> {
        self.prepare_tool_internal(request, true)
    }

    pub(super) fn prepare_tool_target(
        &self,
        request: &LocalToolExecutionRequest,
    ) -> Result<PreparedEffect, LocalAgentKernelError> {
        self.prepare_tool_internal(request, false)
    }

    fn prepare_tool_internal(
        &self,
        request: &LocalToolExecutionRequest,
        include_permissions: bool,
    ) -> Result<PreparedEffect, LocalAgentKernelError> {
        let generation = self.bound_generation(request)?;
        let binding = generation
            .catalog
            .binding(&request.tool_binding_ref, &request.tool_name)
            .map_err(catalog_error)?;
        if (binding.origin() != "coreBuiltin"
            || !matches!(
                request.tool_name.as_str(),
                "fs.read" | "session.read" | "skill.read"
            ))
            && self
                .journal
                .run_restricts_execution(&request.session_id, &request.run_id)?
        {
            return Err(LocalAgentKernelError::new(
                "planner_tool_forbidden",
                "This run may read only authorized evidence.",
            ));
        }
        if binding.availability() == ToolAvailability::Blocked {
            return Err(LocalAgentKernelError::new(
                "tool_blocked",
                format!("Kernel tool {} is currently blocked.", request.tool_name),
            ));
        }
        if binding.is_process() {
            let input = crate::managed_processes::parse(request.input.clone())
                .map_err(|message| LocalAgentKernelError::input("$", "shape", &message, None))?;
            if input.action == "start" {
                let mut inner = request.clone();
                inner.tool_name = input.tool.expect("validated start tool");
                let target_binding = generation
                    .catalog
                    .binding_for_name(&inner.tool_name)
                    .map_err(catalog_error)?;
                if !target_binding.supports_background() {
                    return Err(LocalAgentKernelError::input(
                        "$.tool",
                        "backgroundUnavailable",
                        "Choose one of the installed background execution targets.",
                        None,
                    ));
                }
                inner.tool_binding_ref = target_binding.binding_ref().to_owned();
                inner.input = input.input.expect("validated start input");
                if inner.input.get("workspaceId").is_some()
                    || !target_binding.uses_external_runtime()
                        && inner.input.get("workspace").is_some()
                {
                    return Err(LocalAgentKernelError::input(
                        "$.input",
                        "workspace",
                        "Select workspace on the process call, not inside input.",
                        None,
                    ));
                }
                if matches!(
                    target_binding
                        .effect_scope(&inner.input)
                        .map_err(catalog_error)?,
                    CatalogEffectScope::WorkspaceRead
                        | CatalogEffectScope::WorkspaceMutation
                        | CatalogEffectScope::Process
                ) {
                    if let Some(workspace_id) = input.workspace_id {
                        inner.input["workspaceId"] = json!(workspace_id);
                    }
                }
                let mut prepared = self.prepare_tool_internal(&inner, include_permissions)?;
                prepared.source_binding = Some(binding);
                return Ok(prepared);
            }
        }
        let permissions = self
            .journal
            .run_permissions(&request.session_id, &request.run_id)?;
        let mut prepared = prepare_effect_target(
            &request.tool_name,
            &request.input,
            &request.workspace_bindings,
            generation,
            binding,
            permissions,
            |id| self.resolve_tool_workspace(request, id),
            |root| self.workspace_policy(request, root),
        )?;
        if let Some(root) = prepared.assignment_workdir_root(&request.session_id) {
            if prepared
                .private_resolved_targets
                .iter()
                .any(|target| !Path::new(target).starts_with(root))
            {
                return Err(LocalAgentKernelError::input(
                    "$.path",
                    "assignmentWorkdir",
                    "Select a read target inside the assignment working directory.",
                    None,
                ));
            }
        }
        if !include_permissions {
            return Ok(prepared);
        }
        self.prepare_process_permissions(request, &mut prepared)?;
        self.prepare_file_permissions(request, &mut prepared)?;
        prepared.file_access.sandbox_backend =
            prepared.generation.executor_config.sandbox_backend.clone();
        if let PreparedToolInput::Container { input, target } = &mut prepared.input {
            *target = prepared
                .binding
                .container_adapter()
                .expect("container binding")
                .prepare(
                    input,
                    prepared
                        .workspace_root
                        .as_deref()
                        .expect("container workspace"),
                    prepared.file_access.home.as_deref().and_then(Path::parent),
                )
                .map_err(|message| {
                    LocalAgentKernelError::input("$.container", "containerTarget", &message, None)
                })?;
            prepared.canonical_invocation["arguments"] = prepared.input.arguments();
        }

        if is_shell_tool(&prepared.operation) && !prepared.is_host_process() {
            if prepared
                .file_access
                .git_tag_grant
                .as_ref()
                .is_some_and(|g| g.creation.is_some())
            {
                // A separate run/session network grant does not apply to a tag transaction.
                prepared.file_access.network_access = false;
                return Ok(prepared);
            }
            for scope in ["runNetwork", "sessionNetwork"] {
                if let Some(authority) =
                    self.execution_authority(request, scope, &prepared.file_environment())?
                {
                    prepared.network_authority = Some(authority);
                    break;
                }
            }
            if !prepared.file_requests.git_metadata_write.is_empty()
                && prepared.network_request.is_some()
                && prepared.network_authority.is_none()
            {
                return Err(LocalAgentKernelError::input("$.requestNetworkPermission", "separateNetworkGrant", "This Git metadata decision cannot enable networking. Obtain a separate network grant for this environment first.", None));
            }
            prepared.file_access.network_access =
                prepared.network_authority.is_some() || prepared.network_request.is_some();
        }
        Ok(prepared)
    }

    /// Keep binding identities so instruction discovery can distinguish source folders
    /// from supplementary directories on the same request. Exclude private resources.
    pub(crate) fn bound_project_roots<'a>(
        &self,
        workspace_ids: &'a [String],
    ) -> Result<Vec<(&'a str, PathBuf)>, LocalAgentKernelError> {
        let mut roots = Vec::new();
        for workspace_id in workspace_ids {
            let workspace = self.resolver.resolve(workspace_id)?;
            if matches!(workspace.access, WorkspaceAccess::Project) {
                roots.push((workspace_id.as_str(), PathBuf::from(workspace.root)));
            }
        }
        Ok(roots)
    }

    fn resolve_tool_workspace(
        &self,
        request: &LocalToolExecutionRequest,
        workspace: &str,
    ) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
        let resolved = self.resolver.resolve(workspace)?;
        if let WorkspaceAccess::SessionInput(owner) = &resolved.access {
            if owner != &request.session_id && request.tool_name == "fs.read" {
                if let Some(path) = request.input["path"].as_str() {
                    if self
                        .journal
                        .attached_read_paths(&request.session_id, workspace, Some(owner))?
                        .iter()
                        .any(|reference| reference == path)
                    {
                        return Ok(resolved);
                    }
                }
            }
        }
        if let WorkspaceAccess::SessionWorkdir(owner) = &resolved.access {
            if owner != &request.session_id
                && request.tool_name == "fs.read"
                && self.resolver.reads_assignment_workdir(
                    &request.session_id,
                    &request.run_id,
                    workspace,
                    owner,
                )?
            {
                return Ok(resolved);
            }
        }
        Self::check_workspace_owner(resolved, &request.session_id)
    }

    pub(super) fn resolve_owned_workspace(
        &self,
        session_id: &str,
        workspace_id: &str,
    ) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
        Self::check_workspace_owner(self.resolver.resolve(workspace_id)?, session_id)
    }

    fn check_workspace_owner(
        resolved: ResolvedWorkspace,
        session_id: &str,
    ) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
        if resolved
            .access
            .owner_session_id()
            .is_some_and(|owner| owner != session_id)
        {
            return Err(LocalAgentKernelError::input(
                "$.workspaceId",
                "workspaceOwner",
                "This managed directory belongs to another session.",
                None,
            ));
        }
        Ok(resolved)
    }

    /// A resource handle supplies an address. Recorded Run bindings, including
    /// admitted directory additions, identify the project whose policy applies.
    /// A later binding cannot add a new address to an already captured call.
    pub(super) fn workspace_policy(
        &self,
        request: &LocalToolExecutionRequest,
        selected_root: &Path,
    ) -> Result<Option<WorkspacePolicy>, LocalAgentKernelError> {
        let mut policy: Option<WorkspacePolicy> = None;
        let (addresses, formal) =
            self.journal
                .run_workspace_scopes(&request.session_id, &request.run_id, i64::MAX)?;
        for id in addresses {
            if !request.workspace_bindings.contains(&id) {
                continue;
            }
            let binding = self.resolver.resolve(&id)?;
            if binding.access.read_only()
                || binding
                    .access
                    .owner_session_id()
                    .is_some_and(|owner| owner != request.session_id)
                || matches!(binding.access, WorkspaceAccess::Project) && !formal.contains(&id)
            {
                continue;
            }
            let root = std::fs::canonicalize(&binding.root).map_err(|error| {
                LocalAgentKernelError::new("workspace_root_unavailable", error.to_string())
            })?;
            if selected_root.starts_with(&root)
                && policy.as_ref().is_none_or(|current| {
                    root.components().count() > current.root.components().count()
                })
            {
                policy = Some(WorkspacePolicy {
                    id,
                    root,
                    access: binding.access,
                });
            }
        }
        Ok(policy)
    }

    pub(super) fn prepare_process_permissions(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &mut PreparedEffect,
    ) -> Result<(), LocalAgentKernelError> {
        if !is_shell_tool(&prepared.operation) {
            return Ok(());
        }
        let access = prepared
            .workspace_access
            .as_ref()
            .expect("prepared process workspace");
        let host_requested =
            prepared.canonical_invocation["arguments"]["requestHostPermission"].is_string();
        if access.read_only() && host_requested {
            return Err(LocalAgentKernelError::input(
                "$.requestHostPermission", "readOnlyInput",
                "Input snapshots only support sandboxed reads. Use the session working directory for editable copies or a Host permission request.", None,
            ));
        }
        let (plan_authority, _) = self.workspace_plan_authority(request, prepared)?;
        // Select capabilities from committed authorization, never from script text.
        let mode = if !access.read_only()
            && (host_requested
                || prepared.permissions.shell_full_access
                || prepared.workspace_policy.as_ref().is_some_and(|policy| {
                    matches!(policy.access, WorkspaceAccess::SessionWorkdir(_))
                })
                || plan_authority.as_ref().is_some_and(|authority| {
                    authority["writablePaths"]
                        .as_array()
                        .is_some_and(|paths| !paths.is_empty())
                })) {
            KernelWorkspaceMode::Write
        } else {
            KernelWorkspaceMode::Read
        };
        let scope =
            if host_requested || (!access.read_only() && prepared.permissions.shell_full_access) {
                KernelExecutionScope::Host
            } else {
                KernelExecutionScope::Workspace
            };
        let PreparedToolInput::Builtin(invocation) = &mut prepared.input else {
            return Err(LocalAgentKernelError::new(
                "process_binding_invalid",
                "Shell binding is not a Kernel process tool.",
            ));
        };
        match invocation {
            KernelCanonicalInvocation::ProcessShell {
                workspace_mode,
                execution_scope,
                ..
            }
            | KernelCanonicalInvocation::ProcessPowerShell {
                workspace_mode,
                execution_scope,
                ..
            } => {
                *workspace_mode = mode;
                *execution_scope = scope;
            }
            _ => {
                return Err(LocalAgentKernelError::new(
                    "process_binding_invalid",
                    "Shell binding has no process invocation.",
                ))
            }
        }
        prepared.process_workspace_mode = Some(mode.as_str().into());
        prepared.process_execution_scope = Some(scope.as_str().into());
        prepared.canonical_invocation["arguments"] = prepared.input.arguments();
        Ok(())
    }
}

/// Resolve the actual catalog binding and targets independently of the caller's
/// lifecycle. Session and direct operations supply their own proven scope.
pub(super) fn prepare_effect_target(
    tool_name: &str,
    call_input: &Value,
    workspace_bindings: &[String],
    generation: Arc<KernelGeneration>,
    binding: PreparedCatalogBinding,
    permissions: LocalAgentPermissionPolicy,
    resolve_workspace: impl Fn(&str) -> Result<ResolvedWorkspace, LocalAgentKernelError>,
    resolve_policy: impl Fn(&Path) -> Result<Option<WorkspacePolicy>, LocalAgentKernelError>,
) -> Result<PreparedEffect, LocalAgentKernelError> {
    let scope = match binding.effect_scope(&call_input).map_err(catalog_error)? {
        CatalogEffectScope::LocalRead => PreparedEffectScope::LocalRead,
        CatalogEffectScope::WorkspaceRead => PreparedEffectScope::WorkspaceRead,
        CatalogEffectScope::WorkspaceMutation => PreparedEffectScope::WorkspaceMutation,
        CatalogEffectScope::Process => PreparedEffectScope::Process,
        CatalogEffectScope::Network => PreparedEffectScope::Network,
        CatalogEffectScope::External => PreparedEffectScope::External,
    };
    let mut tool_input = call_input.clone();
    let network_request = if is_shell_tool(&tool_name) {
        tool_input
            .as_object_mut()
            .and_then(|input| input.remove("requestNetworkPermission"))
            .map(|value| {
                value
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 1024)
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        LocalAgentKernelError::input(
                            "$.requestNetworkPermission",
                            "reason",
                            "Provide a short reason for network access.",
                            None,
                        )
                    })
            })
            .transpose()?
    } else {
        None
    };
    let file_requests = if is_shell_tool(&tool_name)
        || matches!(tool_name, "fs.read" | "fs.write" | "fs.edit" | "fs.delete")
    {
        tool_input
            .as_object_mut()
            .and_then(|input| input.remove("requestFileAccess"))
            .map(serde_json::from_value::<RequestedFiles>)
            .transpose()
            .map_err(|error| {
                LocalAgentKernelError::input(
                    "$.requestFileAccess",
                    "fileAccess",
                    &error.to_string(),
                    None,
                )
            })?
            .unwrap_or_default()
    } else {
        RequestedFiles::default()
    };
    // Controls address the already admitted job; the Provider's default workspace selector is unused.
    if binding.is_process() {
        tool_input
            .as_object_mut()
            .expect("validated process input")
            .remove("workspaceId");
    }
    let workspace_id = match scope {
        PreparedEffectScope::WorkspaceRead
        | PreparedEffectScope::WorkspaceMutation
        | PreparedEffectScope::Process => Some(take_workspace_id(&mut tool_input)?),
        PreparedEffectScope::LocalRead
        | PreparedEffectScope::Network
        | PreparedEffectScope::External => {
            if tool_input.get("workspaceId").is_some() {
                return Err(LocalAgentKernelError::input(
                    "$.workspaceId",
                    "additionalProperties",
                    "Non-workspace tools cannot specify workspaceId.",
                    None,
                ));
            }
            None
        }
    };
    if let Some(workspace_id) = workspace_id.as_deref() {
        if !workspace_bindings.iter().any(|id| id == workspace_id) {
            let mut error = LocalAgentKernelError::input("$.workspaceId", "workspaceBinding",
                    "Tool workspace outside the current directory set. Choose a bound directory or confirm a new location with the user.", None);
            error.code = "workspace_not_bound";
            return Err(error);
        }
    }
    let input = binding.canonicalize(tool_input).map_err(catalog_error)?;
    let arguments = input.arguments();
    let mut workspace_access = None;
    let mut logical_targets = input.logical_targets();
    if matches!(
        scope,
        PreparedEffectScope::Network | PreparedEffectScope::External
    ) {
        if let Some(target) = binding.logical_target() {
            logical_targets.push(target.to_string());
        }
    }
    if let PreparedToolInput::Builtin(canonical) = &input {
        if let Some(target) = resolved_network_target(canonical, &generation.executor_config)
            .map_err(|error| LocalAgentKernelError::new("tool_target_invalid", error.to_string()))?
        {
            logical_targets.push(target);
            logical_targets.sort();
            logical_targets.dedup();
        }
    }
    let (workspace_root, private_resolved_targets) = match workspace_id.as_deref() {
        Some(workspace_id) => {
            let resolved = resolve_workspace(workspace_id)?;
            if resolved.access.read_only() && scope == PreparedEffectScope::WorkspaceMutation {
                let mut error = LocalAgentKernelError::input(
                        "$.workspaceId", "readOnlyInput",
                        "Session input snapshots are read-only. Read directly or open in the built-in browser. Preview edits can use a copy in the bound session working directory.",
                        None,
                    );
                error.code = "input_resource_read_only";
                return Err(error);
            }
            workspace_access = Some(resolved.access);
            let root = resolved.root;
            let canonical_root = std::fs::canonicalize(&root).map_err(|error| {
                LocalAgentKernelError::new(
                    "workspace_root_unavailable",
                    format!("Workspace root unavailable: {error}"),
                )
            })?;
            if !canonical_root.is_dir() {
                return Err(LocalAgentKernelError::new(
                    "workspace_root_invalid",
                    "Workspace root is not a directory.",
                ));
            }
            let boundary = WorkspaceBoundary::new(canonical_root.clone());
            let resolve_target = |target: &str| {
                if std::path::Path::new(target).is_absolute() {
                    achbit_kernel_runtime::file_access::resolve_path(std::path::Path::new(target))
                } else {
                    match scope {
                        PreparedEffectScope::WorkspaceRead | PreparedEffectScope::Process => {
                            boundary.resolve_read(target)
                        }
                        PreparedEffectScope::WorkspaceMutation => boundary.resolve_mutation(target),
                        PreparedEffectScope::LocalRead
                        | PreparedEffectScope::Network
                        | PreparedEffectScope::External => {
                            unreachable!("workspace target scope")
                        }
                    }
                }
            };
            let private = logical_targets
                .iter()
                .map(|target| {
                    resolve_target(target)
                        .map(|path| path.to_string_lossy().to_string())
                        .map_err(|error| {
                            let mut failure = LocalAgentKernelError::new(
                                "workspace_target_invalid",
                                error.to_string(),
                            );
                            // Target I/O failures belong to this invocation. Resolver,
                            // workspace-root and record-store failures keep their error path.
                            if matches!(error, achbit_kernel_abi::KernelError::Other(_)) {
                                failure.input_issues = Some(vec![ToolInputIssue::new(
                                    if arguments.get("path").is_some() {
                                        "$.path"
                                    } else {
                                        "$"
                                    },
                                    "workspaceTarget",
                                    &failure.message,
                                    None,
                                )]);
                            }
                            failure
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            (Some(canonical_root.to_string_lossy().to_string()), private)
        }
        None => (None, Vec::new()),
    };
    let delete_target_kind = match &input {
        PreparedToolInput::Builtin(KernelCanonicalInvocation::FsDelete(
            KernelDeleteTarget::File { .. },
        )) => Some("file".to_owned()),
        PreparedToolInput::Builtin(KernelCanonicalInvocation::FsDelete(
            KernelDeleteTarget::DirectoryTree { .. },
        )) => Some("directoryTree".to_owned()),
        _ => None,
    };
    let (process_workspace_mode, process_execution_scope) = match &input {
        PreparedToolInput::Builtin(
            KernelCanonicalInvocation::ProcessShell {
                workspace_mode,
                execution_scope,
                ..
            }
            | KernelCanonicalInvocation::ProcessPowerShell {
                workspace_mode,
                execution_scope,
                ..
            },
        ) => (
            Some(workspace_mode.as_str().to_owned()),
            Some(execution_scope.as_str().to_owned()),
        ),
        _ => (None, None),
    };
    // Project mutation policy is never consumed by a read.
    let workspace_policy = match workspace_root.as_deref() {
        Some(root) if scope != PreparedEffectScope::WorkspaceRead => {
            resolve_policy(Path::new(root))?
        }
        _ => None,
    };
    let prepared = PreparedEffect {
        permissions: permissions.with_constraints(generation.permissions.constraints),
        generation,
        binding,
        source_binding: None,
        scope,
        workspace_id,
        operation: tool_name.to_owned(),
        logical_targets,
        private_resolved_targets,
        canonical_invocation: json!({
            "toolName": tool_name,
            "arguments": arguments,
        }),
        input,
        workspace_root,
        workspace_access,
        workspace_policy,
        delete_target_kind,
        process_workspace_mode,
        process_execution_scope,
        file_requests,
        file_access: FileAccessScope::default(),
        file_authority_required: false,
        git_write_requested: false,
        network_request,
        network_authority: None,
    };
    Ok(prepared)
}
