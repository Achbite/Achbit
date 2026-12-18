use super::*;

#[cfg(unix)]
#[test]
fn managed_shell_reuses_admission_and_can_be_waited_then_cancelled() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::temp_dir().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let product = Arc::try_unwrap(crate::local_agent_product_tools::test_product_tools())
        .ok()
        .unwrap();
    let config = KernelExecutorConfig {
        shell_program: Some(achbit_kernel_runtime::shell_environment::discover("bash").unwrap()),
        execution_path: Some(
            achbit_kernel_runtime::shell_environment::resolved_agent_shell_path()
                .unwrap()
                .into_string()
                .unwrap(),
        ),
        ..Default::default()
    };
    let (mut kernel, request, _) = kernel_with_executor(
        Arc::new(Workspace),
        "process",
        json!({"workspaceId":"workspace:test", "action":"start", "tool":"bash",
            "input":{"command":"printf managed-ready; sleep 30", "requestHostPermission":"Run the test shell"}}),
        Arc::new(product),
        config,
    );
    let root = std::env::temp_dir().join(random_id("managed-test").unwrap());
    kernel.output_root = root.clone();
    assert_eq!(
        kernel.execute(request.clone()).unwrap()["status"],
        "approvalRequired"
    );
    assert!(kernel
        .jobs
        .snapshots(&request.session_id, &request.run_id, &Default::default(), 0)
        .unwrap()
        .is_empty());
    kernel.journal.append(&json!({"type":"session.permissions.updated","sessionId":request.session_id,
        "payload":{"commandId":"command:allow","patches":{"agent.permissions.shell":"allow","agent.permissions.shellAccess":"full"}}})).unwrap();
    let started = kernel.execute(request.clone()).unwrap();
    assert_eq!(started["status"], "completed", "{started}");
    assert_eq!(started["record"]["preparedEffect"]["toolName"], "process");
    assert_eq!(started["record"]["preparedEffect"]["operation"], "bash");
    let job_id = started["record"]["output"]["job"]["jobId"]
        .as_str()
        .unwrap();
    let mut control = request.clone();
    control.call_id = "call:wait".into();
    control.attempt_id = "attempt:wait".into();
    control.input = json!({"action":"wait", "jobId":job_id, "waitSeconds":1});
    let waiting = kernel.execute(control.clone()).unwrap();
    assert_eq!(
        waiting["record"]["output"]["job"]["status"], "active",
        "{waiting}"
    );
    assert_eq!(waiting["record"]["output"]["wait"]["jobId"], job_id);
    let sampled = kernel
        .jobs
        .control(
            &request.session_id,
            &request.run_id,
            job_id,
            "wait",
            Some(1),
            &Default::default(),
        )
        .unwrap();
    assert_eq!(sampled["output"]["stdout"], "managed-ready");
    assert!(kernel
        .jobs
        .control(
            "session:other",
            &request.run_id,
            job_id,
            "cancel",
            None,
            &Default::default()
        )
        .is_err());
    control.call_id = "call:cancel".into();
    control.attempt_id = "attempt:cancel".into();
    control.input = json!({"action":"cancel", "jobId":job_id});
    let stopped = kernel.execute(control).unwrap();
    let job = &stopped["record"]["output"]["job"];
    assert_eq!(job["status"], "cancelled", "{stopped}");
    assert_eq!(job["result"]["success"], false);
    let output = job["result"]["fullOutput"]["stdout"]["path"]
        .as_str()
        .unwrap();
    assert_eq!(std::fs::read_to_string(output).unwrap(), "managed-ready");
    kernel
        .jobs
        .release_run(&request.session_id, &request.run_id)
        .unwrap();
    assert!(kernel
        .jobs
        .snapshots(&request.session_id, &request.run_id, &Default::default(), 0)
        .unwrap()
        .is_empty());
    kernel.shutdown_plugins().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn network_review_uses_its_own_policy_without_executing_the_request() {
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
        "web.fetch",
        json!({"url":"https://example.com/"}),
    );
    let mut effect = kernel.prepare_tool(&request).unwrap();
    for mode in ["ask", "review", "allow", "deny"] {
        effect.permissions = LocalAgentPermissionPolicy::from_settings(&json!({
            "agent.permissions.networkRead":mode,
            "agent.permissions.shell":if mode == "review" { "ask" } else { "review" },
        }))
        .unwrap();
        assert_eq!(effect.agent_can_review(), mode == "review");
        match (mode, kernel.admit(&request, &effect).unwrap()) {
            ("ask" | "review", Admission::ApprovalRequired) => {
                let reply = approval_reply(&kernel, &request, &effect).unwrap();
                assert_eq!(reply["preview"]["reviewPolicy"]["subject"], "network");
                assert_eq!(reply["preview"]["reviewPolicy"]["mode"], mode);
                assert_eq!(
                    reply["preview"]["approvalReviewer"],
                    if mode == "review" { "agent" } else { "user" }
                );
            }
            ("allow", Admission::Allowed(_)) | ("deny", Admission::Denied { .. }) => {}
            _ => panic!("unexpected network admission for {mode}"),
        }
    }
    assert!(kernel.records.read(&request.call_id).unwrap().is_none());
    std::fs::remove_dir_all(&kernel.output_root).ok();
}

#[test]
fn command_rules_precede_shell_permissions_without_spawning() {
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
        json!({"workspaceId":"workspace:test", "command":"rm -rf /"}),
    );
    let mut effect = kernel.prepare_tool(&request).unwrap();
    for policy in ["allow", "ask", "deny"] {
        effect.generation = Arc::new(KernelGeneration {
            catalog: effect.generation.catalog.clone(),
            executor_config: effect.generation.executor_config.clone(),
            permissions: LocalAgentPermissionPolicy::from_settings(&json!({
                "agent.permissions.external": policy,
                "agent.permissions.workspaceMutation":"allow",
            }))
            .unwrap(),
        });
        effect.permissions = effect.generation.permissions.clone();
        assert!(matches!(kernel.admit(&request, &effect).unwrap(),
            Admission::Denied { authority, error }
            if authority["matchedRule"] == "rm -rf /"
                && error["code"] == "command_denied_by_rule"
                && error.as_object().unwrap().len() == 2));
    }
    effect.generation = Arc::new(KernelGeneration {
        catalog: effect.generation.catalog.clone(),
        executor_config: effect.generation.executor_config.clone(),
        permissions: LocalAgentPermissionPolicy::from_settings(&json!({
            "agent.permissions.external":"allow",
            "agent.permissions.workspaceMutation":"allow",
            "agent.permissions.commandDenylist":[],
        }))
        .unwrap(),
    });
    effect.permissions = effect.generation.permissions.clone();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Allowed(_)
    ));
    assert!(kernel.records.read(&request.call_id).unwrap().is_none());
}

#[test]
fn shell_approval_binds_actual_request_and_revocation_precedes_reuse() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::SessionWorkdir("session:reject".into()),
            })
        }
    }
    let (kernel, mut request, _) = kernel_with_request(
        Arc::new(Workspace),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test","command":"printf approved","requestHostPermission":"Use the selected environment"}),
    );
    let effect = kernel.prepare_tool(&request).unwrap();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::ApprovalRequired
    ));
    request.non_workspace_authority = Some(NonWorkspaceAuthority {
        authority_id: "authority:invented".into(),
        decision: "allow".into(),
    });
    assert!(
        matches!(kernel.admit(&request, &effect), Err(error) if error.code == "non_workspace_authority_invalid")
    );
    request.non_workspace_authority = None;
    kernel.journal.append(&json!({"type":"tool.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"providerCallId":"provider:grant","attemptId":request.attempt_id,"toolName":SHELL_TOOL,"input":request.input}})).unwrap();
    kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:grant","preview":effect.preview(SHELL_TOOL)}})).unwrap();
    kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:grant","commandId":"command:grant","decision":"allow","source":"user","authorityId":"authority:grant","authorizationScope":"runCommand"}})).unwrap();
    request.non_workspace_authority = Some(NonWorkspaceAuthority {
        authority_id: "authority:grant".into(),
        decision: "allow".into(),
    });
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Allowed(_)
    ));
    let mut changed = request.clone();
    changed.input["command"] = json!("printf changed");
    let changed_effect = kernel.prepare_tool(&changed).unwrap();
    assert!(
        matches!(
            kernel.admit(&changed, &changed_effect).unwrap(),
            Admission::ApprovalRequired
        ),
        "An approval never follows changed input, even with the same call ID"
    );
    changed = request.clone();
    changed.call_id = "call:repeat".into();
    changed.non_workspace_authority = None;
    assert!(
        matches!(
            kernel.admit(&changed, &effect).unwrap(),
            Admission::Allowed(_)
        ),
        "An explicit command grant can cover a later identical command in this run"
    );
    kernel
        .journal
        .append(
            &json!({"type":"approval.revoked","sessionId":request.session_id,"runId":request.run_id,
        "payload":{"commandId":"command:revoke","authorityId":"authority:grant"}}),
        )
        .unwrap();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::ApprovalRequired
    ));
    assert!(matches!(
        kernel.admit(&changed, &effect).unwrap(),
        Admission::ApprovalRequired
    ));
    kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:renewed","preview":effect.preview(SHELL_TOOL)}})).unwrap();
    kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:renewed","commandId":"command:renewed","decision":"allow","source":"user","authorityId":"authority:renewed","authorizationScope":"runCommand"}})).unwrap();
    request
        .non_workspace_authority
        .as_mut()
        .unwrap()
        .authority_id = "authority:renewed".into();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Allowed(_)
    ));
    kernel
        .journal
        .append(
            &json!({"type":"session.permissions.updated","sessionId":request.session_id,
        "payload":{"commandId":"command:policy","patches":{"agent.permissions.shell":"ask"}}}),
        )
        .unwrap();
    assert!(
        matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::ApprovalRequired
        ),
        "A policy change invalidates an unconsumed call approval"
    );
    assert!(
        matches!(
            kernel.admit(&changed, &effect).unwrap(),
            Admission::ApprovalRequired
        ),
        "The Kernel also stops reusing the grant without depending on a projection"
    );
}

#[test]
fn host_network_approval_uses_one_binding_for_user_model_and_managed_calls() {
    struct Workspace;
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::SessionWorkdir("session:reject".into()),
            })
        }
    }
    for (tool, source) in [
        (SHELL_TOOL, "user"),
        (SHELL_TOOL, "agent"),
        ("process", "agent"),
    ] {
        let args = json!({"command":"printf authorized", "requestHostPermission":"Run the requested check",
            "requestNetworkPermission":"Network is already available to Host"});
        let mut input = if tool == "process" {
            json!({"action":"start","tool":SHELL_TOOL,"input":args})
        } else {
            args
        };
        input["workspaceId"] = json!("workspace:test");
        let product = Arc::try_unwrap(crate::local_agent_product_tools::test_product_tools())
            .ok()
            .unwrap();
        let (kernel, mut request, _) =
            kernel_with_product_tools(Arc::new(Workspace), tool, input, Arc::new(product));
        kernel
            .journal
            .append(
                &json!({"type":"session.permissions.updated","sessionId":request.session_id,
            "payload":{"commandId":"delegate","patches":{"agent.permissions.shell":"review"}}}),
            )
            .unwrap();
        let effect = kernel.prepare_tool(&request).unwrap();
        let preview = effect.preview(tool);
        assert_eq!(
            preview["authorizationContext"],
            effect.authorization_context().unwrap()
        );
        assert!(preview["authorizationContext"]
            .get("networkEnvironment")
            .is_none());
        assert_eq!(
            preview["authorizationContext"]["environment"]["networkAccess"],
            true
        );
        let mut without_network = request.clone();
        let args = if tool == "process" {
            &mut without_network.input["input"]
        } else {
            &mut without_network.input
        };
        args.as_object_mut()
            .unwrap()
            .remove("requestNetworkPermission");
        assert_eq!(
            effect.authorization_context(),
            kernel
                .prepare_tool(&without_network)
                .unwrap()
                .authorization_context()
        );
        assert!(matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::ApprovalRequired
        ));
        kernel.journal.append(&json!({"type":"tool.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"providerCallId":"provider:call","attemptId":request.attempt_id,"toolName":tool,"input":request.input}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":"approval:aligned","preview":approval_reply(&kernel, &request, &effect).unwrap()["preview"]}})).unwrap();
        if source == "agent" {
            kernel.journal.append(&json!({"type":"provider.turn.settled","sessionId":request.session_id,"runId":request.run_id,
                "payload":{"providerRequestId":"provider:review","purpose":"approvalReview","providerRuntimeRef":"runtime:review","outcome":"completed","orderedCallIds":[]}})).unwrap();
            kernel.journal.append(&json!({"type":"approval.reviewed","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
                "payload":{"approvalId":"approval:aligned","providerRequestId":"provider:review","decision":"allow","reason":"Within the task."}})).unwrap();
        }
        kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":"approval:aligned","commandId":"decision:aligned","authorityId":"authority:aligned","decision":"allow","source":source}})).unwrap();
        request.non_workspace_authority = Some(NonWorkspaceAuthority {
            authority_id: "authority:aligned".into(),
            decision: "allow".into(),
        });
        assert!(matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::Allowed(_)
        ));
        assert_eq!(
            approval_reply(&kernel, &request, &effect).unwrap_err().code,
            "approval_no_progress"
        );
        kernel.journal.append(&json!({"type":"approval.revoked","sessionId":request.session_id,"runId":request.run_id,
            "payload":{"commandId":"revoke:aligned","authorityId":"authority:aligned"}})).unwrap();
        assert_eq!(
            approval_reply(&kernel, &request, &effect).unwrap()["preview"]["revalidation"]
                ["reason"],
            "revoked"
        );
        // The original metadata is still retained; normalization never edits the request.
        let original_args = if tool == "process" {
            &request.input["input"]
        } else {
            &request.input
        };
        assert!(original_args["requestNetworkPermission"].is_string());
    }
}

#[test]
fn network_grants_reuse_the_environment_and_expire_at_the_requested_boundary() {
    struct Project;
    impl WorkspaceResolverPort for Project {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    for (scope, across_tasks) in [("runNetwork", false), ("sessionNetwork", true)] {
        let (kernel, mut request, _) = kernel_with_request(
            Arc::new(Project),
            SHELL_TOOL,
            json!({"workspaceId":"workspace:test","command":"curl https://example.test","requestNetworkPermission":"Fetch test dependencies"}),
        );
        let effect = kernel.prepare_tool(&request).unwrap();
        assert!(matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::ApprovalRequired
        ));
        assert_eq!(effect.process_workspace_mode.as_deref(), Some("read"));
        let preview = effect.preview(SHELL_TOOL);
        kernel.journal.append(&json!({"type":"tool.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"providerCallId":"provider:network","attemptId":request.attempt_id,"toolName":SHELL_TOOL,"input":request.input}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":"approval:network","preview":preview}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":"approval:network","commandId":"command:network","authorityId":"authority:network","decision":"allow","source":"user","authorizationScope":scope}})).unwrap();
        request.input =
            json!({"workspaceId":"workspace:test","command":"wget https://another.test"});
        request.call_id = "call:second-network".into();
        let second = kernel.prepare_tool(&request).unwrap();
        assert!(second.file_access.network_access);
        assert_eq!(second.process_workspace_mode.as_deref(), Some("read"));
        assert!(matches!(
            kernel.admit(&request, &second).unwrap(),
            Admission::Allowed(_)
        ));
        request.run_id = "run:next".into();
        assert_eq!(
            kernel
                .execution_authority(&request, scope, &second.file_environment())
                .unwrap()
                .is_some(),
            across_tasks
        );
        kernel.journal.append(&json!({"type":"approval.revoked","sessionId":request.session_id,"runId":"run:reject",
            "payload":{"commandId":"command:revoke-network","authorityId":"authority:network"}})).unwrap();
        assert!(kernel
            .execution_authority(&request, scope, &second.file_environment())
            .unwrap()
            .is_none());
    }
}

#[test]
fn input_snapshot_read_shell_is_allowed_and_mutation_is_a_call_rejection() {
    struct Snapshot;
    impl WorkspaceResolverPort for Snapshot {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: std::env::current_dir().unwrap().to_string_lossy().into(),
                access: WorkspaceAccess::SessionInput("session:reject".into()),
            })
        }
    }
    let (kernel, mut request, _) = kernel_with_request(
        Arc::new(Snapshot),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test", "command":"pwd; ls -l Cargo.toml"}),
    );
    let effect = kernel.prepare_tool(&request).unwrap();
    assert_eq!(effect.process_workspace_mode.as_deref(), Some("read"));
    assert_eq!(effect.process_execution_scope.as_deref(), Some("workspace"));
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Allowed(_)
    ));
    for (mode, scope) in [("write", "workspace"), ("read", "host")] {
        request.input = json!({"workspaceId":"workspace:test", "command":"pwd", "workspaceMode":mode, "executionScope":scope});
        let reply = kernel.execute(request.clone()).unwrap();
        assert_eq!(reply["status"], "inputRejected");
        assert_eq!(reply["rejection"]["error"]["code"], "tool_input_invalid");
        assert_eq!(reply["rejection"]["input"], request.input);
        assert!(kernel.records.read(&request.call_id).unwrap().is_none());
    }
}

#[test]
fn restart_does_not_substitute_process_exit_for_missing_cleanup_evidence() {
    struct UnexpectedResolver;
    impl WorkspaceResolverPort for UnexpectedResolver {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            panic!("unexpected tool execution")
        }
    }
    for active_process in [false, true] {
        let resolver: Arc<dyn WorkspaceResolverPort> = Arc::new(UnexpectedResolver);
        let (kernel, request, catalog) = kernel_with_request(
            resolver.clone(),
            "fs.read",
            json!({"workspaceId":"workspace:test","path":"fixture.txt"}),
        );
        let journal = kernel.journal.clone();
        journal.append(&json!({"type":"tool.requested", "sessionId":"session:reject", "runId":"run:reject", "callId":request.call_id,
            "payload":{"providerCallId":"provider:unfinished", "attemptId":request.attempt_id, "toolName":"fs.read", "input":request.input}})).unwrap();
        let mut fact = if active_process {
            json!({"type":"process.updated", "payload":{"job":{
            "jobId":"job:unfinished", "sessionId":"session:reject", "runId":"run:reject", "callId":request.call_id,
            "revision":1, "status":"active"}}})
        } else {
            json!({"type":"tool.started", "payload":{"attemptId":request.attempt_id, "startedAt":"1"}})
        };
        fact["sessionId"] = json!("session:reject");
        fact["runId"] = json!("run:reject");
        fact["callId"] = json!(request.call_id);
        journal.append(&fact).unwrap();
        journal.append(&json!({"type":"run.finishing","sessionId":"session:reject","runId":"run:reject","payload":{"outcome":"cancelled"}})).unwrap();
        kernel.shutdown_plugins().unwrap();
        drop(kernel);
        let restored = LocalAgentKernel::open(Path::new(":memory:"), journal, resolver).unwrap();
        let error = restored
            .release_catalog(ReleaseToolCatalogRequest::new(
                "session:reject",
                "run:reject",
                catalog["kernelCatalogSnapshotRef"].as_str().unwrap(),
            ))
            .unwrap_err();
        assert_eq!(error.code, "run_runtime_cleanup_unconfirmed");
        assert!(restored
            .lock_generations()
            .unwrap()
            .released_run_bindings
            .is_empty());
    }
}

#[test]
fn restart_checks_the_prepared_container_effect_for_direct_and_managed_calls() {
    struct Workspace(PathBuf);
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: self.0.to_string_lossy().into_owned(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    // Preparation only: register the real container binding without executing Docker.
    let root = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) {
        "docker.exe"
    } else {
        "docker"
    };
    std::fs::write(root.path().join(name), b"").unwrap();
    let resolver: Arc<dyn WorkspaceResolverPort> = Arc::new(Workspace(root.path().to_owned()));
    for (tool, archived_action, managed, denied, may_finish) in [
        ("container", Some("create"), false, true, true),
        ("process", Some("create"), false, true, true),
        ("container", Some("exec"), false, false, true),
        ("process", Some("exec"), true, false, true),
        ("container", Some("create"), false, false, false),
        ("container", Some("create"), true, false, false),
        ("process", Some("create"), true, false, false),
        ("process", None, true, false, false),
    ] {
        let action = archived_action.unwrap_or("exec");
        let mut product = crate::local_agent_product_tools::test_product_tools();
        let config = Arc::get_mut(&mut product).unwrap();
        config.container_instance = Some("plugin-instance:recovery".into());
        config.container_runtime = Some(Arc::new(
            crate::container_tools::Containers::new(root.path().to_str().unwrap()).unwrap(),
        ));
        let args = if action == "create" {
            json!({"action":"create","image":"fixture"})
        } else {
            json!({"action":"exec","container":"existing","command":"pwd"})
        };
        let mut input = if tool == "process" {
            json!({"action":"start","tool":"container","input":args})
        } else {
            args
        };
        input["workspaceId"] = json!("workspace:test");
        let (mut kernel, request, catalog) =
            kernel_with_product_tools(resolver.clone(), tool, input, product);
        let archive = tempfile::tempdir().unwrap();
        let path = archive.path().join("records.sqlite");
        kernel.records = LocalToolRecordStore::open(&path).unwrap();
        let effect = kernel.prepare_tool_target(&request).unwrap();
        let journal = kernel.journal.clone();
        journal.append(&json!({"type":"tool.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"providerCallId":"provider:archive","attemptId":request.attempt_id,"toolName":tool,"input":request.input}})).unwrap();
        let result = if action == "create" {
            json!({"containerId":"created"})
        } else {
            json!({"stdout":"/work"})
        };
        let output = if denied {
            None
        } else {
            journal.append(&json!({"type":"tool.started","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
                "payload":{"attemptId":request.attempt_id,"startedAt":"1"}})).unwrap();
            if managed {
                let mut job = json!({"jobId":"job:container","sessionId":request.session_id,"runId":request.run_id,
                    "callId":request.call_id,"attemptId":request.attempt_id,"toolName":"container","status":"active","revision":1});
                let start = json!({"job":job});
                for status in ["active", "completed"] {
                    if status == "completed" {
                        job["revision"] = json!(2);
                        job["status"] = json!(status);
                        job["result"] = result.clone();
                    }
                    journal.append(&json!({"type":"process.updated","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
                        "payload":{"job":job}})).unwrap();
                }
                Some(start)
            } else {
                Some(result)
            }
        };
        let outcome = if denied { "denied" } else { "completed" };
        let mut record = tool_record(
            &request,
            &effect,
            json!({"decision":if denied {"deny"} else {"allow"}}),
            "1",
            "2",
            outcome,
            output,
            denied.then(|| json!({"code":"fixture_denied","message":"Not executed"})),
        )
        .unwrap();
        if archived_action.is_none() {
            // The original input says exec, but it is not proof of the prepared action.
            record["preparedEffect"]["canonicalInvocation"]["arguments"]["request"]
                .as_object_mut()
                .unwrap()
                .remove("action");
        }
        kernel.records.insert(&record).unwrap();
        journal.append(&json!({"type":"run.finishing","sessionId":request.session_id,"runId":request.run_id,"payload":{"outcome":"cancelled"}})).unwrap();
        drop(effect);
        drop(kernel);
        let restored = LocalAgentKernel::open(&path, journal, resolver.clone()).unwrap();
        let release = restored.release_catalog(ReleaseToolCatalogRequest::new(
            &request.session_id,
            &request.run_id,
            catalog["kernelCatalogSnapshotRef"].as_str().unwrap(),
        ));
        let case = format!("{tool}/{archived_action:?}, managed={managed}, denied={denied}");
        if may_finish {
            assert_eq!(release.unwrap()["recoveredAfterRestart"], true, "{case}");
        } else {
            assert_eq!(
                release.expect_err(&case).code,
                "run_runtime_cleanup_unconfirmed",
                "{case}"
            );
        }
    }
}

#[test]
fn bash_effect_summary_preserves_the_complete_canonical_command() {
    let command = "docker image inspect cpp-dev:latest >/dev/null 2>&1 && {\n  docker build -t cpp-dev:latest .\n}";
    assert_eq!(
        effect_summary("bash", &[".".to_string()], &json!({ "command": command })),
        format!("Run bash: {command}"),
    );
}
