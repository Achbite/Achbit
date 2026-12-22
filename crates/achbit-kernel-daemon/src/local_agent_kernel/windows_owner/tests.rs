use super::*;
use achbit_kernel_runtime::executors::KernelToolExecutionOutcome;

fn fixture() -> (LocalToolRecordStore, Value) {
    let store = LocalToolRecordStore::open(Path::new(":memory:")).unwrap();
    let job = json!({"sessionId":"s","runId":"r","callId":"c","attemptId":"a","jobId":"j",
        "toolName":"powershell","status":"active","revision":1,"output":{}});
    let db = store.connection.lock().unwrap();
    db.execute(
        "INSERT INTO tool_records(record_id,session_id,run_id,call_id,attempt_id,tool_name,
        operation,logical_targets_json,outcome,record_json,started_at,completed_at)
        VALUES('t','s','r','c','a','process','powershell','[]','completed',?1,'1','2')",
        [
            json!({"preparedEffect":{"processExecutionScope":"workspace"},"output":{"job":job}})
                .to_string(),
        ],
    )
    .unwrap();
    db.execute("INSERT INTO windows_workspace_owners(ticket,host_id,session_id,run_id,call_id,attempt_id,
        job_id,backend,request_digest,phase) VALUES('token','old','s','r','c','a','j','windows-mxc',?1,'issued')",
        [&b"digest"[..]]).unwrap();
    drop(db);
    (store, job)
}

fn cancelled() -> KernelToolExecutionResult {
    KernelToolExecutionResult {
        invocation_id: "a".into(),
        outcome: KernelToolExecutionOutcome::Failed,
        error: Some(KernelToolExecutionFailure {
            code: "tool_execution_cancelled".into(),
            message: "Cancelled".into(),
        }),
        output: json!({"executionScope":"workspace","sandboxBackend":"windows-mxc","stdout":"tail","stderr":"",
           "fullOutput":{"stdout":{"bytes":90001}},"truncated":true,"details":{"sandbox":{"selectedBackend":"windows-mxc",
           "actualBackend":"windows-mxc","v":1,"phase":"run","operation":"wait","commandStarted":"unknown","processReaped":true,
           "outputArchived":true,"tempCleanup":"removed"}}}),
    }
}

#[test]
fn claim_and_publication_are_single_use_and_bound_to_authorized_attempt() {
    let (store, _) = fixture();
    assert!(store.release_windows_owners("s", "r").is_err());
    let db = store.connection.lock().unwrap();
    let mut result = cancelled();
    assert!(publish(&db, "token", &result).is_err());
    assert!(claim(&db, "token", b"other").is_err());
    assert!(claim(&db, "other", b"digest").is_err());
    claim(&db, "token", b"digest").unwrap();
    assert!(claim(&db, "token", b"digest").is_err());
    result.invocation_id = "other".into();
    assert!(publish(&db, "token", &result).is_err());
    publish(&db, "token", &cancelled()).unwrap();
    assert!(publish(&db, "token", &cancelled()).is_err());
    drop(db);
    store.release_windows_owners("s", "r").unwrap();
    assert_eq!(
        store
            .connection
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM windows_workspace_owners", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap(),
        0
    );
}

#[test]
fn only_confirmed_cleanup_can_finish_the_previous_hosts_exact_active_job() {
    let (store, _) = fixture();
    let read = |store: &LocalToolRecordStore, seen: Value| {
        let request = serde_json::from_value(
            json!({"sessionId":"s","runId":"r","cancel":true,"revisions":seen}),
        )
        .unwrap();
        let active = std::collections::HashMap::from([(
            ManagedJobIdentity {
                job_id: "j".into(),
                call_id: "c".into(),
                attempt_id: "a".into(),
            },
            7,
        )]);
        store.recover_windows_jobs(&request, &active).unwrap()
    };
    assert_eq!(read(&store, json!({})), (vec![], true));
    let db = store.connection.lock().unwrap();
    claim(&db, "token", b"digest").unwrap();
    publish(&db, "token", &cancelled()).unwrap();
    drop(db);
    let mut same = store.clone();
    same.incarnation = "old".to_string();
    assert!(read(&same, json!({})).0.is_empty());
    assert!(read(&store, json!({"j":6})).0.is_empty());
    let (jobs, pending) = read(&store, json!({}));
    assert!(!pending);
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["status"], "cancelled");
    assert_eq!(jobs[0]["revision"], 8);
    assert_eq!(jobs[0]["output"]["stdoutBytes"], 90001);
    assert_eq!(jobs[0]["output"]["truncated"], true);
    let db = store.connection.lock().unwrap();
    db.execute("DELETE FROM tool_records WHERE record_id='t'", [])
        .unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM windows_workspace_owners", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
}

#[test]
fn process_exit_alone_is_insufficient() {
    let mut rollback = cancelled();
    rollback.output["details"]["sandbox"]["phase"] = json!("cleanup");
    rollback.output["details"]["sandbox"]["operation"] = json!("tagLock");
    assert!(!matches_cleanup(&rollback, "a", "windows-mxc"));
    assert!(!matches_cleanup(&cancelled(), "different", "windows-mxc"));
    assert!(!matches_cleanup(&cancelled(), "a", "windows-lpac"));
    for field in [
        "v",
        "phase",
        "operation",
        "commandStarted",
        "selectedBackend",
        "actualBackend",
        "processReaped",
        "outputArchived",
        "tempCleanup",
    ] {
        let mut result = cancelled();
        result.output["details"]["sandbox"][field] = Value::Null;
        assert!(!matches_cleanup(&result, "a", "windows-mxc"), "{field}");
    }
}

fn before_launch() -> KernelToolExecutionResult {
    let mut result = cancelled();
    result.output = json!({"stage":"execution", "details":{"sandbox":{
        "v":1, "selectedBackend":"windows-mxc", "phase":"resolve", "operation":"ownerSetup",
        "commandStarted":"no", "reasonCode":"tool_execution_cancelled"
    }}});
    result
}

#[test]
fn a_claimed_setup_failure_survives_host_loss_without_inventing_a_process() {
    let (store, _) = fixture();
    let mut result = before_launch();
    let error = result.error.as_mut().unwrap();
    error.code = "tool_execution_failed".into();
    error.message = "Acquire sandbox ACL mutex: wait result 258".into();
    result.output["details"]["sandbox"]["reasonCode"] = json!(error.code);
    let db = store.connection.lock().unwrap();
    claim(&db, "token", b"digest").unwrap();
    publish(&db, "token", &result).unwrap();
    assert!(publish(&db, "token", &result).is_err());
    drop(db);
    let request = serde_json::from_value(
        json!({"sessionId":"s","runId":"r","cancel":true,"revisions":{"j":1}}),
    )
    .unwrap();
    let active = std::collections::HashMap::from([(
        ManagedJobIdentity {
            job_id: "j".into(),
            call_id: "c".into(),
            attempt_id: "a".into(),
        },
        1,
    )]);
    let (jobs, pending) = store.recover_windows_jobs(&request, &active).unwrap();
    assert!(!pending);
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["status"], "failed");
    assert_eq!(jobs[0]["error"], json!(result.error));
    assert_eq!(jobs[0]["result"], result.output);
    store.release_windows_owners("s", "r").unwrap();
}

#[test]
fn unconfirmed_cleanup_blocks_live_release_even_after_publication() {
    let mut result = cancelled();
    result.output["details"]["sandbox"]["processReaped"] = json!(false);
    let (store, _) = fixture();
    let db = store.connection.lock().unwrap();
    claim(&db, "token", b"digest").unwrap();
    publish(&db, "token", &result).unwrap();
    drop(db);
    let error = store.release_windows_owners("s", "r").unwrap_err();
    assert_eq!(error.code, "managed_process_cleanup_unconfirmed");
}

#[test]
fn a_refused_launch_requires_consistent_cleanup_evidence() {
    let mut scratch = before_launch();
    scratch.output["details"]["sandbox"]["operation"] = json!("createScratch");
    assert!(matches_cleanup(&scratch, "a", "windows-mxc"));
    let facts = &mut scratch.output["details"]["sandbox"];
    facts["phase"] = json!("launch");
    facts["operation"] = json!("initializeScratch");
    assert!(!confirmed_before_launch(facts, "windows-mxc"));
    facts["tempCleanup"] = json!("failed");
    assert!(!confirmed_before_launch(facts, "windows-mxc"));
    facts["tempCleanup"] = json!("removed");
    assert!(confirmed_before_launch(facts, "windows-mxc"));
    assert!(matches_cleanup(&before_launch(), "a", "windows-mxc"));
    for (name, value) in [
        ("commandStarted", json!("unknown")),
        ("phase", json!("run")),
        ("actualBackend", json!("windows-lpac")),
        ("tempCleanup", json!("failed")),
        ("processReaped", json!(false)),
        ("outputArchived", json!(true)),
        ("reasonCode", json!("different")),
    ] {
        let mut result = before_launch();
        result.output["details"]["sandbox"][name] = value;
        assert!(!matches_cleanup(&result, "a", "windows-mxc"), "{name}");
    }
    let mut result = before_launch();
    let facts = &mut result.output["details"]["sandbox"];
    facts["phase"] = json!("launch");
    facts["operation"] = json!("mxcHandshake");
    facts["processReaped"] = json!(true);
    assert!(!matches_cleanup(&result, "a", "windows-mxc"));
    result.output["details"]["sandbox"]["tempCleanup"] = json!("removed");
    assert!(matches_cleanup(&result, "a", "windows-mxc"));
    let mut absent = result.clone();
    let facts = &mut absent.output["details"]["sandbox"];
    facts.as_object_mut().unwrap().remove("processReaped");
    assert!(!confirmed_before_launch(facts, "windows-mxc"));
    facts["operation"] = json!("unrecognized");
    assert!(!confirmed_before_launch(facts, "windows-mxc"));
    facts["phase"] = json!("policy");
    facts["operation"] = json!("acl");
    assert!(!confirmed_before_launch(facts, "windows-lpac"));
    facts["processReaped"] = json!(true);
    assert!(confirmed_before_launch(facts, "windows-lpac"));
    facts["phase"] = json!("cleanup");
    facts["operation"] = json!("tagLease");
    assert!(!confirmed_before_launch(facts, "windows-lpac"));
    result.output["exitCode"] = json!(0);
    assert!(!matches_cleanup(&result, "a", "windows-mxc"));
}
