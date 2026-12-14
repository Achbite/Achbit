use super::*;
struct NoSessionWorkspace;
impl WorkspaceResolverPort for NoSessionWorkspace {
    fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
        panic!("Direct operation must not resolve a fabricated Session workspace")
    }
}
struct Fixture {
    root: PathBuf,
    kernel: LocalAgentKernel,
    permission_settings: Arc<Mutex<Value>>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_config(KernelExecutorConfig::default())
    }
    fn with_config(config: KernelExecutorConfig) -> Self {
        let root =
            std::env::temp_dir().join(random_id("debug-kernel-test").unwrap().replace(':', "-"));
        std::fs::create_dir_all(root.join("workspace")).unwrap();
        let journal = LocalAgentJournal::open(&root.join("session.db")).unwrap();
        let kernel = LocalAgentKernel::open(
            &root.join("tools.db"),
            journal,
            Arc::new(NoSessionWorkspace),
        )
        .unwrap();
        let generation = LocalAgentKernel::prepare_generation(
            "generation:direct-test",
            config,
            Arc::new(achbit_kernel_runtime::executors::EmptySecretProvider),
            McpRuntime::default(),
            LocalAgentPermissionPolicy::from_settings(&json!({})).unwrap(),
            &Default::default(),
            false,
            crate::local_agent_product_tools::test_product_tools(),
        )
        .unwrap();
        let permission_settings = Arc::new(Mutex::new(json!({})));
        kernel
            .debug_bind_control(
                "control:test",
                &root.join("workspace"),
                generation,
                Arc::new({
                    let settings = permission_settings.clone();
                    move || {
                        LocalAgentPermissionPolicy::from_settings(
                            &*settings.lock().map_err(|_| lock_error())?,
                        )
                    }
                }),
            )
            .unwrap();
        Self {
            root,
            kernel,
            permission_settings,
        }
    }
    fn require_write_approval(&self) {
        self.permission_settings.lock().unwrap()["agent.permissions.workspaceMutation"] =
            json!("plan");
    }
    async fn call(&self, tool: &str, input: Value) -> Value {
        let accepted = self.kernel.debug_call("control:test", tool, input).unwrap();
        self.kernel
            .debug_inspect(
                &self.root.join("workspace"),
                accepted["operationId"].as_str().unwrap(),
                30000,
            )
            .await
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.kernel.debug_release_control("control:test").unwrap();
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn reopening_settles_unowned_debug_operations_once_without_asserting_release() {
    let db = Connection::open_in_memory().unwrap();
    initialize_store(&db).unwrap();
    for status in [
        "accepted",
        "preparing",
        "approvalRequired",
        "executing",
        "completed",
    ] {
        let record = json!({"operationId":status,"attemptId":status,"status":status,"version":3,
            "resourcesReleased":status=="completed","evidence":"existing output"});
        db.execute(
            "INSERT INTO debug_operations VALUES (?1,'control',?1,?1,'bash',?1,'1',?2)",
            params![status, record.to_string()],
        )
        .unwrap();
    }
    initialize_store(&db).unwrap();
    initialize_store(&db).unwrap();
    let mut rows = db
        .prepare("SELECT operation_id,status,record_json FROM debug_operations")
        .unwrap();
    for (id, status, raw) in rows
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
    {
        let record: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(record["attemptId"], id);
        assert_eq!(record["evidence"], "existing output");
        assert_eq!(record["status"], status);
        if id == "completed" {
            assert_eq!(status, "completed");
            assert_eq!(record["resourcesReleased"], true);
            assert_eq!(record["version"], 3);
        } else {
            assert_eq!(status, "indeterminate");
            assert_eq!(record["previousStatus"], id);
            assert_eq!(record["resourcesReleased"], false);
            assert_eq!(record["error"]["code"], "debug_operation_owner_lost");
            assert_eq!(record["version"], 4);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_read_uses_real_executor_and_persists_after_release() {
    let f = Fixture::new();
    std::fs::write(f.root.join("workspace/read.txt"), "first\nsecond\n").unwrap();
    let result = f.call("fs.read", json!({"path":"read.txt"})).await;
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["output"]["content"], "first\nsecond\n");
    assert!(result.get("sessionId").is_none());
    assert!(result.get("runId").is_none());
    assert_eq!(result["modelUsage"]["mainProviderRequests"], 0);
    assert_eq!(result["timing"]["executor"]["coverage"], "measured");
    assert!(result["timing"]["executor"]["durationUs"].as_u64().unwrap() > 0);
    assert_eq!(result["resourcesReleased"], true);
    let id = result["operationId"].as_str().unwrap();
    f.kernel.debug_release("control:test", id).unwrap();
    let metrics = f
        .kernel
        .debug_metrics("control:test", &json!({"operationId":id}))
        .unwrap();
    assert_eq!(metrics["logicalCallCount"], 1);
    assert_eq!(metrics["executedAttemptCount"], 1);
    assert_eq!(metrics["records"][0]["output"], result["output"]);
    let session = Connection::open(f.root.join("session.db")).unwrap();
    let count: i64 = session
        .query_row("SELECT count(*) FROM sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    f.kernel.debug_release_control("control:test").unwrap();
    let workspace = f.root.join("workspace");
    assert_eq!(
        f.kernel.debug_inspect(&workspace, id, 0).await.unwrap(),
        result
    );
    assert_eq!(
        f.kernel
            .debug_result(
                "control:reattached",
                &json!({"workspace":workspace,"operationId":id})
            )
            .unwrap(),
        result
    );
    assert_eq!(
        f.kernel
            .debug_metrics(
                "control:reattached",
                &json!({"workspace":workspace,"callId":result["callId"]})
            )
            .unwrap()["logicalCallCount"],
        1
    );
    assert_eq!(
        f.kernel
            .debug_inspect(&f.root, id, 0)
            .await
            .unwrap_err()
            .code,
        "debug_operation_workspace_mismatch"
    );
    assert_eq!(
        f.kernel
            .debug_cancel("control:reattached", id)
            .unwrap_err()
            .code,
        "debug_operation_owner_mismatch"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approved_debug_shell_owns_a_fresh_archive_and_preserves_stdout() {
    let f = Fixture::with_config(KernelExecutorConfig {
        shell_program: Some(achbit_kernel_runtime::shell_environment::discover("bash").unwrap()),
        execution_path: Some(
            achbit_kernel_runtime::shell_environment::resolved_agent_shell_path()
                .unwrap()
                .into_string()
                .unwrap(),
        ),
        ..Default::default()
    });
    let pending = f
        .call(
            "bash",
            json!({"command":"printf debug-archive","requestHostPermission":"Exercise the shared output archive in the test container"}),
        )
        .await;
    assert_eq!(pending["status"], "approvalRequired", "{pending}");
    let id = pending["operationId"].as_str().unwrap();
    let archive = f.kernel.debug_output_directory(id);
    let root_exists = f.kernel.debug_operation_directory(id).is_dir();
    let archive_existed_before_execution = archive.exists();
    f.kernel
        .debug_respond(
            "control:test",
            id,
            pending["decision"]["decisionId"].as_str().unwrap(),
            "allow",
        )
        .unwrap();
    let result = f
        .kernel
        .debug_inspect(&f.root.join("workspace"), id, 30000)
        .await
        .unwrap();
    assert!(root_exists);
    assert!(!archive_existed_before_execution);
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["output"]["stdout"], "debug-archive");
    assert_eq!(result["output"]["exitCode"], 0);
    assert_eq!(result["resourcesReleased"], true);
    assert_eq!(
        std::fs::read_to_string(archive.join("stdout.log")).unwrap(),
        "debug-archive"
    );
    assert_eq!(result["timing"]["executor"]["coverage"], "measured");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metrics_filter_actual_identity_time_and_separate_active_elapsed() {
    let f = Fixture::new();
    std::fs::write(f.root.join("workspace/metric.txt"), "measured read").unwrap();
    let result = f.call("fs.read", json!({"path":"metric.txt"})).await;
    let at = result["acceptedAt"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let query = json!({"operationId":result["operationId"],"fromMs":at,"toMs":at+1,
        "contributionRef":result["preparedEffect"]["contributionRef"],
        "toolBindingRef":result["preparedEffect"]["toolBindingRef"],"groupBy":["tool","status"]});
    let metrics = f.kernel.debug_metrics("control:test", &query).unwrap();
    assert_eq!(metrics["range"]["matchedCount"], 1);
    assert_eq!(metrics["groupBy"], json!(["tool", "status"]));
    assert_eq!(
        metrics["readConcurrency"][0]["threadTimeUs"],
        result["timing"]["executor"]["durationUs"]
    );
    assert_eq!(
        metrics["readConcurrency"][0]["wallSpanUs"],
        result["timing"]["executor"]["durationUs"]
    );
    for (field, value) in [
        ("fromMs", json!(at + 1)),
        ("toMs", json!(at)),
        ("contributionRef", json!("contribution:other")),
        ("pluginInstanceRef", json!("plugin-instance:other")),
        ("toolBindingRef", json!("tool-binding:other")),
    ] {
        let mut unmatched = query.clone();
        unmatched
            .as_object_mut()
            .unwrap()
            .remove(if field == "fromMs" { "toMs" } else { "fromMs" });
        unmatched[field] = value;
        assert_eq!(
            f.kernel.debug_metrics("control:test", &unmatched).unwrap()["range"]["matchedCount"],
            0,
            "{field}"
        );
    }
    assert_eq!(
        f.kernel
            .debug_metrics("control:test", &json!({"groupBy":"plugin"}))
            .unwrap_err()
            .code,
        "tool_metrics_grouping_unsupported"
    );
    f.require_write_approval();
    let pending = f
        .call(
            "fs.write",
            json!({"path":"pending.txt","content":"unapproved"}),
        )
        .await;
    let metrics = f
        .kernel
        .debug_metrics(
            "control:test",
            &json!({"operationId":pending["operationId"]}),
        )
        .unwrap();
    // Release test resources before assertions, including when an assertion fails.
    f.kernel
        .debug_cancel("control:test", pending["operationId"].as_str().unwrap())
        .unwrap();
    assert_eq!(metrics["running"][0]["coverage"], "measuredActiveOperation");
    assert!(metrics["running"][0]["elapsedUs"].as_u64().unwrap() > 0);
    assert_eq!(
        metrics["aggregates"][0]["acceptToResult"]["validDurationCount"],
        0
    );
    assert_eq!(
        metrics["aggregates"][0]["acceptToResult"]["runningCount"],
        1
    );
    assert_eq!(
        metrics["aggregates"][0]["acceptToResult"]["missingOrNotApplicableCount"],
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_requires_exact_operation_decision_and_does_not_create_plan() {
    let f = Fixture::new();
    f.require_write_approval();
    let pending = f
        .call(
            "fs.write",
            json!({"path":"approved.txt","content":"actual write"}),
        )
        .await;
    assert_eq!(pending["status"], "approvalRequired", "{pending}");
    assert!(!f.root.join("workspace/approved.txt").exists());
    let id = pending["operationId"].as_str().unwrap();
    let decision = pending["decision"]["decisionId"].as_str().unwrap();
    assert_eq!(
        f.kernel
            .debug_respond("control:test", id, "decision:other", "allow")
            .unwrap_err()
            .code,
        "debug_decision_identity_mismatch"
    );
    f.kernel
        .debug_respond("control:test", id, decision, "allow")
        .unwrap();
    let result = f
        .kernel
        .debug_inspect(&f.root.join("workspace"), id, 30000)
        .await
        .unwrap();
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(
        std::fs::read_to_string(f.root.join("workspace/approved.txt")).unwrap(),
        "actual write"
    );
    assert_eq!(result["authority"]["source"], "debugOperationDecision");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_inputs_and_cancelled_approvals_remain_queryable() {
    let f = Fixture::new();
    f.require_write_approval();
    let rejected = f.call("fs.read", json!({"paths":["a","b"]})).await;
    assert_eq!(rejected["status"], "inputRejected", "{rejected}");
    assert_eq!(rejected["timing"]["executor"]["coverage"], "notApplicable");
    let pending = f
        .call("fs.write", json!({"path":"no.txt","content":"no"}))
        .await;
    let cancelled = f
        .kernel
        .debug_cancel("control:test", pending["operationId"].as_str().unwrap())
        .unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    assert!(!f.root.join("workspace/no.txt").exists());
    assert_eq!(
        f.kernel.debug_metrics("control:test", &json!({})).unwrap()["range"]["matchedCount"],
        2
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn independent_reads_use_multiple_real_workers_with_overlapping_executor_spans() {
    let f = Fixture::new();
    let data = "a line of text to inspect\n".repeat(250_000);
    for index in 0..4 {
        std::fs::write(f.root.join(format!("workspace/{index}.txt")), &data).unwrap();
    }
    let calls: Vec<Value> = (0..4)
        .map(|index| {
            f.kernel
                .debug_call(
                    "control:test",
                    "fs.read",
                    json!({"path":format!("{index}.txt"),"startLine":240000,"maxLines":1}),
                )
                .unwrap()
        })
        .collect();
    let mut threads = HashSet::new();
    for call in calls {
        let result = f
            .kernel
            .debug_inspect(
                &f.root.join("workspace"),
                call["operationId"].as_str().unwrap(),
                30000,
            )
            .await
            .unwrap();
        assert_eq!(result["status"], "completed", "{result}");
        assert!(result["output"]["content"]
            .as_str()
            .unwrap()
            .contains("a line of text"));
        threads.insert(
            result["timing"]["executor"]["threadId"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    assert!(
        threads.len() > 1,
        "executor work must reach multiple actual threads"
    );
    let metrics = f
        .kernel
        .debug_metrics("control:test", &json!({"tool":"fs.read"}))
        .unwrap();
    assert!(
        metrics["readConcurrency"][0]["peakExecutingReads"]
            .as_u64()
            .unwrap()
            > 1,
        "{metrics}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_operation_observes_current_permission_publication() {
    let f = Fixture::new();
    let pending = f.call("bash", json!({"command":"printf permitted"})).await;
    assert_eq!(pending["status"], "approvalRequired", "{pending}");
    f.permission_settings.lock().unwrap()[crate::command_denylist::SETTING] = json!(["printf"]);
    let operation = pending["operationId"].as_str().unwrap();
    f.kernel
        .debug_respond(
            "control:test",
            operation,
            pending["decision"]["decisionId"].as_str().unwrap(),
            "allow",
        )
        .unwrap();
    let result = f
        .kernel
        .debug_inspect(&f.root.join("workspace"), operation, 30000)
        .await
        .unwrap();
    assert_eq!(result["status"], "denied", "{result}");
    assert_eq!(result["error"]["code"], "command_denied_by_rule");
    assert_eq!(result["timing"]["executor"]["coverage"], "notApplicable");
}

#[test]
fn historical_record_requires_a_matching_workspace_binding() {
    struct Workspaces(PathBuf);
    impl WorkspaceResolverPort for Workspaces {
        fn resolve(&self, id: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            let (name, access) = match id {
                "workspace:managed" => (
                    "managed",
                    WorkspaceAccess::SessionWorkdir("session:reject".into()),
                ),
                "workspace:project" => ("project", WorkspaceAccess::Project),
                _ => panic!("unexpected fixture workspace"),
            };
            Ok(ResolvedWorkspace {
                root: self.0.join(name).to_string_lossy().into(),
                access,
            })
        }
    }
    let root = tempfile::tempdir().unwrap();
    let record = json!({"sessionId":"session:reject","runId":"run:reject"});
    for with_project in [false, true] {
        let mut bindings = vec![json!({"workspaceId":"workspace:managed","displayName":"Managed"})];
        if with_project {
            bindings.push(json!({"workspaceId":"workspace:project","displayName":"Project"}));
        }
        let (kernel, _, _) = super::super::attempt_control_tests::kernel_with_workspaces(
            Arc::new(Workspaces(root.path().to_owned())),
            "fs.read",
            json!({"workspaceId":"workspace:managed","path":"sample.txt"}),
            crate::local_agent_product_tools::test_product_tools(),
            KernelExecutorConfig::default(),
            json!(bindings),
        );
        let matches = |name| {
            kernel
                .debug_record_in_workspace(&record, &root.path().join(name))
                .unwrap()
        };
        assert!(!matches("unrelated"));
        assert_eq!(matches("project"), with_project);
        assert_eq!(matches("managed"), !with_project);
    }
}

#[test]
fn session_record_reference_returns_original_fact_without_arbitrary_file_access() {
    struct Workspace(PathBuf);
    impl WorkspaceResolverPort for Workspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: self.0.to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let f = Fixture::new();
    std::fs::write(f.root.join("workspace/record.txt"), "record payload").unwrap();
    let (kernel, request, _) = super::super::attempt_control_tests::kernel_with_request(
        Arc::new(Workspace(f.root.join("workspace"))),
        "fs.read",
        json!({"workspaceId":"workspace:test","path":"record.txt"}),
    );
    let reply = kernel.execute(request).unwrap();
    let id = reply["record"]["recordId"].as_str().unwrap();
    let record = kernel
        .debug_result(
            "control:test",
            &json!({"recordId":id,"workspace":f.root.join("workspace")}),
        )
        .unwrap();
    assert_eq!(record, reply["record"]);
    assert_eq!(record["output"]["content"], "record payload");
    assert_eq!(
        kernel
            .debug_result(
                "control:test",
                &json!({"recordId":id,"workspace":f.root.join("workspace"),"ref":f.root.join("workspace/record.txt")})
            )
            .unwrap_err()
            .code,
        "debug_result_reference_invalid"
    );
    assert_eq!(
        kernel
            .debug_result(
                "control:test",
                &json!({"recordId":"record:absent","workspace":f.root.join("workspace")})
            )
            .unwrap_err()
            .code,
        "tool_record_not_found"
    );
    kernel.shutdown_plugins().unwrap();
    std::fs::remove_dir_all(&kernel.output_root).unwrap();
}
