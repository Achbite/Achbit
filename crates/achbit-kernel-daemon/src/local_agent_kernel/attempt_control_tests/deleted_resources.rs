use super::*;

struct NoExecution;
impl WorkspaceResolverPort for NoExecution {
    fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
        panic!("an archived attempt cannot authorize execution")
    }
}

#[test]
fn cold_delete_transfers_only_missing_cleanup_and_rolls_back_on_storage_failure() {
    for (scope, terminal, expected) in [
        ("workspace", false, Some("workspace_shell_unconfirmed")),
        ("host", false, Some("process_unconfirmed")),
        ("workspace", true, None),
    ] {
        let root = tempfile::tempdir().unwrap();
        let session_path = root.path().join("sessions.sqlite3");
        let tools = root.path().join("tool-record.sqlite3");
        let resolver: Arc<dyn WorkspaceResolverPort> = Arc::new(NoExecution);
        let (template, req, _) = kernel_with_request(
            resolver.clone(),
            "process",
            json!({"workspaceId":"workspace:test","action":"start","tool":"bash",
                "input":{"command":"sensitive-command"}}),
        );
        let payload = template
            .journal
            .read_events(&req.session_id, 0)
            .unwrap()
            .into_iter()
            .find(|event| event["type"] == "run.started")
            .unwrap()["payload"]
            .clone();
        drop(template);
        let journal = LocalAgentJournal::open(&session_path).unwrap();
        let session = req.session_id.as_str();
        journal
            .create_session(
                session,
                "Private title",
                &payload["workspaceBindings"],
                None,
                None,
            )
            .unwrap();
        journal.append(&json!({"type":"run.started","sessionId":session,"runId":req.run_id,"payload":payload})).unwrap();
        let append = |kind: &str, payload: Value| {
            journal
                .append(&json!({"type":kind,"sessionId":session,"runId":req.run_id,
                "callId":req.call_id,"payload":payload}))
                .unwrap()
        };
        append(
            "tool.requested",
            json!({"providerCallId":"provider:lost","attemptId":req.attempt_id,
            "toolName":req.tool_name,"input":req.input}),
        );
        append(
            "tool.started",
            json!({"attemptId":req.attempt_id,"startedAt":"1"}),
        );
        let mut job = json!({"jobId":"job:owned","sessionId":session,"runId":req.run_id,
            "callId":req.call_id,"attemptId":req.attempt_id,"status":"active","revision":1});
        let records = LocalToolRecordStore::open(&tools).unwrap();
        records
            .insert(
                &json!({"recordId":"record:started","sessionId":session,"runId":req.run_id,
            "callId":req.call_id,"attemptId":req.attempt_id,"toolName":req.tool_name,
            "preparedEffect":{"operation":"bash","processExecutionScope":scope},
            "outcome":"completed","startedAt":"1","completedAt":"2","output":{"job":job}}),
            )
            .unwrap();
        drop(records);
        append("process.updated", json!({"job":job}));
        job["revision"] = json!(2);
        job["status"] = json!("completed");
        if !terminal {
            job["attemptId"] = json!("attempt:other");
        }
        append("process.updated", json!({"job":job}));
        let open = || {
            LocalAgentKernel::open(
                &tools,
                LocalAgentJournal::open(&session_path).unwrap(),
                resolver.clone(),
            )
            .unwrap()
        };
        drop(journal);
        let kernel = open();
        let delete = || {
            kernel.delete_cold_archive(session, |pending| {
                kernel
                    .journal
                    .delete_archive(&session_path, &tools, session, pending)
            })
        };
        let inspect = Connection::open(&tools).unwrap();
        inspect
            .execute_batch(
                "CREATE TRIGGER reject_transfer BEFORE INSERT ON unconfirmed_runtime_resources
          BEGIN SELECT RAISE(ABORT, 'fixture cannot record cleanup'); END;",
            )
            .unwrap();
        if expected.is_some() {
            let error = delete().unwrap_err();
            assert!(error.message.contains("fixture cannot record cleanup"));
            assert!(kernel.journal.read_events(session, 0).unwrap().len() >= 5);
            assert!(kernel.records.read(&req.call_id).unwrap().is_some());
            inspect
                .execute_batch(
                    "DROP TRIGGER reject_transfer;
                CREATE TRIGGER ignore_transfer BEFORE INSERT ON unconfirmed_runtime_resources
                BEGIN SELECT RAISE(IGNORE); END;",
                )
                .unwrap();
            assert_eq!(
                delete().unwrap_err().code,
                "session_cleanup_evidence_write_failed"
            );
            assert!(kernel.records.read(&req.call_id).unwrap().is_some());
            inspect
                .execute_batch("DROP TRIGGER ignore_transfer;")
                .unwrap();
        }
        assert_eq!(delete().unwrap(), 1);
        assert!(kernel.records.read(&req.call_id).unwrap().is_none());
        assert!(kernel.journal.read_events(session, 0).is_err());
        let release =
            ReleaseToolCatalogRequest::new(session, &req.run_id, &req.kernel_catalog_snapshot_ref);
        for owner in [kernel, open(), open()] {
            let rows = inspect.prepare("SELECT session_id,run_id,call_id,attempt_id,job_id,reason FROM unconfirmed_runtime_resources")
                .unwrap().query_map([],|row| (0..6).map(|i| row.get::<_,String>(i)).collect::<Result<Vec<_>,_>>())
                .unwrap().collect::<Result<Vec<_>,_>>().unwrap();
            let retained = expected
                .into_iter()
                .map(|reason| {
                    vec![
                        session,
                        &req.run_id,
                        &req.call_id,
                        &req.attempt_id,
                        "job:owned",
                        reason,
                    ]
                })
                .collect::<Vec<_>>();
            assert_eq!(rows, retained);
            assert_eq!(
                owner.release_catalog(release.clone()).unwrap_err().code,
                "tool_catalog_run_binding_not_found"
            );
            let cleanup = owner.while_cache_idle(|| Ok(()));
            if expected == Some("workspace_shell_unconfirmed") {
                assert_eq!(cleanup.unwrap_err(), "storage_cache_cleanup_unconfirmed");
            } else {
                cleanup.unwrap();
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn managed_shell_cannot_start_without_an_identity_or_repeat_when_its_receipt_is_lost() {
    struct Fixture(tempfile::TempDir);
    impl WorkspaceResolverPort for Fixture {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            Ok(ResolvedWorkspace {
                root: self.0.path().to_string_lossy().into(),
                access: WorkspaceAccess::Project,
            })
        }
    }
    let project = Arc::new(Fixture(tempfile::tempdir().unwrap()));
    let marker = project.0.path().join("entered");
    let (kernel, request, _) = kernel_with_executor(
        project.clone(),
        "bash",
        json!({"workspaceId":"workspace:test","command":"printf x >> entered",
               "requestHostPermission":"Exercise a private fixture"}),
        crate::local_agent_product_tools::test_product_tools(),
        KernelExecutorConfig {
            shell_program: Some(
                achbit_kernel_runtime::shell_environment::discover("bash").unwrap(),
            ),
            execution_path: Some(
                achbit_kernel_runtime::shell_environment::resolved_agent_shell_path()
                    .unwrap()
                    .into_string()
                    .unwrap(),
            ),
            ..Default::default()
        },
    );
    let pending = || {
        let facts = kernel
            .journal
            .run_cleanup_facts(&request.session_id, &request.run_id)
            .unwrap();
        kernel
            .records
            .missing_cleanup(&request.session_id, &request.run_id, facts)
            .unwrap()
            .len()
    };
    let execute_sql = |sql: &str| {
        kernel
            .records
            .connection
            .lock()
            .unwrap()
            .execute_batch(sql)
            .unwrap()
    };
    assert_eq!(
        kernel.execute(request.clone()).unwrap()["status"],
        "approvalRequired"
    );
    assert_eq!(pending(), 0);
    kernel.journal.append(&json!({"type":"session.permissions.updated","sessionId":request.session_id,
        "payload":{"commandId":"command:allow","patches":{"agent.permissions.shell":"allow","agent.permissions.shellAccess":"full"}}})).unwrap();
    execute_sql(
        "CREATE TRIGGER deny_launch BEFORE INSERT ON unconfirmed_runtime_resources
        BEGIN SELECT RAISE(ABORT,'cannot register'); END;",
    );
    assert!(kernel
        .execute(request.clone())
        .unwrap_err()
        .message
        .contains("cannot register"));
    assert!(!marker.exists());
    assert_eq!(pending(), 0);
    execute_sql(
        "DROP TRIGGER deny_launch;
        CREATE TRIGGER lose_receipt BEFORE INSERT ON tool_records
        BEGIN SELECT RAISE(ABORT,'fixture receipt lost'); END;",
    );
    assert!(kernel
        .execute(request.clone())
        .unwrap_err()
        .message
        .contains("fixture receipt lost"));
    assert_eq!(std::fs::read(&marker).unwrap(), b"x");
    assert_eq!(pending(), 1);
    assert!(!kernel.records.unresolved_cache_user().unwrap());
    execute_sql("DROP TRIGGER lose_receipt");
    assert_eq!(
        kernel.execute(request.clone()).unwrap_err().code,
        "tool_execution_registration_failed"
    );
    assert_eq!(std::fs::read(&marker).unwrap(), b"x");
    assert_eq!(pending(), 1);
}

#[test]
fn restart_indeterminate_attempt_without_progress_or_job_is_not_released() {
    let (kernel, req, _) = kernel_with_request(Arc::new(NoExecution), "process", json!({}));
    kernel.records.track_process_launch(&req, false).unwrap();
    kernel
        .records
        .insert(
            &json!({"recordId":"record:interrupted","sessionId":req.session_id,"runId":req.run_id,
        "callId":req.call_id,"attemptId":req.attempt_id,"toolName":req.tool_name,
        "preparedEffect":{"operation":"bash","processExecutionScope":"workspace"},
        "outcome":"indeterminate","startedAt":"1","completedAt":"2"}),
        )
        .unwrap();
    let facts = kernel
        .journal
        .run_cleanup_facts(&req.session_id, &req.run_id)
        .unwrap();
    assert_eq!(
        kernel
            .records
            .missing_cleanup(&req.session_id, &req.run_id, facts)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn github_probe_and_record_release_only_the_matching_process_launch() {
    let (kernel, req, _) = kernel_with_request(Arc::new(NoExecution), "process", json!({}));
    let store = &kernel.records;
    let pending = || {
        store.connection.lock().unwrap().query_row(
            "SELECT count(*) FROM unconfirmed_runtime_resources WHERE reason='process_unconfirmed'",
            [], |row| row.get::<_, i64>(0)
        ).unwrap()
    };
    store.track_process_launch(&req, true).unwrap();
    assert!(!store.unresolved_cache_user().unwrap());
    let mut wrong = req.clone();
    wrong.attempt_id = "attempt:other".into();
    assert!(store.finish_github_probe(&wrong).is_err());
    assert_eq!(pending(), 1);
    assert!(store.track_process_launch(&req, true).is_err());
    assert!(store.finish_github_probe(&req).unwrap());
    assert!(store.finish_github_probe(&req).is_err());
    assert_eq!(pending(), 0);

    store.track_process_launch(&req, true).unwrap();
    let record = json!({"recordId":"record:github","sessionId":req.session_id,"runId":req.run_id,
        "callId":req.call_id,"attemptId":req.attempt_id,"toolName":"github.actions.logs",
        "preparedEffect":{"operation":"github.actions.logs"},"outcome":"completed","startedAt":"1","completedAt":"2"});
    store.connection.lock().unwrap().execute_batch(
        "CREATE TRIGGER reject_record AFTER INSERT ON tool_records BEGIN SELECT RAISE(ABORT,'lost receipt'); END;"
    ).unwrap();
    assert!(store
        .insert(&record)
        .unwrap_err()
        .message
        .contains("lost receipt"));
    assert_eq!(pending(), 1);
    store
        .connection
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_record")
        .unwrap();
    store.connection.lock().unwrap().execute_batch("CREATE TRIGGER ignore_record BEFORE INSERT ON tool_records BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert_eq!(
        store.insert(&record).unwrap_err().code,
        "tool_record_append_failed"
    );
    assert_eq!(pending(), 1);
    store
        .connection
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER ignore_record")
        .unwrap();
    store.insert(&record).unwrap();
    assert_eq!(pending(), 0);
}

#[test]
fn a_tool_receipt_cannot_release_an_attempt_with_unconfirmed_cli_cleanup() {
    let (kernel, request, _) = kernel_with_request(Arc::new(NoExecution), "process", json!({}));
    let release = ReleaseToolCatalogRequest::new(
        &request.session_id,
        &request.run_id,
        &request.kernel_catalog_snapshot_ref,
    );
    let store = &kernel.records;
    store.track_process_launch(&request, true).unwrap();
    let failure = store
        .with_cli_cleanup(&request, None, |cleanup| {
            *cleanup = Some(crate::local_agent_cli::StopFailure {
                first: std::io::Error::other("first refused"),
                retry: Some(std::io::Error::other("retry refused")),
            });
            Err(ToolCatalogError {
                code: "cli_process_failed",
                message: "original failure".into(),
                input_issues: None,
            })
        })
        .unwrap_err();
    assert_eq!(failure, "cli_process_failed: original failure; cleanup failed: first refused; cleanup retry failed: retry refused");
    assert!(!store.finish_github_probe(&request).unwrap());
    store.insert(&json!({"recordId":"record:github","sessionId":request.session_id,"runId":request.run_id,
        "callId":request.call_id,"attemptId":request.attempt_id,"toolName":"github.actions.logs",
        "preparedEffect":{"operation":"github.actions.logs"},"outcome":"failed","startedAt":"1","completedAt":"2"})).unwrap();
    assert!(store
        .has_unconfirmed_cli_cleanup(&request.session_id, &request.run_id)
        .unwrap());
    assert!(!store
        .has_unconfirmed_cli_cleanup(&request.session_id, "run:other")
        .unwrap());
    assert!(!store.unresolved_cache_user().unwrap());
    for _ in 0..2 {
        assert_eq!(
            kernel.release_catalog(release.clone()).unwrap_err().code,
            "run_runtime_cleanup_unconfirmed"
        );
    }
}

#[test]
fn cli_launch_and_acknowledgement_require_the_same_durable_job_owner() {
    let (kernel, request, _) = kernel_with_request(Arc::new(NoExecution), "process", json!({}));
    let store = &kernel.records;
    let sql = |sql: &str| store.connection.lock().unwrap().execute_batch(sql).unwrap();
    let owned = || {
        store
            .has_unconfirmed_cli_cleanup(&request.session_id, &request.run_id)
            .unwrap()
    };
    sql("CREATE TRIGGER reject_cli BEFORE INSERT ON unconfirmed_runtime_resources BEGIN SELECT RAISE(IGNORE); END;");
    let launch = || {
        store.with_cli_cleanup(&request, Some("job:test"), |_| {
            panic!("unregistered or duplicate launch")
        })
    };
    assert!(launch().unwrap_err().contains("registration failed"));
    assert!(!owned());
    sql("DROP TRIGGER reject_cli");
    let complete = |_: &mut Option<crate::local_agent_cli::StopFailure>| {
        assert!(owned());
        Ok(KernelToolExecutionResult {
            invocation_id: request.attempt_id.clone(),
            outcome: KernelToolExecutionOutcome::Completed,
            output: json!("already applied"),
            error: None,
        })
    };
    assert_eq!(
        store
            .with_cli_cleanup(&request, Some("job:test"), complete)
            .unwrap()
            .output,
        "already applied"
    );
    assert!(!owned());
    sql("CREATE TRIGGER reject_ack BEFORE DELETE ON unconfirmed_runtime_resources BEGIN SELECT RAISE(IGNORE); END;");
    assert_eq!(
        store
            .with_cli_cleanup(&request, Some("job:test"), complete)
            .unwrap()
            .output,
        "already applied"
    );
    assert!(owned());
    sql("DROP TRIGGER reject_ack");
    assert!(launch().unwrap_err().contains("registration failed"));
    store
        .with_cli_cleanup(&request, Some("job:other"), complete)
        .unwrap();
    assert!(owned());
}

#[test]
fn completed_cli_output_does_not_confirm_process_cleanup() {
    let (kernel, request, _) = kernel_with_request(Arc::new(NoExecution), "process", json!({}));
    let store = &kernel.records;
    store.track_process_launch(&request, true).unwrap();
    let result = store
        .with_cli_cleanup(&request, None, |cleanup| {
            *cleanup = Some(crate::local_agent_cli::StopFailure {
                first: std::io::Error::other("stop failed"),
                retry: Some(std::io::Error::other("retry failed")),
            });
            Ok(KernelToolExecutionResult {
                invocation_id: request.attempt_id.clone(),
                outcome: KernelToolExecutionOutcome::Completed,
                output: json!("already applied"),
                error: None,
            })
        })
        .unwrap();
    assert_eq!(result.output, "already applied");
    assert!(store
        .has_unconfirmed_cli_cleanup(&request.session_id, &request.run_id)
        .unwrap());
    assert!(!store.finish_github_probe(&request).unwrap());
    let mut wrong = request.clone();
    wrong.attempt_id = "attempt:other".into();
    assert!(store.finish_github_probe(&wrong).is_err());
}
