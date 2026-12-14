use super::*;

#[test]
fn session_workdir_writes_remain_authorized_during_a_plan_and_check_owner() {
    struct Workdir {
        path: PathBuf,
        owner: String,
    }
    impl WorkspaceResolverPort for Workdir {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: self.path.to_string_lossy().into(),
                access: WorkspaceAccess::SessionWorkdir(self.owner.clone()),
            })
        }
    }
    impl Drop for Workdir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.path).unwrap();
        }
    }
    let path = std::env::temp_dir().join(random_id("session-draft").unwrap().replace(':', "-"));
    std::fs::create_dir(&path).unwrap();
    let root = Arc::new(Workdir {
        path,
        owner: "session:reject".into(),
    });
    let (mut kernel, mut request, _) = kernel_with_request(
        root.clone(),
        "fs.write",
        json!({"workspaceId":"workspace:test", "path":"preview.html", "content":"<button>First</button>"}),
    );
    kernel.output_root = root.path.join("tool-outputs");
    kernel.journal.append(&json!({"type":"plan.published", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:plan",
        "payload":{"providerCallId":"provider:plan", "planId":"plan:inspect", "revision":1, "title":"Inspect", "summary":"No project writes", "steps":[{"stepId":"step:check", "title":"Inspect", "details":"Inspect project", "verification":["Report findings"]}], "mutationManifest":[]}})).unwrap();
    kernel.journal.append(&json!({"type":"plan.confirmed", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:plan",
        "payload":{"planId":"plan:inspect", "revision":1, "commandId":"command:plan", "decisionId":"decision:plan", "authorities":[]}})).unwrap();
    let first = kernel.execute(request.clone()).unwrap();
    assert_eq!(first["record"]["outcome"], "completed");
    assert_eq!(first["record"]["authority"]["source"], "sessionWorkdir");
    request.call_id = "call:revise".into();
    request.attempt_id = "attempt:revise".into();
    request.input["content"] = json!("<button style=\"background:white\">First</button>");
    assert_eq!(
        kernel.execute(request).unwrap()["record"]["outcome"],
        "completed"
    );
    assert_eq!(
        std::fs::read_to_string(root.path.join("preview.html")).unwrap(),
        "<button style=\"background:white\">First</button>"
    );

    let path = std::env::temp_dir().join(random_id("other-draft").unwrap().replace(':', "-"));
    std::fs::create_dir(&path).unwrap();
    let other = Arc::new(Workdir {
        path,
        owner: "session:other".into(),
    });
    let (kernel, request, _) = kernel_with_request(
        other.clone(),
        "fs.write",
        json!({"workspaceId":"workspace:test", "path":"preview.html", "content":"not authorized"}),
    );
    let rejected = kernel.execute(request).unwrap();
    assert_eq!(rejected["status"], "inputRejected");
    assert!(!other.path.join("preview.html").exists());
}

#[test]
fn workdir_plan_admission_preserves_shell_and_parent_scope() {
    struct Workspaces;
    impl WorkspaceResolverPort for Workspaces {
        fn resolve(&self, id: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: match id {
                    "workspace:test" => WorkspaceAccess::SessionWorkdir("session:reject".into()),
                    "workspace:other" => WorkspaceAccess::SessionWorkdir("session:other".into()),
                    _ => WorkspaceAccess::Project,
                },
            })
        }
    }
    let (kernel, request, _) = kernel_with_workspaces(
        Arc::new(Workspaces),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test", "command":"printf approved", "requestHostPermission":"Inspect the host environment"}),
        crate::local_agent_product_tools::test_product_tools(),
        KernelExecutorConfig::default(),
        json!([{"workspaceId":"workspace:test","displayName":"Draft"},
            {"workspaceId":"workspace:project","displayName":"Project"},
            {"workspaceId":"workspace:other","displayName":"Other"}]),
    );
    enable_manual_plan(&kernel, &request);
    let admission = |manifest| {
        kernel.plan_admission(PlanAdmissionRequest {
            session_id: request.session_id.clone(),
            run_id: request.run_id.clone(),
            mutation_manifest: manifest,
        })
    };
    let temp = json!([
        {"workspaceId":"workspace:test","operation":"fs.write","target":"draft.txt"},
        {"workspaceId":"workspace:test","operation":SHELL_TOOL,"command":"printf approved",
            "writablePaths":[{"path":"drafts","kind":"directory"}]}]);
    assert_eq!(
        admission(temp.clone()).unwrap(),
        json!({"source":"sessionWorkdir","authorities":[]})
    );
    assert!(matches!(
        kernel
            .admit(&request, &kernel.prepare_tool(&request).unwrap())
            .unwrap(),
        Admission::ApprovalRequired
    ));
    assert_eq!(
        admission(
            json!([{"workspaceId":"workspace:other","operation":"fs.write","target":"draft.txt"}])
        )
        .unwrap_err()
        .code,
        "tool_input_invalid"
    );
    assert_eq!(
        admission(
            json!([{"workspaceId":"workspace:unbound","operation":"fs.write","target":"draft.txt"}])
        )
        .unwrap_err()
        .code,
        "plan_workspace_binding_invalid"
    );
    let project =
        json!({"workspaceId":"workspace:project","operation":"fs.write","target":"report.txt"});
    let mut mixed = temp.as_array().unwrap().clone();
    mixed.push(project.clone());
    assert_eq!(admission(json!(mixed)).unwrap()["source"], "user");
    let journal = &kernel.journal;
    journal
        .create_session("session:parent", "Parent", &json!([]), None, None)
        .unwrap();
    let runtime = journal
        .read_events(&request.session_id, 0)
        .unwrap()
        .into_iter()
        .find(|event| event["type"] == "run.started")
        .unwrap()["payload"]["runtimeSnapshot"]
        .clone();
    journal.append(&json!({"type":"run.started","sessionId":"session:parent","runId":"run:parent",
        "payload":{"inputMessageId":"message:parent","workspaceBindings":[{"workspaceId":"workspace:project","displayName":"Project"}],"runtimeSnapshot":runtime}})).unwrap();
    let authority = json!({"authorityId":"authority:project","planId":"plan:project","revision":1,
        "decisionId":"decision:project","sessionId":"session:parent","runId":"run:parent","workspaceId":"workspace:project","coveredOperations":[project]});
    journal.append(&json!({"type":"plan.published","sessionId":"session:parent","runId":"run:parent","callId":"call:plan",
        "payload":{"providerCallId":"provider:plan","planId":"plan:project","revision":1,"title":"Report","summary":"Write the report",
            "steps":[{"stepId":"write","title":"Write","details":"Write report.txt"}],"mutationManifest":[project]}})).unwrap();
    journal.append(&json!({"type":"plan.confirmed","sessionId":"session:parent","runId":"run:parent","callId":"call:plan",
        "payload":{"planId":"plan:project","revision":1,"commandId":"confirm:project","decisionId":"decision:project","source":"user","authorities":[authority]}})).unwrap();
    journal.append(&json!({"type":"agent.task.created","sessionId":"session:parent","runId":"run:parent","callId":"call:spawn",
        "payload":{"taskId":"task:child","agentSessionId":request.session_id,"capabilities":{"messaging":true,"continuation":true,"delegation":true},
            "createsAgent":false,"displayName":"Writer","text":"Write report","delivery":"async"}})).unwrap();
    journal
        .append(
            &json!({"type":"agent.task.started","sessionId":"session:parent","runId":"run:parent",
        "payload":{"taskId":"task:child","childRunId":request.run_id}}),
        )
        .unwrap();
    assert_eq!(
        admission(temp).unwrap(),
        json!({"source":"sessionWorkdir","authorities":[]})
    );
    assert_eq!(
        admission(json!(mixed)).unwrap(),
        json!({"source":"parent","authorities":[authority]})
    );
    mixed.last_mut().unwrap()["target"] = json!("outside.txt");
    assert_eq!(admission(json!(mixed)).unwrap()["source"], "user");
}

#[test]
fn file_requests_cannot_replace_bound_project_write_authority() {
    struct Projects(PathBuf);
    impl WorkspaceResolverPort for Projects {
        fn resolve(&self, id: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: self
                    .0
                    .join(if id == "workspace:test" {
                        "first"
                    } else {
                        "second"
                    })
                    .to_string_lossy()
                    .into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    impl Drop for Projects {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(random_id("bound-projects").unwrap().replace(':', "-"));
    std::fs::create_dir_all(root.join("first")).unwrap();
    std::fs::create_dir_all(root.join("second")).unwrap();
    let projects = Arc::new(Projects(root));
    let (kernel, request, _) = kernel_with_workspaces(
        projects.clone(),
        "fs.write",
        json!({"workspaceId":"workspace:test", "path":projects.0.join("second/result.txt"), "content":"wrong workspace"}),
        crate::local_agent_product_tools::test_product_tools(),
        KernelExecutorConfig::default(),
        json!([{"workspaceId":"workspace:test","displayName":"First"}, {"workspaceId":"workspace:second","displayName":"Second"}]),
    );
    let error = kernel
        .prepare_tool(&request)
        .err()
        .expect("wrong workspace must be rejected");
    let assert_scope_issue = |error: &LocalAgentKernelError, path: &str| {
        assert_eq!(error.code, "tool_input_invalid");
        assert!(
            matches!(error.input_issues.as_deref(), Some([issue]) if issue.path == path && issue.rule == "workspaceWriteScope"),
            "{error:?}"
        );
    };
    assert_scope_issue(&error, "$.workspaceId");
    assert!(error.message.contains("another bound project"));
    assert!(!projects.0.join("second/result.txt").exists());
    let (kernel, request, _) = kernel_with_request(
        projects.clone(),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test", "command":"printf unauthorized > result.txt",
            "requestFileAccess":{"write":[projects.0.join("first")]}}),
    );
    // External file grants are the wrong route regardless of project write policy.
    for mode in ["plan", "allow"] {
        kernel.journal.append(&json!({"type":"session.permissions.updated", "sessionId":request.session_id,
            "payload":{"commandId":format!("policy:{mode}"), "patches":{"agent.permissions.workspaceMutation":mode}}})).unwrap();
        let error = kernel
            .prepare_tool(&request)
            .err()
            .expect("a file grant cannot replace the bound project's write policy");
        assert_scope_issue(&error, "$.requestFileAccess.write");
        assert!(!error.message.contains("Plan"), "{mode}: {error:?}");
    }
    assert!(!projects.0.join("first/result.txt").exists());
    std::fs::create_dir(projects.0.join("first/.git")).unwrap();
    let (kernel, request, _) = kernel_with_request(
        projects.clone(),
        "fs.delete",
        json!({"workspaceId":"workspace:test", "path":projects.0.join("first"), "targetKind":"directoryTree"}),
    );
    let effect = kernel.prepare_tool(&request).unwrap();
    assert!(
        effect.git_write_requested,
        "Deleting the parent tree includes protected metadata"
    );
    assert!(effect.file_authority_required);
    assert_eq!(
        effect.preview("fs.delete")["authorizationScopes"],
        json!([])
    );
}

#[test]
fn shell_uses_existing_workspace_authority_without_asking_for_write_access() {
    struct Workspace(WorkspaceAccess);
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: self.0.clone(),
            })
        }
    }
    for (access, expected_mode) in [
        (WorkspaceAccess::Project, "read"),
        (
            WorkspaceAccess::SessionWorkdir("session:reject".into()),
            "write",
        ),
    ] {
        let (kernel, request, _) = kernel_with_request(
            Arc::new(Workspace(access)),
            SHELL_TOOL,
            json!({"workspaceId":"workspace:test", "command":"pwd"}),
        );
        let effect = kernel.prepare_tool(&request).unwrap();
        assert_eq!(effect.process_execution_scope.as_deref(), Some("workspace"));
        assert_eq!(
            effect.process_workspace_mode.as_deref(),
            Some(expected_mode)
        );
        assert!(matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::Allowed(_)
        ));
    }
}

#[test]
fn uncovered_project_effects_require_plan_scope_even_with_a_call_approval() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let (kernel, mut request, _) = kernel_with_request(
        Arc::new(Workspace),
        "fs.write",
        json!({"workspaceId":"workspace:test", "path":"outside-plan.txt", "content":"new content"}),
    );
    enable_manual_plan(&kernel, &request);
    let mut effect = kernel.prepare_tool(&request).unwrap();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Denied { error, .. } if error["code"] == "plan_scope_required"
            && error.as_object().unwrap().len() == 2
    ));
    effect.generation = Arc::new(KernelGeneration {
        catalog: effect.generation.catalog.clone(),
        executor_config: effect.generation.executor_config.clone(),
        permissions: LocalAgentPermissionPolicy::from_settings(&json!({
            "agent.permissions.workspaceMutation":"allow", "agent.permissions.external":"allow",
        }))
        .unwrap(),
    });
    effect.permissions = effect.generation.permissions.clone();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Allowed(_)
    ));
    // A project Plan keeps its boundary even when request authorities are omitted.
    let authority = json!({"authorityId":"authority:plan", "planId":"plan:files", "revision":1,
        "decisionId":"decision:plan", "sessionId":request.session_id, "runId":request.run_id,
        "workspaceId":"workspace:test", "coveredOperations":[{"workspaceId":"workspace:test", "operation":"fs.write", "target":"planned.txt"}]});
    kernel.journal.append(&json!({"type":"plan.published", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:plan",
        "payload":{"providerCallId":"provider:plan", "planId":"plan:files", "revision":1, "title":"Write planned file", "summary":"Only planned.txt", "steps":[{"stepId":"step:check", "title":"Write", "details":"Write the file", "verification":["Read actual content"]}], "mutationManifest":authority["coveredOperations"]}})).unwrap();
    kernel.journal.append(&json!({"type":"plan.confirmed", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:plan",
        "payload":{"planId":"plan:files", "revision":1, "commandId":"command:plan", "decisionId":"decision:plan", "authorities":[authority]}})).unwrap();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Denied { error, .. } if error["code"] == "plan_scope_required"
    ));
    assert!(kernel.records.read(&request.call_id).unwrap().is_none());
    for decision in ["deny", "allow"] {
        request.call_id = format!("call:{decision}");
        kernel.journal.append(&json!({"type":"tool.requested", "sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"providerCallId":format!("provider:{decision}"), "attemptId":format!("attempt:{decision}"), "toolName":"fs.write", "input":request.input}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.requested", "sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":format!("approval:{decision}"), "preview":effect.preview("fs.write")}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.resolved", "sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":format!("approval:{decision}"), "commandId":format!("command:{decision}"), "authorityId":format!("authority:{decision}"), "decision":decision}})).unwrap();
        request.non_workspace_authority = Some(
            serde_json::from_value(json!({
                "authorityId":format!("authority:{decision}"), "decision":decision,
            }))
            .unwrap(),
        );
        assert!(matches!(kernel.admit(&request, &effect).unwrap(),
            Admission::Denied { error, .. } if error["code"] == "plan_scope_required"));
    }
    request.call_id = "call:next-write".into();
    request.non_workspace_authority = None;
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Denied { error, .. } if error["code"] == "plan_scope_required"
    ));
    assert_eq!(
        kernel
            .journal
            .active_plan_authorities(&request.session_id)
            .unwrap(),
        Some(vec![authority.clone()])
    );
    request.input["path"] = json!("planned.txt");
    request.plan_authorities = vec![authority];
    let covered = kernel.prepare_tool(&request).unwrap();
    assert!(matches!(
        kernel.admit(&request, &covered).unwrap(),
        Admission::Allowed(_)
    ));
    // This resolver maps both selectors to the same real project.
    request
        .workspace_bindings
        .push("workspace:other-project".into());
    request.input = json!({"workspaceId":"workspace:other-project", "path":"unplanned.txt", "content":"outside the Plan"});
    let aliased = kernel.prepare_tool(&request).unwrap();
    assert!(matches!(
        kernel.admit(&request, &aliased).unwrap(),
        Admission::Denied { error, .. } if error["code"] == "plan_scope_required"
    ));
}

#[test]
fn added_directory_is_a_plan_target_without_implicitly_granting_write_authority() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let (kernel, request, _) = kernel_with_request(
        Arc::new(Workspace),
        "fs.write",
        json!({"workspaceId":"workspace:test","path":"result.txt","content":"result"}),
    );
    enable_manual_plan(&kernel, &request);
    let manifest =
        json!([{"workspaceId":"workspace:added","operation":"fs.write","target":"result.txt"}]);
    let admission = || {
        kernel.plan_admission(PlanAdmissionRequest {
            session_id: request.session_id.clone(),
            run_id: request.run_id.clone(),
            mutation_manifest: manifest.clone(),
        })
    };
    assert_eq!(
        admission().unwrap_err().code,
        "plan_workspace_binding_invalid"
    );
    kernel.journal.append(&json!({"type":"session.directory-index.attached", "sessionId":request.session_id,
        "payload":{"commandId":"command:add", "workspaceBinding":{"workspaceId":"workspace:added","displayName":"Added"}}})).unwrap();
    assert_eq!(
        admission().unwrap(),
        json!({"source":"user","authorities":[]})
    );
    kernel
        .journal
        .append(
            &json!({"type":"session.directory-index.detached", "sessionId":request.session_id,
        "payload":{"commandId":"command:detach", "workspaceId":"workspace:added"}}),
        )
        .unwrap();
    assert_eq!(
        admission().unwrap_err().code,
        "plan_workspace_binding_invalid"
    );
}

#[test]
fn plan_admission_uses_current_task_and_original_confirmation() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let (kernel, request, _) = kernel_with_request(
        Arc::new(Workspace),
        "fs.write",
        json!({"workspaceId":"workspace:test","path":"src/result.txt","content":"result"}),
    );
    let journal = &kernel.journal;
    let runtime = journal
        .read_events(&request.session_id, 0)
        .unwrap()
        .into_iter()
        .find(|event| event["type"] == "run.started")
        .unwrap()["payload"]["runtimeSnapshot"]
        .clone();
    let start = |session: &str, run: &str| {
        journal.append(&json!({"type":"run.started","sessionId":session,"runId":run,
            "payload":{"inputMessageId":format!("input:{run}"),"workspaceBindings":[{"workspaceId":"workspace:test","displayName":"Project"}],
                "runtimeSnapshot":runtime}})).unwrap();
    };
    let plan = |session: &str, run: &str, target: &str| {
        let authority = json!({"authorityId":format!("authority:{run}"),"planId":format!("plan:{run}"),"revision":1,
            "decisionId":format!("decision:{run}"),"sessionId":session,"runId":run,"workspaceId":"workspace:test",
            "coveredOperations":[{"workspaceId":"workspace:test","operation":"fs.write","target":target,"targetKind":"directoryTree"}]});
        journal.append(&json!({"type":"plan.published","sessionId":session,"runId":run,"callId":format!("call:{run}"),
            "payload":{"providerCallId":format!("provider:{run}"),"planId":authority["planId"],"revision":1,"title":"Write results","summary":"Approved directory",
                "steps":[{"stepId":"write","title":"Write","details":"Write results"}],"mutationManifest":authority["coveredOperations"]}})).unwrap();
        journal.append(&json!({"type":"plan.confirmed","sessionId":session,"runId":run,"callId":format!("call:{run}"),
            "payload":{"planId":authority["planId"],"revision":1,"commandId":format!("confirm:{run}"),"decisionId":authority["decisionId"],"source":"user","authorities":[authority]}})).unwrap();
        authority
    };
    let delegate = |parent: &str, parent_run: &str, child: &str, child_run: &str, task: &str| {
        journal.append(&json!({"type":"agent.task.created","sessionId":parent,"runId":parent_run,"callId":format!("delegate:{task}"),
            "payload":{"taskId":task,"agentSessionId":child,"capabilities":{"messaging":true,"continuation":true,"delegation":true},
                "createsAgent":false,"displayName":"Worker","text":"Work within the approved scope","delivery":"async"}})).unwrap();
        journal
            .append(
                &json!({"type":"agent.task.started","sessionId":parent,"runId":parent_run,
            "payload":{"taskId":task,"childRunId":child_run}}),
            )
            .unwrap();
    };
    let scope = |session: &str, run: &str, manifest: Value| {
        kernel
            .plan_admission(PlanAdmissionRequest {
                session_id: session.into(),
                run_id: run.into(),
                mutation_manifest: manifest,
            })
            .unwrap()["authorities"]
            .clone()
    };
    journal
        .create_session("session:parent", "Parent", &json!([]), None, None)
        .unwrap();
    start("session:parent", "run:first");
    let first = plan("session:parent", "run:first", "src");
    let manifest =
        json!([{"workspaceId":"workspace:test","operation":"fs.edit","target":"src/result.txt"}]);
    assert_eq!(
        scope(&request.session_id, &request.run_id, manifest.clone()),
        json!([])
    );
    delegate(
        "session:parent",
        "run:first",
        &request.session_id,
        &request.run_id,
        "task:first",
    );
    assert_eq!(
        scope(&request.session_id, &request.run_id, manifest.clone()),
        json!([first])
    );
    journal.append(&json!({"type":"session.permissions.updated","sessionId":request.session_id,
        "payload":{"commandId":"permissions:auto", "patches":{"agent.permissions.workspaceMutation":"allow"}}})).unwrap();
    let admission = |manifest| {
        kernel
            .plan_admission(PlanAdmissionRequest {
                session_id: request.session_id.clone(),
                run_id: request.run_id.clone(),
                mutation_manifest: manifest,
            })
            .unwrap()
    };
    assert_eq!(admission(manifest.clone())["source"], "parent");
    let invented = json!({"type":"plan.confirmed", "sessionId":request.session_id, "runId":request.run_id,
        "callId":"call:invented", "payload":{"planId":"plan:invented", "revision":1,
            "commandId":"command:invented", "decisionId":"decision:invented", "source":"agent", "authorities":[{
                "authorityId":"authority:invented", "planId":"plan:invented", "revision":1,
                "decisionId":"decision:invented", "sessionId":request.session_id, "runId":request.run_id,
                "workspaceId":"workspace:test", "coveredOperations":manifest}]}});
    let published = json!({"type":"plan.published", "sessionId":request.session_id, "runId":request.run_id,
        "callId":"call:invented", "payload":{"planId":"plan:invented", "revision":1,
            "providerCallId":"provider:invented", "title":"Independent authority", "summary":"Must keep parent identity",
            "steps":[{"stepId":"write", "title":"Write", "details":"Write results"}], "mutationManifest":manifest}});
    assert_eq!(
        journal
            .append_batch(&[published, invented])
            .unwrap_err()
            .code,
        "plan_delegation_missing"
    );
    assert_eq!(
        admission(
            json!([{"workspaceId":"workspace:test","operation":"fs.write","target":"outside/result.txt"}])
        )["source"],
        "user"
    );
    journal.append(&json!({"type":"session.permissions.updated","sessionId":request.session_id,
        "payload":{"commandId":"permissions:plan", "patches":{"agent.permissions.workspaceMutation":"plan"}}})).unwrap();
    let effect = kernel.prepare_tool(&request).unwrap();
    assert!(
        matches!(kernel.admit(&request,&effect).unwrap(),Admission::Allowed(authority)
        if authority["authorityId"] == first["authorityId"])
    );
    let mut outside_request = request.clone();
    outside_request.input["path"] = json!("outside/result.txt");
    let outside = kernel.prepare_tool(&outside_request).unwrap();
    assert!(
        matches!(kernel.admit(&request,&outside).unwrap(),Admission::Denied {error,..}
        if error["code"] == "plan_scope_required")
    );
    assert_eq!(
        scope(
            &request.session_id,
            &request.run_id,
            json!([
        {"workspaceId":"workspace:test","operation":"fs.edit","target":"src/result.txt"},
        {"workspaceId":"workspace:test","operation":"fs.write","target":"outside/result.txt"}])
        ),
        json!([])
    );

    // Child acceptance preserves the original parent identity, not a second grant.
    let child_plan = plan(&request.session_id, &request.run_id, "src");
    journal.append(&json!({"type":"plan.confirmed","sessionId":request.session_id,"runId":request.run_id,"callId":format!("call:{}",request.run_id),
        "payload":{"planId":child_plan["planId"],"revision":1,"commandId":"accept:parent","decisionId":"decision:child-reference",
            "source":"parent","authorities":[first]}})).unwrap();
    journal.append(&json!({"type":"plan.revision.requested","sessionId":"session:parent","runId":"run:first","callId":"call:run:first",
        "payload":{"planId":first["planId"],"revision":1,"commandId":"revise:first","text":"Change the scope"}})).unwrap();
    let mut reference = request.clone();
    reference.plan_authorities = vec![first.clone()];
    assert!(
        matches!(kernel.admit(&reference,&effect).unwrap(),Admission::Denied {error,..}
        if error["code"] == "plan_scope_required")
    );

    // Continuing the same child resolves the new delegating run, never its creation run.
    journal
        .append(
            &json!({"type":"agent.task.completed","sessionId":"session:parent","runId":"run:first",
        "payload":{"taskId":"task:first","result":{"outcome":"completed"}}}),
        )
        .unwrap();
    journal.append(&json!({"type":"run.finishing","sessionId":"session:parent","runId":"run:first","payload":{"outcome":"completed","finalMessageId":"message:first"}})).unwrap();
    journal.append(&json!({"type":"run.finishing","sessionId":request.session_id,"runId":request.run_id,"payload":{"outcome":"completed","finalMessageId":"message:child"}})).unwrap();
    start("session:parent", "run:second");
    start(&request.session_id, "run:continued");
    let second = plan("session:parent", "run:second", "next");
    let next_manifest =
        json!([{"workspaceId":"workspace:test","operation":"fs.write","target":"next/result.txt"}]);
    assert_eq!(
        scope(&request.session_id, "run:continued", next_manifest.clone()),
        json!([])
    );
    delegate(
        "session:parent",
        "run:second",
        &request.session_id,
        "run:continued",
        "task:second",
    );
    assert_eq!(
        scope(&request.session_id, "run:continued", next_manifest.clone()),
        json!([second])
    );
    reference.run_id = "run:continued".into();
    assert!(
        matches!(kernel.admit(&reference,&effect).unwrap(),Admission::Denied {error,..}
        if error["code"] == "plan_scope_required")
    );
    outside_request.input["path"] = json!("next/result.txt");
    let outside = kernel.prepare_tool(&outside_request).unwrap();
    assert!(matches!(
        kernel.admit(&reference, &outside).unwrap(),
        Admission::Allowed(_)
    ));

    journal
        .create_session("session:nested", "Nested", &json!([]), None, None)
        .unwrap();
    start("session:nested", "run:nested");
    delegate(
        &request.session_id,
        "run:continued",
        "session:nested",
        "run:nested",
        "task:nested",
    );
    assert_eq!(
        scope("session:nested", "run:nested", next_manifest.clone()),
        json!([second])
    );
    journal
        .append(
            &json!({"type":"agent.task.completed","sessionId":"session:parent","runId":"run:second",
        "payload":{"taskId":"task:second","result":{"outcome":"completed"}}}),
        )
        .unwrap();
    assert_eq!(
        scope("session:nested", "run:nested", next_manifest),
        json!([])
    );
    kernel.shutdown_plugins().unwrap();
}

#[test]
fn delegated_plan_manifest_can_narrow_but_not_extend_confirmed_paths() {
    let files = json!({"workspaceId":"workspace:test","operation":"fs.edit","target":"src","targetKind":"directoryTree"});
    assert!(plan_operation_covers(&files, &files));
    assert!(plan_operation_covers(
        &files,
        &json!({"workspaceId":"workspace:test","operation":"fs.write","target":"src/components","targetKind":"directoryTree"})
    ));
    assert!(!plan_operation_covers(
        &files,
        &json!({"workspaceId":"workspace:test","operation":"fs.write","target":"src-other","targetKind":"directoryTree"})
    ));
    let shell = json!({"workspaceId":"workspace:test","operation":SHELL_TOOL,"writablePaths":[{"path":"build","kind":"directory"}]});
    assert!(plan_operation_covers(
        &shell,
        &json!({"workspaceId":"workspace:test","operation":SHELL_TOOL,"writablePaths":[{"path":"build/report.txt","kind":"file"}]})
    ));
    assert!(!plan_operation_covers(
        &shell,
        &json!({"workspaceId":"workspace:test","operation":SHELL_TOOL,"writablePaths":[{"path":"src/main.rs","kind":"file"}]})
    ));
    assert!(!plan_operation_covers(&files, &shell));
}

#[test]
fn file_edit_permission_does_not_grant_shell_project_writes() {
    struct Project;
    impl WorkspaceResolverPort for Project {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let (kernel, request, _) = kernel_with_request(
        Arc::new(Project),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test","command":"printf x > source.cpp"}),
    );
    kernel.journal.append(&json!({"type":"session.permissions.updated","sessionId":request.session_id,
        "payload":{"commandId":"command:files-allowed","patches":{"agent.permissions.workspaceMutation":"allow"}}})).unwrap();
    let effect = kernel.prepare_tool(&request).unwrap();
    assert_eq!(effect.process_workspace_mode.as_deref(), Some("read"));
    assert_eq!(effect.process_execution_scope.as_deref(), Some("workspace"));
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Allowed(_)
    ));
    let mut metadata_request = request.clone();
    metadata_request.input["requestFileAccess"] = json!({"write":[std::env::current_dir().unwrap().join("source.cpp")],"reason":"edit source"});
    assert!(
        kernel.prepare_tool(&metadata_request).is_err(),
        "Shell cannot turn file-resource approval into a project edit grant"
    );
}

#[test]
fn confirmed_shell_plan_bounds_workspace_execution_without_host_approval() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let (kernel, mut request, _) = kernel_with_request(
        Arc::new(Workspace),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test", "command":"printf result > build/result.txt"}),
    );
    let authority = json!({"authorityId":"authority:plan", "planId":"plan:shell", "revision":1,
        "decisionId":"decision:plan", "sessionId":request.session_id, "runId":request.run_id,
        "workspaceId":"workspace:test", "coveredOperations":[{"workspaceId":"workspace:test", "operation":SHELL_TOOL, "writablePaths":[{"path":"build", "kind":"directory"}]}]});
    kernel.journal.append(&json!({"type":"plan.published", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:plan",
        "payload":{"providerCallId":"provider:plan", "planId":"plan:shell", "revision":1, "title":"Build", "summary":"Write build output", "steps":[{"stepId":"step:build", "title":"Build", "details":"Generate output", "verification":["Read the result"]}], "mutationManifest":authority["coveredOperations"]}})).unwrap();
    kernel.journal.append(&json!({"type":"plan.confirmed", "sessionId":request.session_id, "runId":request.run_id,"callId":"call:plan",
        "payload":{"planId":"plan:shell", "revision":1, "commandId":"command:plan", "decisionId":"decision:plan", "authorities":[authority]}})).unwrap();
    request.plan_authorities = vec![authority];
    let mut effect = kernel.prepare_tool(&request).unwrap();
    effect.generation = Arc::new(KernelGeneration {
        catalog: effect.generation.catalog.clone(),
        executor_config: effect.generation.executor_config.clone(),
        permissions: LocalAgentPermissionPolicy::from_settings(&json!({
            "agent.permissions.workspaceMutation":"allow", "agent.permissions.external":"allow",
        }))
        .unwrap(),
    });
    effect.permissions = effect.generation.permissions.clone();
    kernel
        .prepare_process_permissions(&request, &mut effect)
        .unwrap();
    assert_eq!(effect.process_execution_scope.as_deref(), Some("workspace"));
    assert!(
        matches!(kernel.admit(&request, &effect).unwrap(), Admission::Allowed(value)
        if value["source"] == "plan")
    );
    effect.generation = Arc::new(KernelGeneration {
        catalog: effect.generation.catalog.clone(),
        executor_config: effect.generation.executor_config.clone(),
        permissions: LocalAgentPermissionPolicy::from_settings(&json!({
            "agent.permissions.workspaceMutation":"allow", "agent.permissions.external":"deny",
        }))
        .unwrap(),
    });
    effect.permissions = effect.generation.permissions.clone();
    kernel
        .prepare_process_permissions(&request, &mut effect)
        .unwrap();
    assert_eq!(effect.process_execution_scope.as_deref(), Some("workspace"));
    assert_eq!(effect.process_workspace_mode.as_deref(), Some("write"));
    assert!(
        matches!(kernel.admit(&request, &effect).unwrap(), Admission::Allowed(value)
        if value["source"] == "plan" && value["writablePaths"] == json!([{"path":"build", "kind":"directory"}]))
    );
    request.plan_authorities.clear();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Denied { error, .. } if error["code"] == "plan_scope_required"
    ));
    request.plan_authorities = kernel
        .journal
        .active_plan_authorities(&request.session_id)
        .unwrap()
        .unwrap();
    request.input["requestHostPermission"] = json!("Access a resource outside the Plan sandbox");
    let reply = kernel.execute(request.clone()).unwrap();
    assert_eq!(reply["status"], "approvalRequired");
    assert!(reply["preview"]["summary"]
        .as_str()
        .unwrap()
        .contains("outside the Plan sandbox"));
    assert_eq!(
        reply["preview"]["authorizationScopes"],
        json!([
            "runCommand",
            "sessionCommand",
            "runHostShell",
            "sessionHostShell"
        ])
    );
    let mut host_effect = kernel.prepare_tool(&request).unwrap();
    host_effect.generation = Arc::new(KernelGeneration {
        catalog: host_effect.generation.catalog.clone(),
        executor_config: host_effect.generation.executor_config.clone(),
        permissions: LocalAgentPermissionPolicy::from_settings(
            &json!({"agent.permissions.external":"deny"}),
        )
        .unwrap(),
    });
    host_effect.permissions = host_effect.generation.permissions.clone();
    assert!(
        matches!(
            kernel.admit(&request, &host_effect).unwrap(),
            Admission::ApprovalRequired
        ),
        "Shell has its own policy, independent of other external tools"
    );
}

#[test]
fn host_shell_grant_is_explicit_and_bound_to_run_workspace_and_environment() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let (kernel, mut request, _) = kernel_with_request(
        Arc::new(Workspace),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test","command":"pwd", "requestHostPermission":"Read an explicitly requested Host resource"}),
    );
    let mut effect = kernel.prepare_tool(&request).unwrap();
    effect.generation = Arc::new(KernelGeneration {
        catalog: effect.generation.catalog.clone(),
        executor_config: effect.generation.executor_config.clone(),
        permissions: LocalAgentPermissionPolicy::from_settings(&json!({
            "agent.permissions.workspaceMutation":"allow",
        }))
        .unwrap(),
    });
    effect.permissions = effect.generation.permissions.clone();
    let preview = effect.preview(SHELL_TOOL);
    assert_eq!(preview["authorizationScope"], "runHostShell");
    let commit = |call: &str, scope: bool| {
        kernel.journal.append(&json!({"type":"tool.requested","sessionId":"session:reject","runId":"run:reject","callId":call,
            "payload":{"providerCallId":format!("provider:{call}"),"attemptId":format!("attempt:{call}"),"toolName":SHELL_TOOL,"input":request.input}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.requested","sessionId":"session:reject","runId":"run:reject","callId":call,
            "payload":{"approvalId":call,"preview":preview}})).unwrap();
        let mut payload =
            json!({"approvalId":call,"commandId":call,"authorityId":call,"decision":"allow"});
        if scope {
            payload["authorizationScope"] = json!("runHostShell");
        }
        kernel.journal.append(&json!({"type":"approval.resolved","sessionId":"session:reject","runId":"run:reject","callId":call,"payload":payload})).unwrap();
    };
    commit("call:once", false);
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::ApprovalRequired
    ));
    commit("call:run-grant", true);
    request.call_id = "call:later".into();
    assert!(
        matches!(kernel.admit(&request, &effect).unwrap(), Admission::Allowed(ref value)
        if value["externalAuthority"]["authorityId"] == "call:run-grant" && value["externalAuthority"]["authorizationScope"] == "runHostShell")
    );
    request.run_id = "run:other".into();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::ApprovalRequired
    ));
    request.run_id = "run:reject".into();
    let mut other = effect.clone();
    other.workspace_id = Some("workspace:other".into());
    assert!(matches!(
        kernel.admit(&request, &other).unwrap(),
        Admission::ApprovalRequired
    ));
    other = effect.clone();
    let mut config = other.generation.executor_config.clone();
    let mut shell = fixture_shell();
    shell.executable = std::env::temp_dir()
        .join("different")
        .join(shell.executable);
    config.shell_program = Some(shell);
    other.generation = Arc::new(KernelGeneration {
        catalog: effect.generation.catalog.clone(),
        executor_config: config,
        permissions: effect.generation.permissions.clone(),
    });
    other.permissions = other.generation.permissions.clone();
    assert!(matches!(
        kernel.admit(&request, &other).unwrap(),
        Admission::ApprovalRequired
    ));
    other = effect.clone();
    let plan = json!({"authorityId":"authority:files-only", "planId":"plan:files-only", "revision":1,
        "decisionId":"decision:files-only", "sessionId":request.session_id, "runId":request.run_id,
        "workspaceId":"workspace:test", "coveredOperations":[{"workspaceId":"workspace:test", "operation":"fs.write", "target":"planned.txt"}]});
    kernel.journal.append(&json!({"type":"plan.published", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:files-plan",
        "payload":{"providerCallId":"provider:files-plan", "planId":"plan:files-only", "revision":1, "title":"Write a file", "summary":"No Shell effects", "steps":[{"stepId":"write", "title":"Write", "details":"Write planned.txt", "verification":["Read it"]}], "mutationManifest":plan["coveredOperations"]}})).unwrap();
    kernel.journal.append(&json!({"type":"plan.confirmed", "sessionId":request.session_id,"runId":request.run_id,"callId":"call:files-plan",
        "payload":{"planId":"plan:files-only", "revision":1, "commandId":"command:files-plan", "decisionId":"decision:files-only", "authorities":[plan]}})).unwrap();
    other.generation = Arc::new(KernelGeneration {
        catalog: effect.generation.catalog.clone(),
        executor_config: effect.generation.executor_config.clone(),
        permissions: LocalAgentPermissionPolicy::from_settings(&json!({})).unwrap(),
    });
    other.permissions = other.generation.permissions.clone();
    assert!(
        matches!(
            kernel.admit(&request, &other).unwrap(),
            Admission::Denied { error, .. } if error["code"] == "plan_scope_required"
        ),
        "run Host grant never extends an existing Plan to an unapproved Shell operation"
    );
    other.process_workspace_mode = Some("write".into());
    other.process_execution_scope = Some("workspace".into());
    assert!(
        matches!(
            kernel.admit(&request, &other).unwrap(),
            Admission::Denied { error, .. } if error["code"] == "plan_scope_required"
        ),
        "Host grant does not authorize workspace sandbox write targets"
    );
    other = effect.clone();
    other.operation = "browser.service".into();
    other.scope = PreparedEffectScope::External;
    assert!(
        matches!(
            kernel.admit(&request, &other).unwrap(),
            Admission::ApprovalRequired
        ),
        "other tools cannot use the Shell grant"
    );
    kernel.journal.append(&json!({"type":"run.finishing","sessionId":"session:reject","runId":"run:reject","payload":{"outcome":"cancelled"}})).unwrap();
    kernel.journal.append(&json!({"type":"run.runtime.released","sessionId":"session:reject","runId":"run:reject",
        "payload":{"runRuntimeSnapshotRef":"runtime:test","extensionGenerationRef":"extension:test","kernelCatalogSnapshotRef":request.kernel_catalog_snapshot_ref,
            "providerRuntimeRef":"provider:test","pluginInstanceRefs":[],"alreadyReleased":false}})).unwrap();
    kernel.journal.append(&json!({"type":"run.settled","sessionId":"session:reject","runId":"run:reject","payload":{"outcome":"cancelled"}})).unwrap();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Denied { .. }
    ));
}

#[test]
fn plan_scope_allows_execution_details_but_preserves_targets_and_boundaries() {
    let generation = LocalAgentKernel::prepare_generation(
        "extension:scope",
        KernelExecutorConfig::default(),
        Arc::new(achbit_kernel_runtime::executors::EmptySecretProvider),
        McpRuntime::default(),
        LocalAgentPermissionPolicy::from_settings(&json!({})).unwrap(),
        &Default::default(),
        false,
        crate::local_agent_product_tools::test_product_tools(),
    )
    .unwrap()
    .generation;
    let view = generation.catalog.provider_view();
    let tool = view
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == SHELL_TOOL)
        .unwrap();
    let binding = generation
        .catalog
        .binding(tool["toolBindingRef"].as_str().unwrap(), SHELL_TOOL)
        .unwrap();
    let input = binding
        .canonicalize(json!({"command":"make shell", "terminal":{"stdin":"./build.sh\nexit\n"}}))
        .unwrap();
    let mut effect = PreparedEffect {
        permissions: LocalAgentPermissionPolicy::from_settings(&json!({})).unwrap(),
        generation: Arc::clone(&generation),
        binding,
        source_binding: None,
        scope: PreparedEffectScope::Process,
        input,
        workspace_id: Some("workspace:scope".into()),
        operation: SHELL_TOOL.into(),
        logical_targets: vec![".".into()],
        private_resolved_targets: vec![],
        canonical_invocation: json!({"toolId":SHELL_TOOL, "arguments":{"command":"make shell", "executionScope":"host", "workspaceMode":"write", "terminal":{"stdin":"./build.sh\nexit\n"}}}),
        workspace_root: None,
        workspace_access: Some(WorkspaceAccess::Project),
        workspace_policy: None,
        delete_target_kind: None,
        process_workspace_mode: Some("write".into()),
        process_execution_scope: Some("host".into()),
        file_requests: RequestedFiles::default(),
        file_access: FileAccessScope::default(),
        file_authority_required: false,
        git_write_requested: false,
        network_request: None,
        network_authority: None,
    };
    let authority = json!({"coveredOperations":[{"workspaceId":"workspace:scope", "operation":SHELL_TOOL, "command":"make build", "writablePaths":[{"path":"build", "kind":"directory"}]}]});
    assert!(authority_covers(&authority, &effect));
    let empty_paths = json!({"coveredOperations":[{"workspaceId":"workspace:scope", "operation":SHELL_TOOL, "writablePaths":[]}]});
    assert!(authority_covers(&empty_paths, &effect));
    let read_only = &empty_paths["coveredOperations"][0];
    let write_output = &authority["coveredOperations"][0];
    assert!(plan_operation_covers(write_output, read_only));
    assert!(!plan_operation_covers(read_only, write_output));
    effect.workspace_id = Some("workspace:other".into());
    assert!(!authority_covers(&authority, &effect));
    effect.workspace_id = Some("workspace:scope".into());
    effect.operation = "fs.write".into();
    effect.logical_targets = vec!["src/pool.hpp".into()];
    let file = json!({"coveredOperations":[{"workspaceId":"workspace:scope", "operation":"fs.edit", "target":"src/pool.hpp"}]});
    assert!(authority_covers(&file, &effect));
    effect.operation = "document.render".into();
    assert!(authority_covers(&file, &effect));
    effect.logical_targets = vec!["reports/output.pdf".into()];
    assert!(!authority_covers(&file, &effect));
    effect.operation = "fs.write".into();
    effect.logical_targets = vec!["src/other.hpp".into()];
    assert!(!authority_covers(&file, &effect));
    let directory = json!({"coveredOperations":[{"workspaceId":"workspace:scope", "operation":"fs.edit", "target":"src", "targetKind":"directoryTree"}]});
    assert!(authority_covers(&directory, &effect));
    effect.logical_targets = vec!["src/nested/new.hpp".into()];
    assert!(authority_covers(&directory, &effect));
    effect.operation = "fs.edit".into();
    assert!(authority_covers(&directory, &effect));
    effect.logical_targets = vec!["src-other/new.hpp".into()];
    assert!(!authority_covers(&directory, &effect));
    effect.logical_targets = vec!["src".into()];
    assert!(!authority_covers(&directory, &effect));
    effect.logical_targets = vec!["src/pool.hpp".into()];
    effect.operation = "fs.delete".into();
    effect.delete_target_kind = Some("file".into());
    assert!(!authority_covers(&file, &effect));
    assert!(!authority_covers(&directory, &effect));
    let deletion = json!({"coveredOperations":[{"workspaceId":"workspace:scope", "operation":"fs.delete", "target":"src/pool.hpp", "targetKind":"file"}]});
    assert!(authority_covers(&deletion, &effect));
    effect.delete_target_kind = Some("directoryTree".into());
    assert!(!authority_covers(&deletion, &effect));
    generation.catalog.dispose().unwrap();
}

#[test]
fn workspace_shell_cancel_receipt_preserves_output_and_cleanup_failures() {
    use achbit_kernel_runtime::workspace_sandbox::{
        native_backend_id, SandboxBackend, SandboxBackendRegistry, SandboxProcessRequest,
        SandboxStatus,
    };
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    // Exercise the real Kernel execution/record/cancel path at the trusted
    // backend boundary; physical process reaping has executor and GUI tests.
    struct CancelBackend(bool);
    impl SandboxBackend for CancelBackend {
        fn id(&self) -> &str {
            native_backend_id()
        }
        fn probe(&self) -> SandboxStatus {
            SandboxStatus {
                backend: self.id().into(),
                available: true,
                reason: None,
            }
        }
        fn execute(
            &self,
            request: SandboxProcessRequest<'_>,
        ) -> achbit_kernel_abi::KernelResult<KernelToolExecutionResult> {
            let directory = request.context.output_directory.as_ref().unwrap();
            std::fs::create_dir_all(directory).unwrap();
            let archive = directory.join("stdout.txt");
            std::fs::write(&archive, "started").unwrap();
            request.context.progress.started();
            assert!(request.context.cancellation.is_cancelled());
            if self.0 {
                return Err(achbit_kernel_abi::KernelError::Structured {
                    code: "shell_cleanup_failed",
                    stage: "execution",
                    message: "original cleanup failure".into(),
                    details: json!({}),
                });
            }
            Ok(KernelToolExecutionResult {
                invocation_id: request.invocation.id,
                outcome: KernelToolExecutionOutcome::Failed,
                output: json!({"stdout":"started", "success":false, "exitCode":null,
                    "fullOutput":{"stdout":{"path":archive}}}),
                error: Some(
                    achbit_kernel_runtime::executors::KernelToolExecutionFailure {
                        code: "tool_execution_cancelled".into(),
                        message: "Shell stopped".into(),
                    },
                ),
            })
        }
    }
    for cleanup_failed in [false, true] {
        let config = KernelExecutorConfig {
            sandbox_backends: Arc::new(
                SandboxBackendRegistry::new(vec![Box::new(CancelBackend(cleanup_failed))]).unwrap(),
            ),
            ..Default::default()
        };
        let (kernel, request, _) = kernel_with_executor(
            Arc::new(Workspace),
            SHELL_TOOL,
            json!({"workspaceId":"workspace:test", "command":"printf started; sleep 30"}),
            crate::local_agent_product_tools::test_product_tools(),
            config,
        );
        let kernel = Arc::new(kernel);
        let cancelling_kernel = Arc::clone(&kernel);
        let call_id = request.call_id.clone();
        let progress = achbit_kernel_runtime::executors::KernelProgressSink::new(move |_| {
            cancelling_kernel.lock_active().unwrap()[&call_id]
                .control
                .request_cancel();
        });
        let reply = kernel
            .execute_with_progress(request.clone(), progress)
            .unwrap();
        let expected = if cfg!(target_os = "linux") && !cleanup_failed {
            "cancelled"
        } else {
            "indeterminate"
        };
        assert_eq!(reply["status"], expected, "{reply}");
        let record = &reply["record"];
        assert_eq!(record["outcome"], expected);
        if cleanup_failed {
            assert!(record["error"]["message"]
                .as_str()
                .unwrap()
                .contains("shell_cleanup_failed: original cleanup failure"));
        } else {
            assert_eq!(record["output"]["stdout"], "started");
            assert_eq!(
                std::fs::read_to_string(
                    record["output"]["fullOutput"]["stdout"]["path"]
                        .as_str()
                        .unwrap()
                )
                .unwrap(),
                "started"
            );
            if expected == "cancelled" {
                assert!(record.get("error").is_none());
            }
        }
        assert_eq!(
            kernel.records.read(&request.call_id).unwrap().as_ref(),
            Some(record)
        );
        for _ in 0..2 {
            let cancelled = kernel
                .cancel(&request.call_id, &request.attempt_id)
                .unwrap();
            assert_eq!(cancelled["status"], expected);
            assert_eq!(&cancelled["record"], record);
        }
        std::fs::remove_dir_all(&kernel.output_root).unwrap();
    }
}

#[test]
fn confirmed_cancellation_is_limited_to_foreground_workspace_shells() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let (kernel, request, _) = kernel_with_request(
        Arc::new(Workspace),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test", "command":"pwd"}),
    );
    let mut prepared = kernel.prepare_tool(&request).unwrap();
    let mut result = KernelToolExecutionResult {
        invocation_id: "invocation:cancel".into(),
        outcome: KernelToolExecutionOutcome::Failed,
        output: json!({}),
        error: Some(
            achbit_kernel_runtime::executors::KernelToolExecutionFailure {
                code: "tool_execution_cancelled".into(),
                message: "Shell stopped".into(),
            },
        ),
    };
    assert_eq!(
        is_confirmed_workspace_shell_cancellation(&prepared, &result),
        cfg!(target_os = "linux")
    );
    result.error.as_mut().unwrap().code = format!("{SHELL_TOOL}_timed_out");
    assert!(!is_confirmed_workspace_shell_cancellation(
        &prepared, &result
    ));
    result.error.as_mut().unwrap().code = "tool_execution_cancelled".into();
    result.outcome = KernelToolExecutionOutcome::Completed;
    assert!(!is_confirmed_workspace_shell_cancellation(
        &prepared, &result
    ));
    result.outcome = KernelToolExecutionOutcome::Failed;
    prepared.source_binding = Some(prepared.binding.clone());
    assert!(!is_confirmed_workspace_shell_cancellation(
        &prepared, &result
    ));
    prepared.source_binding = None;
    let scope = match &mut prepared.input {
        #[cfg(windows)]
        PreparedToolInput::Builtin(KernelCanonicalInvocation::ProcessPowerShell {
            execution_scope,
            ..
        }) => execution_scope,
        #[cfg(not(windows))]
        PreparedToolInput::Builtin(KernelCanonicalInvocation::ProcessShell {
            execution_scope,
            ..
        }) => execution_scope,
        _ => panic!("expected builtin {SHELL_TOOL}"),
    };
    *scope = KernelExecutionScope::Host;
    assert!(!is_confirmed_workspace_shell_cancellation(
        &prepared, &result
    ));
    prepared.input = PreparedToolInput::Dynamic {
        arguments: json!({}),
        targets: vec![],
    };
    assert!(!is_confirmed_workspace_shell_cancellation(
        &prepared, &result
    ));
}
