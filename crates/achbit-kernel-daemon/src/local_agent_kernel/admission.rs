use super::*;

pub(super) enum CheckedGrant {
    Current(String),
    Invalidated(&'static str),
}

impl LocalAgentKernel {
    pub(super) fn admit(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &PreparedEffect,
    ) -> Result<Admission, LocalAgentKernelError> {
        if self
            .journal
            .run_is_settled(&request.session_id, &request.run_id)?
        {
            return Ok(Admission::denied(
                "run_already_settled",
                "All authorizations expired when this run settled.",
            ));
        }
        if let Some(denied) = policy_denial(prepared) {
            return Ok(denied);
        }
        if prepared.permissions.requested_plan == Some(RequestedPlanStage::Preparing)
            && !matches!(
                prepared.scope,
                PreparedEffectScope::LocalRead | PreparedEffectScope::WorkspaceRead
            )
        {
            return Ok(Admission::denied(
                "plan_confirmation_required",
                "Confirm the task plan first.",
            ));
        }
        if let PreparedToolInput::Container { input, target } = &prepared.input {
            if input.action == "inspect" {
                return Ok(Admission::Allowed(
                    json!({"decision":"allow","source":"containerInspection"}),
                ));
            }
            if let Some(decision) = self.admit_call_authority(request, prepared)? {
                return Ok(decision);
            }
            if prepared
                .binding
                .container_adapter()
                .expect("container binding")
                .owns(target)
            {
                return Ok(Admission::Allowed(
                    json!({"decision":"allow","source":"containerCreation","containerId":target["id"]}),
                ));
            }
            if input.action == "exec" {
                for scope in ["runContainer", "sessionContainer"] {
                    if let Some(authority) = self.execution_authority(request, scope, target)? {
                        return Ok(Admission::Allowed(authority));
                    }
                }
            }
            if prepared.permissions.shell == ShellApprovalMode::Allow {
                return Ok(Admission::Allowed(
                    json!({"decision":"allow","source":"userSetting","authorityId":"agent.permissions.shell"}),
                ));
            }
            return Ok(Admission::ApprovalRequired);
        }
        // Project scope is independent of a concrete execution approval.
        let workspace_authority = if !is_shell_tool(&prepared.operation)
            && (prepared.scope == PreparedEffectScope::WorkspaceMutation
                || (prepared.scope == PreparedEffectScope::Process
                    && prepared.process_workspace_mode.as_deref() == Some("write")))
        {
            match self.admit_workspace_mutation(request, prepared)? {
                Admission::Allowed(authority) => Some(authority),
                other => return Ok(other),
            }
        } else {
            None
        };
        // Reuse the exact call grant only within this admission. Other policy
        // gates and the fresh admission after the mutation lock still apply.
        let approved_files = if prepared.file_authority_required && !prepared.is_host_process() {
            match self.admit_call_authority(request, prepared)? {
                Some(Admission::Allowed(authority)) => Some(authority),
                Some(other) => return Ok(other),
                None if request.non_workspace_authority.is_none()
                    && prepared.full_access_covers_file_read() =>
                {
                    return self.admit_non_workspace(
                        request,
                        prepared,
                        PreparedEffectScope::External,
                    );
                }
                None => return Ok(Admission::ApprovalRequired),
            }
        } else {
            None
        };
        if prepared.is_host_process()
            && !is_shell_tool(&prepared.operation)
            && prepared.permissions.external == PermissionMode::Deny
        {
            return self.admit_non_workspace(request, prepared, PreparedEffectScope::External);
        }
        if is_shell_tool(&prepared.operation) {
            return self.admit_shell(request, prepared, approved_files);
        }
        if matches!(
            prepared.scope,
            PreparedEffectScope::Network | PreparedEffectScope::External
        ) && prepared.permissions.mode(prepared.scope) == Some(PermissionMode::Deny)
        {
            return self.admit_non_workspace(request, prepared, prepared.scope);
        }
        if let Some(authority) = approved_files {
            return Ok(Admission::Allowed(authority));
        }
        if let Some(decision) = self.admit_call_authority(request, prepared)? {
            return Ok(decision);
        }
        // A GitHub account or a broad external grant is not approval for publishing
        // this specific change. A matching per-call grant was checked above.
        if prepared.is_github_write() || prepared.is_plugin_setup() {
            return Ok(Admission::ApprovalRequired);
        }
        if prepared.binding.is_internal_preview() {
            return Ok(Admission::Allowed(
                json!({"decision":"allow","source":"internalPreview"}),
            ));
        }
        match prepared.scope {
            PreparedEffectScope::LocalRead => Ok(Admission::Allowed(
                json!({"decision":"allow", "source":"localRead"}),
            )),
            PreparedEffectScope::WorkspaceRead => {
                let workspace_id = prepared
                    .workspace_id
                    .as_deref()
                    .expect("prepared workspace");
                Ok(Admission::Allowed(json!({
                    "decision": "allow",
                    "source": "workspaceBinding",
                    "workspaceId": workspace_id,
                })))
            }
            PreparedEffectScope::Process => {
                if prepared.process_workspace_mode.as_deref() == Some("write") {
                    let workspace_authority = workspace_authority.expect("workspace admission");
                    if prepared.process_execution_scope.as_deref() != Some("host") {
                        return Ok(Admission::Allowed(workspace_authority));
                    }
                    return match self.admit_non_workspace(
                        request,
                        prepared,
                        PreparedEffectScope::External,
                    )? {
                        Admission::Allowed(external_authority) => Ok(Admission::Allowed(json!({
                            "decision": "allow", "source": "composite",
                            "workspaceAuthority": workspace_authority,
                            "externalAuthority": external_authority,
                        }))),
                        other => Ok(other),
                    };
                }
                Ok(Admission::Allowed(json!({
                    "decision": "allow", "source": "workspaceBinding",
                    "workspaceId": prepared.workspace_id,
                })))
            }
            PreparedEffectScope::WorkspaceMutation => Ok(Admission::Allowed(
                workspace_authority.expect("workspace admission"),
            )),
            PreparedEffectScope::Network | PreparedEffectScope::External => {
                self.admit_non_workspace(request, prepared, prepared.scope)
            }
        }
    }

    pub(super) fn execution_authority(
        &self,
        request: &LocalToolExecutionRequest,
        scope: &str,
        context: &Value,
    ) -> Result<Option<Value>, LocalAgentKernelError> {
        Ok(self.journal.execution_authority(
            &request.session_id,
            &request.run_id,
            scope,
            context,
        )?)
    }

    fn admit_shell(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &PreparedEffect,
        approved_files: Option<Value>,
    ) -> Result<Admission, LocalAgentKernelError> {
        if !prepared.is_host_process()
            && prepared.file_access.network_access
            && prepared.permissions.network == PermissionMode::Deny
        {
            return Ok(Admission::denied(
                "network_denied",
                "Current permissions prohibit network access.",
            ));
        }
        let rule = prepared.command_rule();
        if rule == Some("deny") {
            return Ok(Admission::denied(
                "command_rule_denied",
                "A user command rule blocked this action.",
            ));
        }
        let workspace = if prepared.process_workspace_mode.as_deref() == Some("write") {
            match self.admit_workspace_mutation(request, prepared)? {
                Admission::Allowed(authority) => authority,
                // A concrete Host request can be authorized before a project Plan exists.
                // It gains no workspace authority, and cannot extend an existing Plan.
                _ if prepared.is_host_process()
                    && !self.workspace_plan_authority(request, prepared)?.1 =>
                {
                    Value::Null
                }
                denied => return Ok(denied),
            }
        } else {
            json!({"decision":"allow","source":"workspaceBinding","workspaceId":prepared.workspace_id})
        };
        let decision = match approved_files {
            Some(authority) => Some(Admission::Allowed(authority)),
            None => self.admit_call_authority(request, prepared)?,
        };
        if let Some(decision) = decision {
            return Ok(match decision {
                Admission::Allowed(authority) => Admission::Allowed(
                    json!({"decision":"allow","source":"composite","workspaceAuthority":workspace,"externalAuthority":authority}),
                ),
                other => other,
            });
        }
        if rule == Some("ask") {
            return Ok(Admission::ApprovalRequired);
        }
        let context = prepared.authorization_context().expect("shell context");
        for scope in [
            "runCommand",
            "sessionCommand",
            "runHostShell",
            "sessionHostShell",
        ] {
            if matches!(scope, "runHostShell" | "sessionHostShell") && !prepared.is_host_process() {
                continue;
            }
            let binding = if matches!(scope, "runHostShell" | "sessionHostShell") {
                prepared
                    .host_shell_authorization_context()
                    .expect("host context")
            } else {
                context.clone()
            };
            if let Some(authority) = self.execution_authority(request, scope, &binding)? {
                return Ok(Admission::Allowed(
                    json!({"decision":"allow","source":"composite","workspaceAuthority":workspace,"externalAuthority":authority}),
                ));
            }
        }
        if !prepared.is_host_process() {
            if prepared.network_request.is_some() && prepared.network_authority.is_none() {
                return Ok(Admission::ApprovalRequired);
            }
            return Ok(Admission::Allowed(match &prepared.network_authority {
                Some(network) => {
                    json!({"decision":"allow","source":"composite","workspaceAuthority":workspace,"networkAuthority":network})
                }
                None => workspace,
            }));
        }
        if rule == Some("allow")
            || (prepared.permissions.shell_full_access
                && prepared.permissions.shell == ShellApprovalMode::Allow)
        {
            return Ok(Admission::Allowed(
                json!({"decision":"allow","source":"composite","workspaceAuthority":workspace,
                "externalAuthority":{"decision":"allow","source":"userSetting","authorityId":if rule == Some("allow") { "user-setting:agent.permissions.commandRules" } else { "user-setting:agent.permissions.shell" }}}),
            ));
        }
        Ok(Admission::ApprovalRequired)
    }

    fn admit_call_authority(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &PreparedEffect,
    ) -> Result<Option<Admission>, LocalAgentKernelError> {
        let Some(authority) = &request.non_workspace_authority else {
            return Ok(None);
        };
        let CheckedGrant::Current(source) = self.check_call_grant(request, prepared, authority)?
        else {
            return Ok(None);
        };
        let fact = json!({"decision":authority.decision,"source":source,"authorityId":authority.authority_id});
        if authority.decision == "allow" {
            return Ok(Some(Admission::Allowed(fact)));
        }
        Ok(Some(Admission::Denied {
            authority: fact,
            error: json!({"code":"tool_effect_denied",
                "message":if source == "agent" { "The delegated reviewer denied this action." } else { "The user denied this action." }}),
        }))
    }

    pub(super) fn check_call_grant(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &PreparedEffect,
        authority: &NonWorkspaceAuthority,
    ) -> Result<CheckedGrant, LocalAgentKernelError> {
        validate_id("authorityId", &authority.authority_id)?;
        let context = prepared.authorization_context();
        self.journal
            .inspect_call_grant(
                &request.session_id,
                &request.run_id,
                &request.call_id,
                &authority.authority_id,
                &authority.decision,
                |grant, revoked| {
                    let source = grant.payload["source"].as_str().unwrap_or("user");
                    if revoked {
                        CheckedGrant::Invalidated("revoked")
                    } else if grant.tool["toolName"] != request.tool_name
                        || grant.tool["input"] != request.input
                        || grant.requested.is_null()
                        || context.as_ref().is_some_and(|context| {
                            grant.requested["preview"]["authorizationContext"] != *context
                        })
                    {
                        CheckedGrant::Invalidated("scopeChanged")
                    } else if source == "agent"
                        && (!prepared.agent_can_review()
                            || grant.review.as_deref() != Some(authority.decision.as_str()))
                    {
                        CheckedGrant::Invalidated("reviewUnavailable")
                    } else {
                        CheckedGrant::Current(source.to_owned())
                    }
                },
            )?
            .ok_or_else(|| {
                LocalAgentKernelError::new(
                    "non_workspace_authority_invalid",
                    "Call approval authority differs from the current journal record.",
                )
            })
    }

    fn admit_non_workspace(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &PreparedEffect,
        scope: PreparedEffectScope,
    ) -> Result<Admission, LocalAgentKernelError> {
        let mode = prepared
            .permissions
            .mode(scope)
            .expect("non-workspace policy");
        match mode {
            PermissionMode::Allow => Ok(Admission::Allowed(json!({
                "decision": "allow",
                "source": "userSetting",
                "authorityId": permission_setting_id(scope),
            }))),
            PermissionMode::Ask | PermissionMode::Review => {
                if scope == PreparedEffectScope::Network {
                    for grant_scope in ["runNetwork", "sessionNetwork"] {
                        if let Some(authority) = self.journal.execution_authority(
                            &request.session_id,
                            &request.run_id,
                            grant_scope,
                            &json!({"kind":"networkTools"}),
                        )? {
                            return Ok(Admission::Allowed(authority));
                        }
                    }
                }
                if prepared.binding.is_browser_page() {
                    if let Some(authority_id) = self
                        .journal
                        .session_browser_authority(&request.session_id)?
                    {
                        return Ok(Admission::Allowed(json!({
                            "decision": "allow", "source": "user", "authorityId": authority_id,
                            "authorizationScope": "sessionBrowser",
                        })));
                    }
                }
                Ok(Admission::ApprovalRequired)
            }
            PermissionMode::Deny => Ok(Admission::Denied {
                authority: json!({
                    "decision": "deny",
                    "source": "userSetting",
                    "reason": "User settings denied this effect outside the workspace.",
                }),
                error: json!({
                    "code": "tool_effect_denied_by_setting",
                    "message": "User settings denied this effect outside the workspace.",
                }),
            }),
        }
    }

    fn admit_workspace_mutation(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &PreparedEffect,
    ) -> Result<Admission, LocalAgentKernelError> {
        if prepared.external_file_target() {
            return Ok(Admission::Allowed(
                json!({"decision":"allow","source":"fileResource"}),
            ));
        }
        if let Some(WorkspacePolicy {
            id,
            access: WorkspaceAccess::SessionWorkdir(owner),
            ..
        }) = &prepared.workspace_policy
        {
            return Ok(Admission::Allowed(json!({
                "decision": "allow", "source": "sessionWorkdir",
                "sessionId": owner, "workspaceId": id,
            })));
        }
        let (authority, has_confirmed_plan) = self.workspace_plan_authority(request, prepared)?;
        if let Some(authority) = authority {
            return Ok(Admission::Allowed(authority));
        }
        if !has_confirmed_plan
            && prepared.permissions.workspace_mutation == WorkspaceMutationMode::Allow
        {
            return Ok(Admission::Allowed(json!({
                "decision": "allow",
                "source": "userSetting",
                "authorityId": "user-setting:agent.permissions.workspaceMutation",
                "workspaceId": prepared.workspace_policy.as_ref().map(|policy| &policy.id),
            })));
        }
        Ok(Admission::Denied {
            authority: json!({"decision":"deny","source":"planScope"}),
            error: json!({"code":"plan_scope_required",
                "message":"Action not executed. The confirmed plan does not cover this target. Publish or revise the plan with the reason and additional targets. Execution approval cannot replace plan confirmation."}),
        })
    }

    pub(super) fn workspace_plan_authority(
        &self,
        request: &LocalToolExecutionRequest,
        prepared: &PreparedEffect,
    ) -> Result<(Option<Value>, bool), LocalAgentKernelError> {
        let Some(policy) = &prepared.workspace_policy else {
            return Ok((None, false));
        };
        let mut scoped = prepared.clone();
        scoped.workspace_id = Some(policy.id.clone());
        scoped.logical_targets = prepared
            .private_resolved_targets
            .iter()
            .map(|target| {
                Path::new(target)
                    .strip_prefix(&policy.root)
                    .map(|path| {
                        if path.as_os_str().is_empty() {
                            ".".to_string()
                        } else {
                            path.to_string_lossy().replace('\\', "/")
                        }
                    })
                    .unwrap_or_else(|_| target.clone())
            })
            .collect();
        let prepared = &scoped;
        let committed = self.journal.active_plan_authorities(&request.session_id)?;
        let delegated = self
            .journal
            .delegated_plan_authorities(&request.session_id, &request.run_id)?;
        let mut has_confirmed_plan = false;
        for authority in committed.iter().flatten().chain(&delegated) {
            has_confirmed_plan |= self
                .plan_authority_in_workspace(authority, policy)?
                .is_some();
        }
        for authority in request.plan_authorities.iter().chain(&delegated) {
            let local = authority_matches_identity(
                authority,
                &request.session_id,
                &request.run_id,
                authority["workspaceId"].as_str(),
            ) && committed
                .as_ref()
                .is_some_and(|values| values.contains(authority));
            let inherited = delegated.contains(authority);
            if !local && !inherited {
                continue;
            }
            let Some(scoped_authority) = self.plan_authority_in_workspace(authority, policy)?
            else {
                continue;
            };
            if authority_covers(&scoped_authority, prepared) {
                let writable_paths: Vec<Value> = scoped_authority["coveredOperations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|operation| {
                        operation["operation"] == prepared.operation
                            && operation["workspaceId"].as_str() == prepared.workspace_id.as_deref()
                    })
                    .flat_map(|operation| {
                        operation["writablePaths"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .cloned()
                    })
                    .collect();
                return Ok((
                    Some(json!({
                        "decision": "allow",
                        "source": "plan",
                        "workspaceId": prepared.workspace_id,
                        "authorityId": authority.get("authorityId"),
                        "planId": authority.get("planId"),
                        "revision": authority.get("revision"),
                        "decisionId": authority.get("decisionId"),
                        "writablePaths": writable_paths,
                    })),
                    true,
                ));
            }
        }
        Ok((None, has_confirmed_plan))
    }

    fn plan_authority_in_workspace(
        &self,
        authority: &Value,
        policy: &WorkspacePolicy,
    ) -> Result<Option<Value>, LocalAgentKernelError> {
        let id = authority["workspaceId"].as_str().ok_or_else(|| {
            LocalAgentKernelError::new(
                "plan_workspace_missing",
                "Plan authority lacks workspaceId.",
            )
        })?;
        if id == policy.id {
            return Ok(Some(authority.clone()));
        }
        let address = self.resolver.resolve(id)?;
        let root = std::fs::canonicalize(address.root).map_err(|error| {
            LocalAgentKernelError::new("workspace_root_unavailable", error.to_string())
        })?;
        if !root.starts_with(&policy.root) || address.access.read_only() {
            return Ok(None);
        }
        let boundary = WorkspaceBoundary::new(root);
        let rebase = |value: &mut Value| -> Result<(), LocalAgentKernelError> {
            let path = value.as_str().ok_or_else(|| {
                LocalAgentKernelError::new("plan_target_invalid", "Plan target must be a path.")
            })?;
            let path = boundary.resolve_mutation(path).map_err(|error| {
                LocalAgentKernelError::new("plan_target_invalid", error.to_string())
            })?;
            let relative = path.strip_prefix(&policy.root).map_err(|error| {
                LocalAgentKernelError::new("plan_target_invalid", error.to_string())
            })?;
            *value = json!(if relative.as_os_str().is_empty() {
                ".".to_string()
            } else {
                relative.to_string_lossy().replace('\\', "/")
            });
            Ok(())
        };
        let mut scoped = authority.clone();
        scoped["workspaceId"] = json!(policy.id);
        for operation in scoped["coveredOperations"]
            .as_array_mut()
            .expect("validated authority")
        {
            operation["workspaceId"] = json!(policy.id);
            if let Some(target) = operation.get_mut("target") {
                rebase(target)?;
            }
            if let Some(paths) = operation
                .get_mut("writablePaths")
                .and_then(Value::as_array_mut)
            {
                for target in paths {
                    rebase(&mut target["path"])?;
                }
            }
        }
        Ok(Some(scoped))
    }

    /// The Kernel decides Plan admission from its published model. A Loop never
    /// determines automatic confirmation from its historical runtime snapshot.
    pub(crate) fn plan_admission(
        &self,
        request: PlanAdmissionRequest,
    ) -> Result<Value, LocalAgentKernelError> {
        crate::local_agent_store::validate_plan_operations(&request.mutation_manifest)?;
        let bindings = self
            .journal
            .run_workspace_binding_ids(&request.session_id, &request.run_id)?;
        let mut workdirs = HashSet::new();
        let mut resolved = HashSet::new();
        let mut workspace_requests = Vec::new();
        for operation in request
            .mutation_manifest
            .as_array()
            .expect("validated manifest")
        {
            let id = operation["workspaceId"]
                .as_str()
                .expect("validated workspace");
            if !bindings.iter().any(|binding| binding == id) {
                if !self
                    .journal
                    .latest_workspace_addresses(&request.session_id, &request.run_id)?
                    .iter()
                    .any(|address| address == id)
                {
                    return Err(LocalAgentKernelError::new(
                        "plan_workspace_binding_invalid",
                        "Plan references an unknown workspace.",
                    ));
                }
                let workspace = self.resolve_owned_workspace(&request.session_id, id)?;
                if !matches!(workspace.access, WorkspaceAccess::Project) {
                    return Err(LocalAgentKernelError::new(
                        "plan_workspace_binding_invalid",
                        "This resource cannot be added to the project workspace.",
                    ));
                }
                let root = std::fs::canonicalize(&workspace.root).map_err(|error| {
                    LocalAgentKernelError::new("workspace_root_unavailable", error.to_string())
                })?;
                if resolved.insert(id) {
                    workspace_requests.push(json!({"workspaceId":id,"rootPath":root}));
                }
                continue;
            }
            if resolved.insert(id)
                && matches!(
                    self.resolve_owned_workspace(&request.session_id, id)?
                        .access,
                    WorkspaceAccess::SessionWorkdir(_)
                )
            {
                workdirs.insert(id);
            }
        }
        let authorities = self
            .journal
            .delegated_plan_authorities(&request.session_id, &request.run_id)?;
        if !workspace_requests.is_empty() {
            if !authorities.is_empty() {
                return Err(LocalAgentKernelError::new(
                    "plan_workspace_binding_invalid",
                    "The new directory exceeds the inherited plan scope. Obtain authorization from the parent task first.",
                ));
            }
            return Ok(
                json!({"source":"user","authorities":[],"workspaceRequests":workspace_requests}),
            );
        }
        let permissions = self
            .journal
            .run_permissions(&request.session_id, &request.run_id)?;
        if permissions.requested_plan.is_some() {
            return Ok(json!({"source":"user","authorities":[]}));
        }
        // An inherited Plan remains the scope ceiling even when the permission
        // mode permits automatic confirmation. Keep its original grant identity.
        let manifest = request
            .mutation_manifest
            .as_array()
            .expect("validated manifest");
        if !manifest.is_empty()
            && manifest.iter().all(|operation| {
                workdirs.contains(
                    operation["workspaceId"]
                        .as_str()
                        .expect("validated workspace"),
                )
            })
        {
            // This is existing directory access, not a new Plan grant. Shell
            // execution still goes through its independent effect admission.
            return Ok(json!({"source":"sessionWorkdir", "authorities":[]}));
        }
        if authorities.is_empty() && permissions.workspace_mutation == WorkspaceMutationMode::Allow
        {
            return Ok(json!({"source":"agent", "authorities":[]}));
        }
        if authorities.is_empty() && permissions.workspace_mutation == WorkspaceMutationMode::Review
        {
            return Ok(json!({"source":"review","authorities":[]}));
        }
        let mut covered = Vec::new();
        for operation in request
            .mutation_manifest
            .as_array()
            .expect("validated manifest")
        {
            if workdirs.contains(
                operation["workspaceId"]
                    .as_str()
                    .expect("validated workspace"),
            ) {
                continue;
            }
            let Some(authority) = authorities.iter().find(|authority| {
                authority["workspaceId"] == operation["workspaceId"]
                    && authority["coveredOperations"]
                        .as_array()
                        .is_some_and(|operations| {
                            operations
                                .iter()
                                .any(|scope| plan_operation_covers(scope, operation))
                        })
            }) else {
                return Ok(json!({"source":"user", "authorities":[]}));
            };
            if !covered.contains(authority) {
                covered.push(authority.clone());
            }
        }
        Ok(json!({"source":if covered.is_empty() {"user"} else {"parent"}, "authorities":covered}))
    }
}

pub(super) fn policy_denial(prepared: &PreparedEffect) -> Option<Admission> {
    // Captured recipe is immutable; other admission checks still run on every allowed target.
    if let Some(scope) = &prepared.generation.permissions.file_scope {
        let read = prepared.operation == "fs.read";
        let is_file = matches!(
            &prepared.input,
            PreparedToolInput::Builtin(
                KernelCanonicalInvocation::FsRead { .. }
                    | KernelCanonicalInvocation::FsWrite { .. }
                    | KernelCanonicalInvocation::FsEdit { .. }
                    | KernelCanonicalInvocation::FsDelete(_)
            )
        );
        let within = prepared.workspace_id.as_deref() == Some(scope.workspace_id.as_str())
            && is_file
            && prepared.file_requests.is_empty()
            && !prepared.private_resolved_targets.is_empty()
            && prepared.workspace_root.as_deref().is_some_and(|root| {
                prepared.private_resolved_targets.iter().all(|target| {
                    Path::new(target)
                        .strip_prefix(root)
                        .ok()
                        .is_some_and(|relative| {
                            scope
                                .write
                                .iter()
                                .chain(scope.read.iter().filter(|_| read))
                                .any(|path| path == "." || relative.starts_with(path))
                        })
                })
            });
        if !within {
            return Some(Admission::denied(
                "agent_file_scope_denied",
                "This operation is outside the assigned file-only scope.",
            ));
        }
    }
    let constraints = prepared.permissions.constraints;
    if prepared.is_plugin_setup()
        && (!constraints.allow_host_execution
            || (prepared.operation == "plugin.install"
                && prepared.permissions.network == PermissionMode::Deny))
    {
        return Some(Admission::denied(
            "permission_policy_denied",
            "Plugin setup is not permitted by the current Host or network policy.",
        ));
    }
    let document_process = prepared.binding.starts_document_process(&prepared.input);
    if document_process
        && prepared.permissions.requested_plan == Some(RequestedPlanStage::Preparing)
    {
        return Some(Admission::denied(
            "plan_confirmation_required",
            "Confirm the task plan before starting the document plugin.",
        ));
    }
    if (!constraints.allow_host_execution || !constraints.allow_external_tools)
        && (prepared.binding.uses_external_runtime() || document_process)
        || !constraints.allow_host_execution
            && (prepared.is_host_process()
                || matches!(prepared.input, PreparedToolInput::Container { .. }))
        || !constraints.allow_external_tools && prepared.scope == PreparedEffectScope::External
    {
        return Some(Admission::denied(
            "permission_policy_denied",
            "The selected Agent policy does not permit this execution route.",
        ));
    }
    let rules = &prepared.permissions.command_denylist;
    let denied = match &prepared.input {
        PreparedToolInput::Builtin(
            KernelCanonicalInvocation::ProcessShell {
                command, terminal, ..
            }
            | KernelCanonicalInvocation::ProcessPowerShell {
                command, terminal, ..
            },
        ) => rules.matching_rule(command).or_else(|| {
            terminal
                .as_ref()
                .and_then(|input| rules.matching_rule(&input.stdin))
        }),
        PreparedToolInput::Container { input, .. } => input
            .command
            .as_deref()
            .and_then(|command| rules.matching_rule(command)),
        _ if prepared.binding.is_browser_service() && prepared.is_host_process() => {
            let arguments = &prepared.canonical_invocation["arguments"];
            arguments["command"].as_str().and_then(|command| {
                arguments["args"].as_array().and_then(|args| {
                    let words = std::iter::once(Some(command.to_owned()))
                        .chain(args.iter().map(|value| value.as_str().map(str::to_owned)))
                        .collect::<Option<Vec<_>>>()?;
                    rules.matching_argv(&words)
                })
            })
        }
        _ => None,
    };
    if let Some(rule) = denied {
        return Some(Admission::Denied {
            authority: json!({"decision":"deny", "source":"userSetting",
                    "authorityId":crate::command_denylist::SETTING, "matchedRule":rule}),
            error: json!({"code":"command_denied_by_rule",
                    "message":format!("Command was not executed: blocked by command rule {rule:?}." )}),
        });
    }
    None
}

pub(super) fn authority_matches_identity(
    authority: &Value,
    session_id: &str,
    run_id: &str,
    workspace_id: Option<&str>,
) -> bool {
    let Some(object) = authority.as_object() else {
        return false;
    };
    let allowed = [
        "authorityId",
        "planId",
        "revision",
        "decisionId",
        "sessionId",
        "runId",
        "workspaceId",
        "coveredOperations",
    ];
    if object.len() != allowed.len() || object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return false;
    }
    object.get("sessionId").and_then(Value::as_str) == Some(session_id)
        && object.get("runId").and_then(Value::as_str) == Some(run_id)
        && object.get("workspaceId").and_then(Value::as_str) == workspace_id
        && object.get("authorityId").and_then(Value::as_str).is_some()
        && object.get("planId").and_then(Value::as_str).is_some()
        && object
            .get("revision")
            .and_then(Value::as_u64)
            .is_some_and(|value| value > 0)
        && object.get("decisionId").and_then(Value::as_str).is_some()
        && object
            .get("coveredOperations")
            .and_then(Value::as_array)
            .is_some()
}

pub(super) fn authority_covers(authority: &Value, prepared: &PreparedEffect) -> bool {
    let mut operation = json!({"workspaceId":prepared.workspace_id,"operation":prepared.operation});
    if is_shell_tool(&prepared.operation) {
        // The process receives the authority's writable paths during preparation.
        // Execution details may vary; a delegated Plan must prove every requested path below.
        operation["writablePaths"] = json!([]);
    } else {
        if prepared.logical_targets.len() != 1 {
            return false;
        }
        operation["target"] = json!(prepared.logical_targets[0]);
        if let Some(kind) = &prepared.delete_target_kind {
            operation["targetKind"] = json!(kind);
        }
    }
    authority["coveredOperations"]
        .as_array()
        .is_some_and(|scopes| {
            scopes
                .iter()
                .any(|scope| plan_operation_covers(scope, &operation))
        })
}

/// Shared effect/Plan coverage: delegation can narrow a confirmed scope, never widen it.
pub(super) fn plan_operation_covers(scope: &Value, operation: &Value) -> bool {
    if scope["workspaceId"] != operation["workspaceId"] {
        return false;
    }
    let Some(name) = operation["operation"].as_str() else {
        return false;
    };
    if is_shell_tool(name) {
        if scope["operation"] != operation["operation"] {
            return false;
        }
        let Some(paths) = scope["writablePaths"].as_array() else {
            return false;
        };
        return operation["writablePaths"]
            .as_array()
            .is_some_and(|requested| {
                requested.iter().all(|target| {
                    paths.iter().any(|allowed| {
                        let (Some(path), Some(boundary)) =
                            (target["path"].as_str(), allowed["path"].as_str())
                        else {
                            return false;
                        };
                        match allowed["kind"].as_str() {
                            Some("file") => target["kind"] == "file" && path == boundary,
                            Some("directory") => Path::new(path).starts_with(Path::new(boundary)),
                            _ => false,
                        }
                    })
                })
            });
    }
    let same_operation = scope["operation"] == operation["operation"]
        || matches!(
            name,
            "fs.write" | "fs.edit" | "document.render" | "browser.capture"
        ) && matches!(
            scope["operation"].as_str(),
            Some("fs.write" | "fs.edit" | "document.render" | "browser.capture")
        );
    if !same_operation {
        return false;
    }
    let (Some(target), Some(boundary)) = (operation["target"].as_str(), scope["target"].as_str())
    else {
        return false;
    };
    if name == "fs.delete" {
        return target == boundary
            && scope["targetKind"] == operation["targetKind"]
            && scope.as_object().is_some_and(|object| object.len() == 4);
    }
    match scope["targetKind"].as_str() {
        Some("directoryTree") => {
            scope.as_object().is_some_and(|object| object.len() == 4)
                && Path::new(target).starts_with(Path::new(boundary))
                && (target != boundary || operation["targetKind"] == "directoryTree")
        }
        Some("file") => {
            scope.as_object().is_some_and(|object| object.len() == 4)
                && operation["targetKind"] != "directoryTree"
                && target == boundary
        }
        None => {
            scope.as_object().is_some_and(|object| object.len() == 3)
                && operation["targetKind"] != "directoryTree"
                && target == boundary
        }
        _ => false,
    }
}

pub(super) fn permission_mode(
    settings: &Value,
    key: &'static str,
    default: PermissionMode,
) -> Result<PermissionMode, LocalAgentKernelError> {
    let Some(value) = settings.get(key) else {
        return Ok(default);
    };
    match value.as_str() {
        Some("allow") => Ok(PermissionMode::Allow),
        Some("ask") => Ok(PermissionMode::Ask),
        Some("review") => Ok(PermissionMode::Review),
        Some("deny") => Ok(PermissionMode::Deny),
        _ => Err(LocalAgentKernelError::new(
            "agent_permission_setting_invalid",
            format!("{key} must be ask, review, allow or deny."),
        )),
    }
}

pub(super) fn workspace_mutation_mode(
    settings: &Value,
) -> Result<WorkspaceMutationMode, LocalAgentKernelError> {
    let Some(mode) = settings.get("agent.permissions.workspaceMutation") else {
        return Ok(WorkspaceMutationMode::Allow);
    };
    match mode.as_str() {
        Some("plan") => Ok(WorkspaceMutationMode::Plan),
        Some("review") => Ok(WorkspaceMutationMode::Review),
        Some("allow") => Ok(WorkspaceMutationMode::Allow),
        _ => Err(LocalAgentKernelError::new(
            "agent_permission_setting_invalid",
            "agent.permissions.workspaceMutation must be plan, review or allow.",
        )),
    }
}

pub(super) fn permission_setting_id(scope: PreparedEffectScope) -> &'static str {
    match scope {
        PreparedEffectScope::Network => "user-setting:agent.permissions.networkRead",
        PreparedEffectScope::External => "user-setting:agent.permissions.external",
        PreparedEffectScope::LocalRead
        | PreparedEffectScope::WorkspaceRead
        | PreparedEffectScope::WorkspaceMutation
        | PreparedEffectScope::Process => {
            unreachable!("workspace effects are not setting-authorized")
        }
    }
}
