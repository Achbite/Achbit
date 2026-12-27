use super::*;

#[test]
fn approval_reassessment_checks_the_previous_owner_and_unconfirmed_work_before_stopping() {
    let resolver: Arc<dyn WorkspaceResolverPort> =
        Arc::new(CurrentWorkspace(WorkspaceAccess::Project));
    let (original, request, _) = kernel_with_request(resolver.clone(), "process", json!({}));
    let journal = original.journal.clone();
    drop(original);
    let kernel = LocalAgentKernel::open(Path::new(":memory:"), journal.clone(), resolver).unwrap();
    let state = |catalog: &str, check| {
        kernel
            .previous_approval_state(
                request.session_id.clone(),
                request.run_id.clone(),
                catalog.to_owned(),
                check,
            )
            .unwrap()
    };
    let catalog = &request.kernel_catalog_snapshot_ref;
    assert_eq!(state("catalog:wrong", true), "missing");
    assert_eq!(state(catalog, true), "previous");
    kernel.records.track_process_launch(&request, true).unwrap();
    assert_eq!(state(catalog, false), "previous");
    assert_eq!(state(catalog, true), "blocked");
    assert!(kernel.records.finish_github_probe(&request).unwrap());
    assert_eq!(state(catalog, true), "previous");
    // A stop command may survive without its finalization event after a crash.
    journal
        .commit_command(&json!({
            "command":{"schemaVersion":"achbit.command.v3","type":"run.cancel",
                "sessionId":request.session_id,"runId":request.run_id,"commandId":"stop:user"},
            "events":[],
            "reply":{"schemaVersion":"achbit.command-reply.v3","status":"accepted",
                "sessionId":request.session_id,"commandId":"stop:user","revision":0}
        }))
        .unwrap();
    assert_eq!(state(catalog, false), "blocked");
    assert_eq!(state(catalog, true), "blocked");
    assert!(!journal
        .has_finishing_stop(&request.session_id, &request.run_id)
        .unwrap());
    assert!(kernel.lock_generations().unwrap().run_bindings.is_empty());
}

#[test]
fn restart_finishes_only_preexisting_unreleased_catalogs_without_rebinding_tools() {
    struct UnexpectedResolver;
    impl WorkspaceResolverPort for UnexpectedResolver {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            panic!("recovery must not execute tools")
        }
    }
    let resolver: Arc<dyn WorkspaceResolverPort> = Arc::new(UnexpectedResolver);
    let (kernel, request, catalog) = kernel_with_request(
        resolver.clone(),
        "fs.read",
        json!({"workspaceId":"workspace:test", "path":"fixture.txt"}),
    );
    let journal = kernel.journal.clone();
    let release = ReleaseToolCatalogRequest::new(
        "session:reject",
        "run:reject",
        catalog["kernelCatalogSnapshotRef"].as_str().unwrap(),
    );
    // A journal fact written after this Kernel opened cannot authorize recovery.
    let before =
        LocalAgentKernel::open(Path::new(":memory:"), journal.clone(), resolver.clone()).unwrap();
    journal.append(&json!({"type":"run.finishing", "sessionId":"session:reject", "runId":"run:reject",
        "payload":{"outcome":"failed", "error":{"code":"original_failure", "message":"Keep this error"}}})).unwrap();
    assert_eq!(
        before.release_catalog(release.clone()).unwrap_err().code,
        "tool_catalog_run_binding_not_found"
    );
    // A cold stop is admitted by Session before it asks for a physical release.
    let stop = |id: &str, run_id: &str| {
        journal
            .commit_command(&json!({
                "command": {"schemaVersion": "achbit.command.v3", "type": "run.cancel",
                    "sessionId": "session:reject", "runId": run_id, "commandId": id},
                "events": [],
                "reply": {"schemaVersion": "achbit.command-reply.v3", "status": "accepted",
                    "sessionId": "session:reject", "commandId": id, "revision": 0}
            }))
            .unwrap()
    };
    stop("stop:other", "run:other");
    assert_eq!(
        before.release_catalog(release.clone()).unwrap_err().code,
        "tool_catalog_run_binding_not_found"
    );
    stop("stop:original", "run:reject");
    let cold =
        LocalAgentKernel::open(Path::new(":memory:"), journal.clone(), resolver.clone()).unwrap();
    let failed = cold.delete_cold_archive("session:reject", |_| {
        Err::<(), _>(LocalAgentStoreError::new("delete_failed", "still present"))
    });
    assert_eq!(failed.unwrap_err().code, "delete_failed");
    assert_eq!(
        cold.while_cache_idle(|| Ok(())).unwrap_err(),
        "storage_cache_in_use"
    );
    cold.delete_cold_archive("session:reject", |_| Ok(()))
        .unwrap();
    cold.while_cache_idle(|| Ok(())).unwrap();
    assert_eq!(
        cold.release_catalog(release.clone()).unwrap_err().code,
        "tool_catalog_run_binding_not_found"
    );
    let stopped = before.release_catalog(release.clone()).unwrap();
    assert_eq!(stopped["recoveredAfterRestart"], true);
    assert!(before.lock_generations().unwrap().run_bindings.is_empty());
    drop(before);
    kernel.shutdown_plugins().unwrap();
    drop(kernel);
    let restored =
        LocalAgentKernel::open(Path::new(":memory:"), journal.clone(), resolver.clone()).unwrap();
    assert!(restored.lock_generations().unwrap().run_bindings.is_empty());
    for (session, run, snapshot) in [
        (
            "session:other",
            "run:reject",
            release.kernel_catalog_snapshot_ref.as_str(),
        ),
        (
            "session:reject",
            "run:other",
            release.kernel_catalog_snapshot_ref.as_str(),
        ),
        ("session:reject", "run:reject", "catalog:unknown"),
    ] {
        assert_eq!(
            restored
                .release_catalog(ReleaseToolCatalogRequest::new(session, run, snapshot))
                .unwrap_err()
                .code,
            "tool_catalog_run_binding_not_found"
        );
    }
    let next = RunCatalogKey {
        session_id: "session:reject".into(),
        run_id: "run:reject".into(),
        snapshot_ref: "catalog:second".into(),
    };
    restored
        .lock_generations()
        .unwrap()
        .previous_owner_bindings
        .insert(next, true);
    assert_eq!(
        restored.while_cache_idle(|| Ok(())).unwrap_err(),
        "storage_cache_in_use"
    );
    let receipt = restored.release_catalog(release.clone()).unwrap();
    assert_eq!(receipt["released"], true);
    assert_eq!(receipt["recoveredAfterRestart"], true);
    restored.while_cache_idle(|| Ok(())).unwrap();
    let other = restored
        .release_catalog(ReleaseToolCatalogRequest::new(
            "session:reject",
            "run:reject",
            "catalog:second",
        ))
        .unwrap();
    assert_eq!(other["recoveredAfterRestart"], true);
    assert_eq!(other["alreadyReleased"], true);
    assert_eq!(receipt["alreadyReleased"], false);
    assert_eq!(
        restored.release_catalog(release.clone()).unwrap()["alreadyReleased"],
        true
    );
    assert!(
        restored.execute(request).is_err(),
        "a recovery receipt must not recreate executors"
    );
    journal.append(&json!({"type":"run.runtime.released", "sessionId":"session:reject", "runId":"run:reject",
        "payload":{"runRuntimeSnapshotRef":"runtime:test", "extensionGenerationRef":"extension:test",
            "kernelCatalogSnapshotRef":release.kernel_catalog_snapshot_ref, "providerRuntimeRef":"provider:test",
            "pluginInstanceRefs":[], "alreadyReleased":false, "recoveredAfterRestart":true}})).unwrap();
    drop(restored);
    let finished = LocalAgentKernel::open(Path::new(":memory:"), journal, resolver).unwrap();
    assert_eq!(
        finished.release_catalog(release).unwrap_err().code,
        "tool_catalog_run_binding_not_found"
    );
}

#[test]
fn first_cancel_phase_is_frozen_for_the_execution_owner() {
    let control = AttemptControl::default();
    control.request_cancel();
    assert!(!control.start_execution());
    control.request_cancel();

    assert!(control.cancellation.is_cancelled());
    assert_eq!(control.claim_outcome(), Some(ActivePhase::Prepared));
    control.finish();
    assert!(control.wait_complete(Duration::ZERO));
}

#[test]
fn cancellation_after_outcome_claim_does_not_rewrite_the_result() {
    let control = AttemptControl::default();
    assert_eq!(control.claim_outcome(), None);
    control.request_cancel();

    assert!(!control.cancellation.is_cancelled());
    control.finish();
    assert!(control.wait_complete(Duration::ZERO));
}

#[test]
fn cancellation_handle_observes_the_current_execution_phase() {
    let control = AttemptControl::default();
    let pending_cancellation = control.clone();
    assert!(control.start_execution());
    pending_cancellation.request_cancel();
    assert!(control.cancellation.is_cancelled());
    assert_eq!(control.claim_outcome(), Some(ActivePhase::Executing));
    control.finish();
    assert!(pending_cancellation.wait_complete(Duration::ZERO));
}

#[test]
fn a_cancellation_waiter_distinguishes_a_connection_gate_from_an_unconfirmed_execution() {
    for gate in [false, true] {
        let control = AttemptControl::default();
        let waiter = control.clone();
        assert!(control.start_execution());
        waiter.request_cancel();
        assert_eq!(control.claim_outcome(), Some(ActivePhase::Executing));
        if gate {
            control.mark_approval_pending();
        }
        assert!(!waiter.completed_without_effect());
        control.finish();
        assert_eq!(waiter.completed_without_effect(), gate);
    }
}

#[test]
fn cancellation_during_execution_preserves_the_original_failure_in_the_record() {
    struct UnusedWorkspace;
    impl WorkspaceResolverPort for UnusedWorkspace {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            panic!("session.read has no workspace effect")
        }
    }
    struct FailedReader;
    impl crate::local_agent_product_tools::SessionReadPort for FailedReader {
        fn read(&self, _: Value) -> Result<Value, crate::session_service::SessionServiceError> {
            Err(crate::session_service::SessionServiceError::new(
                "fixture_cleanup_failed",
                "original cleanup failure",
            ))
        }
    }
    let product = Arc::new(crate::local_agent_product_tools::ProductTools::new(
        Arc::new(FailedReader),
    ));
    let (kernel, request, _) = kernel_with_product_tools(
        Arc::new(UnusedWorkspace),
        "session.read",
        json!({"sessionId":"session:reject"}),
        product,
    );
    let kernel = Arc::new(kernel);
    let cancelling_kernel = Arc::clone(&kernel);
    let call_id = request.call_id.clone();
    let progress = achbit_kernel_runtime::executors::KernelProgressSink::new(move |event| {
        if matches!(
            event,
            achbit_kernel_runtime::executors::KernelToolProgress::Started { .. }
        ) {
            cancelling_kernel.lock_active().unwrap()[&call_id]
                .control
                .request_cancel();
        }
    });
    let reply = kernel
        .execute_with_progress(request.clone(), progress)
        .unwrap();
    assert_eq!(reply["status"], "indeterminate");
    assert_eq!(reply["record"]["outcome"], "indeterminate");
    assert_eq!(
        reply["record"]["error"]["code"],
        "tool_effect_outcome_unknown"
    );
    assert!(reply["record"]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("fixture_cleanup_failed: original cleanup failure"));
    assert_eq!(
        kernel.records.read(&request.call_id).unwrap().unwrap(),
        reply["record"]
    );
}

#[test]
fn restart_requires_the_same_managed_job_terminal_even_before_the_first_feed_update() {
    struct UnexpectedResolver;
    impl WorkspaceResolverPort for UnexpectedResolver {
        fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
            panic!("recovery must not execute tools")
        }
    }
    for tool in ["process", "bash"] {
        let resolver: Arc<dyn WorkspaceResolverPort> = Arc::new(UnexpectedResolver);
        let (mut kernel, req, _) = kernel_with_request(
            resolver.clone(),
            tool,
            json!({"workspaceId":"workspace:test","command":"fixture"}),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tool.sqlite3");
        kernel.records = LocalToolRecordStore::open(&path).unwrap();
        let journal = kernel.journal.clone();
        let append = |kind: &str, payload: Value| {
            journal
                .append(
                    &json!({"type":kind,"sessionId":req.session_id,"runId":req.run_id,
                "callId":req.call_id,"payload":payload}),
                )
                .unwrap()
        };
        append(
            "tool.requested",
            json!({"providerCallId":"provider:lost","attemptId":req.attempt_id,
            "toolName":tool,"input":req.input}),
        );
        append(
            "tool.started",
            json!({"attemptId":req.attempt_id,"startedAt":"1"}),
        );
        let mut job = json!({"jobId":"job:primary","sessionId":req.session_id,"runId":req.run_id,
            "callId":req.call_id,"attemptId":req.attempt_id,"status":"active","revision":1});
        kernel.records.insert(&json!({"recordId":"record:started","sessionId":req.session_id,"runId":req.run_id,
            "callId":req.call_id,"attemptId":req.attempt_id,"toolName":tool,"preparedEffect":{"operation":"bash"},
            "outcome":"completed","startedAt":"1","completedAt":"2","output":{"job":job}})).unwrap();
        journal
            .append(
                &json!({"type":"run.finishing","sessionId":req.session_id,"runId":req.run_id,
            "payload":{"outcome":"cancelled"}}),
            )
            .unwrap();
        drop(kernel);
        let restored = LocalAgentKernel::open(&path, journal.clone(), resolver).unwrap();
        let release = || {
            restored.release_catalog(ReleaseToolCatalogRequest::new(
                &req.session_id,
                &req.run_id,
                &req.kernel_catalog_snapshot_ref,
            ))
        };
        // Kernel committed the start receipt before Session observed the job.
        assert_eq!(
            release().unwrap_err().code,
            "run_runtime_cleanup_unconfirmed"
        );
        job["status"] = json!("cancelled");
        for (revision, job_id, attempt_id) in [
            (2, "job:other", req.attempt_id.as_str()),
            (3, "job:primary", "attempt:other"),
            (4, "job:primary", req.attempt_id.as_str()),
        ] {
            job["jobId"] = json!(job_id);
            job["attemptId"] = json!(attempt_id);
            job["revision"] = json!(revision);
            append("process.updated", json!({"job":job}));
            if revision < 4 {
                assert_eq!(
                    release().unwrap_err().code,
                    "run_runtime_cleanup_unconfirmed"
                );
            }
        }
        assert_eq!(release().unwrap()["recoveredAfterRestart"], true);
    }
}
