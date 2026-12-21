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
           "actualBackend":"windows-mxc","v":1,"commandStarted":"unknown","processReaped":true,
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
    assert!(!matches_cleanup(&cancelled(), "different", "windows-mxc"));
    assert!(!matches_cleanup(&cancelled(), "a", "windows-lpac"));
    for field in [
        "v",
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
