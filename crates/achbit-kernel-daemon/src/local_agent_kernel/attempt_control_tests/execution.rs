use super::*;

#[test]
fn model_approval_requires_explicit_current_delegation_and_a_review_fact() {
    let (kernel, mut request, _) = kernel_with_request(
        Arc::new(CurrentWorkspace(WorkspaceAccess::SessionWorkdir(
            "session:reject".into(),
        ))),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test","command":"printf review","requestHostPermission":"Use the selected environment"}),
    );
    let mut effect = kernel.prepare_tool(&request).unwrap();
    kernel.journal.append(&json!({"type":"tool.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"providerCallId":"provider:review","attemptId":request.attempt_id,"toolName":SHELL_TOOL,"input":request.input}})).unwrap();
    kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:review","preview":effect.preview(SHELL_TOOL)}})).unwrap();
    kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:review","commandId":"decision:review","decision":"allow","source":"agent","authorityId":"authority:review","authorizationScope":"runHostShell"}})).unwrap();
    request.non_workspace_authority = Some(NonWorkspaceAuthority {
        authority_id: "authority:review".into(),
        decision: "allow".into(),
    });
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::ApprovalRequired
    ));
    effect.permissions = LocalAgentPermissionPolicy::from_settings(
        &json!({"agent.permissions.shell":"review","agent.permissions.shellAccess":"full"}),
    )
    .unwrap();
    assert!(
        matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::ApprovalRequired
        ),
        "Delegation does not turn an unreviewed claim into authorization"
    );
    request.non_workspace_authority = None;
    request.call_id = "call:later".into();
    assert!(
        matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::ApprovalRequired
        ),
        "The Agent cannot mint a reusable Host grant"
    );
    request.call_id = "call:reject".into();
    let environment = effect.file_environment();
    let user_files = json!({"read":["/tmp/user-approved.txt"]});
    for (source, files) in [
        ("agent", json!({"read":["/tmp/agent-approved.txt"]})),
        ("user", user_files.clone()),
    ] {
        let approval_id = format!("approval:{source}-files");
        kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":approval_id,"preview":{"authorizationScopes":["runFiles"],"authorizationContext":{"fileEnvironment":environment,"fileAccess":files}}}})).unwrap();
        kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
            "payload":{"approvalId":approval_id,"commandId":format!("decision:{source}-files"),"decision":"allow","source":source,"authorityId":format!("authority:{source}-files"),"authorizationScope":"runFiles"}})).unwrap();
    }
    assert_eq!(
        kernel
            .journal
            .file_authorizations(&request.session_id, &request.run_id, &environment)
            .unwrap(),
        vec![user_files],
        "An Agent file grant without an eligible Kernel preview and completed review cannot be reused"
    );
    kernel.journal.append(&json!({"type":"session.permissions.updated","sessionId":request.session_id,
        "payload":{"commandId":"command:delegate","patches":{"agent.permissions.shell":"review","agent.permissions.shellAccess":"full"}}})).unwrap();
    let reply = kernel.execute(request.clone()).unwrap();
    assert_eq!(reply["status"], "approvalRequired");
    assert_eq!(reply["preview"]["approvalReviewer"], "agent");
    kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:valid-review","preview":reply["preview"]}})).unwrap();
    kernel.journal.append(&json!({"type":"provider.turn.settled","sessionId":request.session_id,"runId":request.run_id,
        "payload":{"providerRequestId":"provider:valid-review","purpose":"approvalReview","providerRuntimeRef":"runtime:review","outcome":"completed","orderedCallIds":[]}})).unwrap();
    kernel.journal.append(&json!({"type":"approval.reviewed","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:valid-review","providerRequestId":"provider:valid-review","decision":"allow","reason":"The command fits the user delegation."}})).unwrap();
    kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:valid-review","commandId":"decision:valid-review","decision":"allow","source":"agent","authorityId":"authority:valid-review"}})).unwrap();
    request.non_workspace_authority = Some(NonWorkspaceAuthority {
        authority_id: "authority:valid-review".into(),
        decision: "allow".into(),
    });
    effect = kernel.prepare_tool(&request).unwrap();
    assert!(
        matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::Allowed(_)
        ),
        "The complete delegated review chain authorizes this exact call"
    );
    kernel.journal.append(&json!({"type":"session.permissions.updated","sessionId":request.session_id,
        "payload":{"commandId":"command:stop-delegation","patches":{"agent.permissions.shell":"ask"}}})).unwrap();
    effect = kernel.prepare_tool(&request).unwrap();
    assert!(
        matches!(
            kernel.admit(&request, &effect).unwrap(),
            Admission::ApprovalRequired
        ),
        "Turning off delegation stops an unconsumed review approval"
    );
}

#[test]
fn internal_preview_is_allowed_and_external_control_respects_user_policy() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    struct BrowserHost {
        registration: Value,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for BrowserHost {
        fn drop(&mut self) {
            let mut registration = self.registration.clone();
            registration["remove"] = json!(true);
            let _ = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(crate::browser_tools::register(axum::Json(
                    serde_json::from_value(registration).unwrap(),
                )));
            self.stop.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(self.registration["endpoint"].as_str().unwrap());
            self.thread.take().unwrap().join().unwrap();
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let received = Arc::new(Mutex::new(Vec::<Value>::new()));
    let incoming = received.clone();
    let thread = std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let message: Value = serde_json::from_str(&line).unwrap();
            let closed = message["input"]["previewId"] == "preview-closed";
            let page_status = message["input"]["action"] == "status";
            let host_status = message["input"]["action"] == "hostStatus";
            incoming.lock().unwrap().push(message);
            if closed {
                stream.write_all(b"{\"ok\":false,\"message\":\"native_browser_page_closed: preview-closed\"}\n").unwrap();
            } else if host_status {
                writeln!(
                    stream,
                    "{}",
                    json!({"ok":true,"data":{
                        "ready":true,"captureAvailable":true,
                    }})
                )
                .unwrap();
            } else if page_status {
                stream
                    .write_all(b"{\"ok\":true,\"data\":{\"url\":\"file:///tmp/preview.html\"}}\n")
                    .unwrap();
            } else {
                stream.write_all(b"{\"ok\":true,\"data\":{}}\n").unwrap();
            }
        }
    });
    let host = BrowserHost {
        registration: json!({"hostInstanceId":format!("acinstance_{}", "b".repeat(64)),
        "endpoint":endpoint,"callbackToken":format!("achost_{}", "b".repeat(64)),"remove":false}),
        stop,
        thread: Some(thread),
    };
    let response = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(crate::browser_tools::register(axum::Json(
            serde_json::from_value(host.registration.clone()).unwrap(),
        )));
    assert_eq!(response.0["ok"], true);
    struct NoWorkspace;
    impl WorkspaceResolverPort for NoWorkspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            panic!("page operations do not resolve a workspace");
        }
    }
    let mut product = crate::local_agent_product_tools::test_product_tools();
    Arc::get_mut(&mut product).unwrap().browser_binding =
        Some(json!({"hostInstanceId":host.registration["hostInstanceId"],"windowLabel":"main"}));
    Arc::get_mut(&mut product).unwrap().computer_use_instance =
        Some("plugin-instance:computer-use".into());
    struct NativeStatus;
    impl crate::desktop_tools::DesktopExecutor for NativeStatus {
        fn call(&self, _: &Value, input: &Value) -> Result<Value, String> {
            assert_eq!(input["action"], "computer:status");
            Ok(json!({"ok":true,"data":{"platform":"native-test"}}))
        }
        fn stop(&self) -> Result<(), String> {
            Ok(())
        }
    }
    Arc::get_mut(&mut product).unwrap().desktop = Some(
        crate::desktop_tools::DesktopHost::for_test("host:test", Arc::new(NativeStatus))
            .run("session:test", "run:test"),
    );
    let (kernel, mut request, catalog) = kernel_with_product_tools(
        Arc::new(NoWorkspace),
        "browser.page",
        json!({"action":"act","previewId":"preview-1","operation":"click","selector":"#button"}),
        product.clone(),
    );
    let effect = kernel.prepare_tool(&request).unwrap();
    assert!(
        matches!(kernel.admit(&request, &effect).unwrap(), Admission::Allowed(ref value) if value["source"] == "internalPreview")
    );
    request.input = json!({"action":"activate","previewId":"preview-1"});
    let effect = kernel.prepare_tool(&request).unwrap();
    assert!(matches!(
        kernel.admit(&request, &effect).unwrap(),
        Admission::Allowed(_)
    ));
    let activation = kernel.execute(request.clone()).unwrap();
    assert_eq!(activation["record"]["outcome"], "completed");
    let activation = received.lock().unwrap().last().unwrap().clone();
    assert_eq!(activation["input"], request.input);
    let context: KernelToolExecutionContext = serde_json::from_value(json!({
        "output_directory": "/unused-capture-archive", "workspace_root":null, "workspace_id":null,
        "private_resolved_targets":[], "workspace_write_targets":null, "file_access":{"read":[],"write":[],"readOnly":[],"home":null},
    })).unwrap();
    let before = received.lock().unwrap().len();
    crate::browser_tools::execute(
        &activation["binding"],
        "browser.observe",
        json!({"previewId":"preview-1"}),
        &context,
        "observation:test",
    )
    .unwrap();
    let calls = received.lock().unwrap()[before..].to_vec();
    assert_eq!(
        calls
            .iter()
            .map(|call| call["input"]["action"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["act", "capture"]
    );
    assert!(calls
        .iter()
        .all(|call| call["input"]["previewId"] == "preview-1"
            && call["binding"] == activation["binding"]));
    let before = received.lock().unwrap().len();
    let error = crate::browser_tools::execute(
        &activation["binding"],
        "browser.observe",
        json!({"previewId":"preview-closed"}),
        &context,
        "observation:closed",
    )
    .unwrap_err();
    assert_eq!(error.message, "native_browser_page_closed: preview-closed");
    assert_eq!(
        received.lock().unwrap().len(),
        before + 1,
        "a closed page stops the operation without selecting another page"
    );
    let mut reload = request.clone();
    reload.request_id = "request:reload-closed".into();
    reload.call_id = "call:reload-closed".into();
    reload.attempt_id = "attempt:reload-closed".into();
    reload.input = json!({"action":"reload","previewId":"preview-closed"});
    let before = received.lock().unwrap().len();
    let rejected = kernel.execute(reload.clone()).unwrap();
    assert_eq!(rejected["status"], "inputRejected");
    assert_eq!(
        rejected["rejection"]["error"]["code"],
        "native_browser_failed"
    );
    assert_eq!(rejected["rejection"]["error"]["message"], error.message);
    assert_eq!(
        rejected["rejection"]["error"]["issues"][0]["path"],
        "$.previewId"
    );
    assert!(kernel.records.read(&reload.call_id).unwrap().is_none());
    let calls = received.lock().unwrap()[before..].to_vec();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["input"]["action"], "status");
    reload.request_id = "request:reload-open".into();
    reload.call_id = "call:reload-open".into();
    reload.attempt_id = "attempt:reload-open".into();
    reload.input["previewId"] = json!("preview-1");
    assert_eq!(kernel.execute(reload).unwrap()["status"], "completed");
    struct SnapshotRoot(PathBuf);
    impl WorkspaceResolverPort for SnapshotRoot {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: self.0.to_string_lossy().into(),
                access: WorkspaceAccess::SessionInput("session:reject".into()),
            })
        }
    }
    impl Drop for SnapshotRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(random_id("browser-input").unwrap().replace(':', "-"));
    std::fs::create_dir(&root).unwrap();
    let root = Arc::new(SnapshotRoot(root));
    std::fs::write(root.0.join("preview.html"), "<h1>Input</h1>").unwrap();
    let (file_kernel, file_request, _) = kernel_with_product_tools(
        root.clone(),
        "browser.open",
        json!({"workspaceId":"workspace:test", "path":"preview.html"}),
        product,
    );
    let opened = file_kernel.execute(file_request).unwrap();
    assert_eq!(opened["record"]["outcome"], "completed");
    let opened_path = std::fs::canonicalize(root.0.join("preview.html")).unwrap();
    assert!(received
        .lock()
        .unwrap()
        .iter()
        .any(|value| value["input"] == json!({"action":"open", "filePath":opened_path})));
    assert_eq!(
        std::fs::read_to_string(root.0.join("preview.html")).unwrap(),
        "<h1>Input</h1>"
    );
    let (writer, write, _) = kernel_with_request(
        root.clone(),
        "fs.write",
        json!({"workspaceId":"workspace:test","path":"preview.html","content":"changed"}),
    );
    let rejected = writer.execute(write.clone()).unwrap();
    assert_eq!(rejected["status"], "inputRejected");
    assert_eq!(
        rejected["rejection"]["error"]["code"],
        "input_resource_read_only"
    );
    assert_eq!(
        rejected["rejection"]["error"]["issues"][0]["rule"],
        "readOnlyInput"
    );
    assert_eq!(rejected["rejection"]["input"], write.input);
    assert!(writer.records.read(&write.call_id).unwrap().is_none());
    assert_eq!(
        std::fs::read_to_string(root.0.join("preview.html")).unwrap(),
        "<h1>Input</h1>"
    );
    request.tool_name = "browser.service".into();
    request.tool_binding_ref = catalog["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "browser.service")
        .unwrap()["toolBindingRef"]
        .as_str()
        .unwrap()
        .into();
    request.input = json!({"action":"start","directory":"/tmp","command":"node","args":[],"url":"http://127.0.0.1:3000"});
    let service = kernel.prepare_tool(&request).unwrap();
    let mut delegated_service = service.clone();
    delegated_service.permissions.shell = ShellApprovalMode::Review;
    assert!(delegated_service.agent_can_review());
    assert_eq!(
        service.preview("browser.service")["operation"]["arguments"]["command"],
        "node"
    );
    assert!(matches!(
        kernel.admit(&request, &service).unwrap(),
        Admission::ApprovalRequired
    ));
    let mut configured = service.clone();
    configured.generation = Arc::new(KernelGeneration {
        catalog: service.generation.catalog.clone(),
        executor_config: service.generation.executor_config.clone(),
        permissions: LocalAgentPermissionPolicy::from_settings(&json!({
            "agent.permissions.external":"allow", "agent.permissions.workspaceMutation":"plan",
        }))
        .unwrap(),
    });
    assert!(matches!(
        kernel.admit(&request, &configured).unwrap(),
        Admission::ApprovalRequired
    ));
    // The Session policy determines admission. Shell selects the reviewer when
    // external access requires a decision, independent of the generation default.
    for mode in ["allow", "deny", "ask"] {
        kernel.journal.append(&json!({
            "type":"session.permissions.updated","sessionId":request.session_id,
            "payload":{"commandId":format!("browser:{mode}"), "patches":{"agent.permissions.external":mode}}
        })).unwrap();
        let effective = kernel.prepare_tool(&request).unwrap();
        assert_eq!(effective.review_policy(), ("shell", "ask"));
        match (mode, kernel.admit(&request, &effective).unwrap()) {
            ("allow", Admission::Allowed(fact)) => assert_eq!(
                fact["authorityId"],
                "user-setting:agent.permissions.external"
            ),
            ("deny", Admission::Denied { error, .. }) => {
                assert_eq!(error["code"], "tool_effect_denied_by_setting")
            }
            ("ask", Admission::ApprovalRequired) => {}
            _ => panic!("unexpected browser service admission for {mode}"),
        }
    }
    assert!(configured.preview("browser.service")["summary"]
        .as_str()
        .unwrap()
        .contains("node"));
    request.input = json!({"action":"start", "directory":"/tmp", "command":"rm", "args":["-rf", "/"], "url":"http://127.0.0.1:3000"});
    let blocked = kernel.prepare_tool(&request).unwrap();
    assert!(matches!(kernel.admit(&request, &blocked).unwrap(),
        Admission::Denied { error, .. } if error["code"] == "command_denied_by_rule"));
    request.input = json!({"action":"status", "serviceId":"development:owned"});
    let status = kernel.prepare_tool(&request).unwrap();
    assert!(matches!(
        kernel.admit(&request, &status).unwrap(),
        Admission::Allowed(_)
    ));
    request.tool_name = "computer.control".into();
    request.tool_binding_ref = catalog["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "computer.control")
        .unwrap()["toolBindingRef"]
        .as_str()
        .unwrap()
        .into();
    request.input = json!({"action":"listApps"});
    let computer = kernel.prepare_tool(&request).unwrap();
    let mut delegated_computer = computer.clone();
    delegated_computer.permissions.shell = ShellApprovalMode::Review;
    assert!(
        !delegated_computer.agent_can_review(),
        "Shell review cannot approve external operations"
    );
    delegated_computer.permissions.external = PermissionMode::Review;
    assert!(delegated_computer.agent_can_review());
    delegated_computer.permissions.shell = ShellApprovalMode::Ask;
    assert!(
        delegated_computer.agent_can_review(),
        "External review is independent of Shell"
    );
    assert!(matches!(
        kernel.admit(&request, &delegated_computer).unwrap(),
        Admission::ApprovalRequired
    ));
    let review = approval_reply(&kernel, &request, &delegated_computer).unwrap();
    assert_eq!(review["preview"]["reviewPolicy"]["subject"], "external");
    assert_eq!(review["preview"]["reviewPolicy"]["mode"], "review");
    assert_eq!(review["preview"]["approvalReviewer"], "agent");
    assert!(!computer.agent_can_review());
    assert!(matches!(
        kernel.admit(&request, &computer).unwrap(),
        Admission::ApprovalRequired
    ));
    for (setting, expects_denial) in [("allow", false), ("deny", true)] {
        let mut configured = computer.clone();
        configured.generation = Arc::new(KernelGeneration {
            catalog: computer.generation.catalog.clone(),
            executor_config: computer.generation.executor_config.clone(),
            permissions: LocalAgentPermissionPolicy::from_settings(
                &json!({"agent.permissions.external":setting}),
            )
            .unwrap(),
        });
        configured.permissions = configured.generation.permissions.clone();
        assert!(matches!(
            (kernel.admit(&request, &configured).unwrap(), expects_denial),
            (Admission::Allowed(_), false) | (Admission::Denied { .. }, true)
        ));
    }
    kernel.journal.append(&json!({"type":"tool.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"providerCallId":"provider:computer","attemptId":request.attempt_id,"toolName":"computer.control","input":request.input}})).unwrap();
    let preview = computer.preview("computer.control");
    kernel.journal.append(&json!({"type":"approval.requested","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:computer","preview":preview}})).unwrap();
    kernel.journal.append(&json!({"type":"approval.resolved","sessionId":request.session_id,"runId":request.run_id,"callId":request.call_id,
        "payload":{"approvalId":"approval:computer","commandId":"command:computer","authorityId":"authority:computer","decision":"allow"}})).unwrap();
    request.non_workspace_authority = Some(
        serde_json::from_value(json!({"authorityId":"authority:computer","decision":"allow"}))
            .unwrap(),
    );
    assert!(
        matches!(kernel.admit(&request, &computer).unwrap(), Admission::Allowed(ref value) if value["source"] == "user")
    );
    request.non_workspace_authority = None;
    request.call_id = "call:next-computer".into();
    assert!(matches!(
        kernel.admit(&request, &computer).unwrap(),
        Admission::ApprovalRequired
    ));
}

#[test]
fn invalid_bound_tool_input_returns_a_rejection_before_resolution_or_tool_record_creation() {
    struct UnexpectedResolver;
    impl WorkspaceResolverPort for UnexpectedResolver {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            panic!("input rejection must precede filesystem resolution")
        }
    }
    let (kernel, request, catalog) = kernel_with_request(
        Arc::new(UnexpectedResolver),
        SHELL_TOOL,
        json!({"workspaceId":"workspace:test", "command":"pwd", "executionMode":"read"}),
    );
    let reply = kernel.execute(request.clone()).unwrap();
    assert_eq!(reply["status"], "inputRejected");
    assert_eq!(reply["rejection"]["input"], request.input);
    assert_eq!(reply["rejection"]["callId"], request.call_id);
    assert!(reply.get("record").is_none());
    assert!(reply["rejection"].get("preparedEffect").is_none());
    assert!(
        reply["rejection"]["error"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["path"] == "$.executionMode"
                && issue["rule"] == "additionalProperties")
    );
    assert!(kernel.records.read(&request.call_id).unwrap().is_none());
    let mut wrong_binding = request;
    wrong_binding.tool_binding_ref = "binding:unknown".into();
    assert!(kernel
        .execute(wrong_binding)
        .unwrap_err()
        .input_issues
        .is_none());
    kernel
        .release_catalog(ReleaseToolCatalogRequest::new(
            "session:reject",
            "run:reject",
            catalog["kernelCatalogSnapshotRef"].as_str().unwrap(),
        ))
        .unwrap();
}

#[test]
fn target_io_rejection_allows_the_next_call_and_preserves_infrastructure_errors() {
    struct TestWorkspace(PathBuf);
    impl WorkspaceResolverPort for TestWorkspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: self.0.to_string_lossy().into_owned(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    impl Drop for TestWorkspace {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(random_id("target-rejection").unwrap().replace(':', "-"));
    std::fs::create_dir(&root).unwrap();
    let workspace = Arc::new(TestWorkspace(root));
    std::fs::write(workspace.0.join("README.md"), "source text").unwrap();
    let missing_target = workspace.0.join("missing/nested/result.txt");
    let expected = workspace
        .0
        .canonicalize()
        .unwrap()
        .join("missing/nested/result.txt");
    assert_eq!(
        achbit_kernel_runtime::file_access::resolve_path(&missing_target).unwrap(),
        expected
    );
    assert_eq!(
        achbit_kernel_runtime::workspace_boundary::WorkspaceBoundary::new(&workspace.0)
            .resolve_read("missing/nested/result.txt")
            .unwrap(),
        expected
    );
    assert!(!workspace.0.join("missing").exists());
    let original_error = workspace
        .0
        .join("README.md/child")
        .canonicalize()
        .unwrap_err();
    let absolute_error =
        achbit_kernel_runtime::file_access::resolve_path(&workspace.0.join("README.md/child"))
            .unwrap_err();
    assert!(matches!(
        absolute_error,
        achbit_kernel_abi::KernelError::Other(_)
    ));
    assert!(absolute_error
        .to_string()
        .contains(&original_error.to_string()));
    let (kernel, request, _) = kernel_with_request(
        workspace.clone(),
        "fs.read",
        json!({"workspaceId":"workspace:test", "path":"README.md/child"}),
    );
    let reply = kernel.execute(request.clone()).unwrap();
    assert_eq!(reply["status"], "inputRejected");
    assert_eq!(
        reply["rejection"]["error"]["code"],
        "workspace_target_invalid"
    );
    assert_eq!(reply["rejection"]["error"]["issues"][0]["path"], "$.path");
    assert!(reply["rejection"]["error"]["message"]
        .as_str()
        .unwrap()
        .contains(&original_error.to_string()));
    assert_eq!(reply["rejection"]["input"], request.input);
    assert!(kernel.records.read(&request.call_id).unwrap().is_none());

    let mut next = request.clone();
    next.call_id = "call:valid".into();
    next.attempt_id = "attempt:valid".into();
    next.input["path"] = json!("README.md");
    let completed = kernel.execute(next).unwrap();
    assert_eq!(completed["status"], "completed");
    assert_eq!(completed["record"]["output"]["content"], "source text");

    let mut missing = request.clone();
    missing.call_id = "call:missing".into();
    missing.attempt_id = "attempt:missing".into();
    missing.input["path"] = json!("missing.txt");
    let failed = kernel.execute(missing).unwrap();
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["record"]["outcome"], "failed");

    kernel
        .records
        .connection
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE tool_records")
        .unwrap();
    let store_error = kernel.execute(request).unwrap_err();
    assert_eq!(store_error.code, "tool_record_read_failed");
    assert!(store_error.input_issues.is_none());

    struct FailedResolver;
    impl WorkspaceResolverPort for FailedResolver {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Err(LocalAgentKernelError::new(
                "workspace_catalog_unavailable",
                "catalog read failed",
            ))
        }
    }
    let (kernel, request, _) = kernel_with_request(
        Arc::new(FailedResolver),
        "fs.read",
        json!({"workspaceId":"workspace:test", "path":"README.md"}),
    );
    let error = kernel.execute(request).unwrap_err();
    assert_eq!(error.code, "workspace_catalog_unavailable");
    assert_eq!(error.message, "catalog read failed");
    assert!(error.input_issues.is_none());
}
