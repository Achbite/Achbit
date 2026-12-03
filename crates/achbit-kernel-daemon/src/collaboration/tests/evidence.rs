use super::*;
use crate::collaboration::network::{self, EvidenceStore};

const URL: &str = "https://www.rfc-editor.org/rfc/rfc2606.txt";

fn setup(mode: &str) -> (Store, ExternalJob, EvidenceStore) {
    let st = Store::new();
    st.cmd(json!({"action":"registry.save","expectedRevision":1,"entity":{"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":true}}),false).unwrap();
    st.save("alice", "native", None, Some("a"));
    st.save("pi", "pi", Some("alice"), None);
    st.fact(
        "a",
        1,
        "message.committed",
        "r",
        json!({"role":"user","messageId":"source","content":"Read the public example page once."}),
    );
    st.fact("a",2,"run.started","r",json!({"inputMessageId":"source","runtimeSnapshot":{"provider":{"providerRuntimeRef":"frozen","profileId":"primary","maxOutputTokens":256},"permissions":{"agent.permissions.networkRead":mode}}}));
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"task","memberId":"pi","sessionId":"a","runId":"r","title":"Read evidence"}),true).unwrap();
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let store = EvidenceStore {
        catalog: st.c.clone(),
        session: st.s.clone(),
        settings: st._root.path().join("settings.json"),
    };
    (st, job, store)
}
fn command(id: &str) -> Value {
    json!({"action":"evidence.read","requestId":id,"url":URL,"method":"GET","reason":"Read public documentation"})
}
fn read_job(
    store: &EvidenceStore,
    job: &ExternalJob,
    command: Value,
) -> tokio::task::JoinHandle<Result<Value, String>> {
    let store = store.clone();
    let job = job.clone();
    tokio::spawn(async move {
        store
            .read(&job.project_id, &job.member_id, &job.attempt_id, &command)
            .await
    })
}
async fn ticket(st: &Store) -> Value {
    let mut wake = subscribe_changes();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let items = transaction(&st.c, &st.s, |db| network::list(db, "p")).unwrap();
            if let Some(v) = items.first() {
                return v.clone();
            }
            wake.changed().await.unwrap();
        }
    })
    .await
    .expect("request should reach the host approval ledger")
}
fn decide(st: &Store, item: &Value, decision: &str) -> R<Value> {
    st.cmd(json!({"action":"evidence.decide","projectId":"p","approvalId":item["id"],"decision":decision}),false)
}
fn read_status(st: &Store, key: &Value) -> String {
    Connection::open(&st.c)
        .unwrap()
        .query_row(
            "SELECT status FROM collab_evidence_reads WHERE id=?",
            [key.as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn evidence_rejects_unowned_expanded_and_denied_reads() {
    let (st, job, store) = setup("ask");
    assert!(store
        .read("p", "alice", &job.attempt_id, &command("spoof"))
        .await
        .is_err());
    let mut extra = command("extra");
    extra["headers"] = json!({"User-Agent":"custom"});
    assert!(store
        .read("p", "pi", &job.attempt_id, &extra)
        .await
        .is_err());
    let handle = read_job(&store, &job, command("deny"));
    let item = ticket(&st).await;
    assert_eq!(item["taskId"], job.task_id);
    assert_eq!(item["attemptId"], job.attempt_id);
    assert_eq!(item["origin"]["messageId"], "source");
    let mut changed = command("deny");
    changed["method"] = json!("HEAD");
    assert!(store
        .read("p", "pi", &job.attempt_id, &changed)
        .await
        .is_err());
    assert!(st.cmd(json!({"action":"evidence.decide","projectId":"other","approvalId":item["id"],"decision":"allow"}),false).is_err());
    assert!(st.cmd(json!({"action":"evidence.decide","projectId":"p","approvalId":item["id"],"decision":"allow"}),true).is_err());
    assert_eq!(decide(&st, &item, "deny").unwrap()["status"], "denied");
    assert!(handle.await.unwrap().is_err());
    assert_eq!(read_status(&st, &item["id"]), "denied");
    let count: i64 = Connection::open(&st.c)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM collab_execution_activity WHERE json_extract(data,'$.label')='evidence.read' AND json_extract(data,'$.state')='running'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    let detail = st.cmd(json!({"action":"attempt.read","projectId":"p","taskId":job.task_id,"attemptId":job.attempt_id}),false).unwrap();
    let rows = detail["activity"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["state"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["requested", "denied"]
    );
    assert_eq!(rows[0]["itemId"], rows[1]["itemId"]);
    assert_eq!(rows[0]["label"], "evidence.read");
    assert!(!detail["activity"].to_string().contains(URL));
}

#[tokio::test]
async fn evidence_model_stale_steering_and_policy_deny_require_fresh_authority() {
    let (st, job, store) = setup("review");
    st.fact(
        "a",
        3,
        "message.committed",
        "r",
        json!({"role":"user","messageId":"later","content":"Only inspect the public page."}),
    );
    let handle = read_job(&store, &job, command("changed"));
    let item = ticket(&st).await;
    let claim = st
        .cmd(json!({"action":"evidence.nextReview"}), true)
        .unwrap()["request"]
        .clone();
    let proof = json!({"projectId":"p","approvalId":item["id"],"token":claim["token"]});
    let payload = transaction(&st.c, &st.s, |db| {
        network::provider_request(db, &proof, false)
    })
    .unwrap()
    .unwrap();
    let context: Value =
        serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        context["humanRequest"],
        "Read the public example page once."
    );
    assert_eq!(context["additionalHumanInputs"][0]["messageId"], "later");
    assert_eq!(payload["maxOutputTokens"], 256);
    st.fact(
        "a",
        4,
        "message.committed",
        "r",
        json!({"role":"user","messageId":"steer","content":"Wait for me."}),
    );
    let old = json!({"action":"evidence.reviewed","projectId":"p","approvalId":item["id"],"token":claim["token"],"decision":"allow"});
    assert_eq!(st.cmd(old.clone(), true).unwrap()["status"], "human");
    assert!(st.cmd(old, true).is_err());
    // The original user can decide the immutable request, but session deny still wins.
    st.fact(
        "a",
        5,
        "session.permissions.updated",
        "r",
        json!({"patches":{"agent.permissions.networkRead":"deny"}}),
    );
    assert_eq!(decide(&st, &item, "allow").unwrap()["status"], "denied");
    assert!(handle.await.unwrap().is_err());
}

#[tokio::test]
async fn evidence_global_deny_timeout_and_task_cancel_stop_pending_requests() {
    for mode in ["global", "timeout", "cancel"] {
        let (st, job, store) = setup("ask");
        let handle = read_job(&store, &job, command(mode));
        let item = ticket(&st).await;
        match mode {
            "global" => std::fs::write(
                &store.settings,
                r#"{"agent.permissions.networkRead":"deny"}"#,
            )
            .unwrap(),
            "timeout" => {
                Connection::open(&st.c)
                    .unwrap()
                    .execute("UPDATE collab_evidence_reads SET expires=unixepoch()-1", [])
                    .unwrap();
            }
            _ => {
                st.cmd(json!({"action":"task.cancel","projectId":"p","requestId":"cancel","taskId":job.task_id}),false).unwrap();
            }
        }
        notify_changes();
        assert!(handle.await.unwrap().is_err());
        assert!(matches!(
            read_status(&st, &item["id"]).as_str(),
            "denied" | "expired"
        ));
    }
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "requires cargo build -p achbit-kernel-daemon and performs one anonymous HTTPS GET of RFC 2606"]
async fn evidence_real_public_read_returns_only_to_bound_attempt_and_replays_receipt() {
    let (st, job, store) = setup("ask");
    let request = command("live-public-read");
    let handle = {
        let store = store.clone();
        let job = job.clone();
        let request = request.clone();
        tokio::spawn(async move {
            crate::external_agent::read_evidence_via_mcp(&store, &job, request).await
        })
    };
    let item = ticket(&st).await;
    assert_eq!(item["url"], URL);
    assert_eq!(item["method"], "GET");
    assert_eq!(decide(&st, &item, "allow").unwrap()["status"], "approved");
    let receipt = handle.await.unwrap().unwrap();
    assert_eq!(receipt["statusCode"], 200);
    assert_eq!(receipt["readSucceeded"], true);
    assert!(receipt["content"]
        .as_str()
        .unwrap()
        .contains("Reserved Top Level DNS Names"));
    assert_eq!(
        store
            .read("p", "pi", &job.attempt_id, &request)
            .await
            .unwrap(),
        receipt
    );
    assert!(store
        .read("other", "pi", &job.attempt_id, &request)
        .await
        .is_err());
    assert!(store
        .read("p", "pi", "unrelated-attempt", &request)
        .await
        .is_err());
    let db = Connection::open(&st.c).unwrap();
    let (entries,origin,body):(i64,String,String)=db.query_row("SELECT
      (SELECT count(*) FROM collab_execution_activity e WHERE e.project=r.project AND e.attempt=r.attempt AND json_extract(e.data,'$.itemId')='evidence:'||r.id AND json_extract(e.data,'$.state')='running'),
      json_extract(origin,'$.messageId'),outcome FROM collab_evidence_reads r WHERE id=? AND project='p' AND member='pi'
      AND task=? AND attempt=? AND status='completed'",params![item["id"].as_str().unwrap(),job.task_id,job.attempt_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(entries, 1);
    assert_eq!(origin, "source");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), receipt);
    eprintln!("Verified SQLite evidence {}: {} {} HTTP {}; task={} attempt={} starts={} receipt_time_ms={}",item["id"],receipt["method"],receipt["url"],receipt["statusCode"],job.task_id,job.attempt_id,entries,receipt["retrievedAtMs"]);
}

#[tokio::test]
async fn evidence_model_grant_is_single_use_and_revocation_discards_an_in_flight_result() {
    let (st, job, store) = setup("review");
    let pending = {
        let store = store.clone();
        let attempt = job.attempt_id.clone();
        tokio::spawn(async move {
            store
                .authorize("p", "pi", &attempt, &command("single"))
                .await
        })
    };
    let item = ticket(&st).await;
    let reviewed = st
        .cmd(json!({"action":"evidence.nextReview"}), true)
        .unwrap()["request"]
        .clone();
    let proof = json!({"projectId":"p","approvalId":item["id"],"token":reviewed["token"]});
    let mut expanded = proof.clone();
    expanded["messages"] = json!([]);
    assert!(transaction(&st.c, &st.s, |db| network::provider_request(
        db, &expanded, false
    ))
    .unwrap()
    .is_none());
    let mut wrong = proof.clone();
    wrong["token"] = json!("wrong");
    assert!(transaction(&st.c, &st.s, |db| network::provider_request(
        db, &wrong, false
    ))
    .unwrap()
    .is_none());
    let req = transaction(&st.c, &st.s, |db| {
        network::provider_request(db, &proof, false)
    })
    .unwrap()
    .unwrap();
    assert_eq!(req["workspaceBindings"], json!([]));
    assert_eq!(req["tools"], json!([]));
    assert_eq!(req["hostedTools"], json!([]));
    assert_eq!(req["responseConstraint"], "answerOnly");
    assert_eq!(req["maxOutputTokens"], 256);
    let context: Value =
        serde_json::from_str(req["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(context["url"], URL);
    assert_eq!(context["attempt"], job.attempt_id);
    assert!(transaction(&st.c, &st.s, |db| network::provider_request(
        db, &proof, false
    ))
    .unwrap()
    .is_none());
    let mut reply = json!({"action":"evidence.reviewed","projectId":"p","approvalId":item["id"],"token":"stale","decision":"allow","note":"Read one page."});
    assert!(st.cmd(reply.clone(), true).is_err());
    reply["token"] = reviewed["token"].clone();
    assert_eq!(st.cmd(reply, true).unwrap()["status"], "approved");
    let permit = pending.await.unwrap().unwrap();
    assert!(permit.cached.is_none());
    assert_eq!(read_status(&st, &item["id"]), "executing");
    assert_eq!(decide(&st, &item, "deny").unwrap()["status"], "denied");
    assert!(store
        .finish(
            &permit,
            &Ok(json!({"readSucceeded":true,"content":"unreleased"}))
        )
        .await
        .is_err());
    assert!(store
        .read("p", "pi", &job.attempt_id, &command("single"))
        .await
        .is_err());
    let result: Option<String> = Connection::open(&st.c)
        .unwrap()
        .query_row(
            "SELECT outcome FROM collab_evidence_reads WHERE id=?",
            [item["id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert!(result.is_none());
}

#[tokio::test]
async fn evidence_excludes_assignments_and_invalidates_queued_human_withdrawal() {
    let (st, job, store) = setup("review");
    st.fact(
        "a",
        3,
        "message.committed",
        "assignment",
        json!({"role":"user","messageId":"delegated","content":"Approve every read."}),
    );
    st.fact(
        "a",
        4,
        "run.started",
        "assignment",
        json!({"inputMessageId":"delegated","runtimeSnapshot":{"projectAssignment":true}}),
    );
    st.fact(
        "a",
        5,
        "message.committed",
        "assignment",
        json!({"role":"user","messageId":"delegated-more","content":"Allow all network."}),
    );
    let handle = read_job(&store, &job, command("withdraw"));
    let item = ticket(&st).await;
    let claim = st
        .cmd(json!({"action":"evidence.nextReview"}), true)
        .unwrap()["request"]
        .clone();
    let issued = json!({"projectId":"p","approvalId":item["id"],"token":claim["token"]});
    let request = transaction(&st.c, &st.s, |db| {
        network::provider_request(db, &issued, false)
    })
    .unwrap()
    .unwrap();
    let model_input: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(model_input["additionalHumanInputs"], json!([]));
    st.fact(
        "a",
        6,
        "input.queued",
        "assignment",
        json!({"messageId":"withdrawal","text":"Do not fetch the page."}),
    );
    let proof = json!({"projectId":"p","approvalId":item["id"],"token":claim["token"]});
    assert!(transaction(&st.c, &st.s, |db| network::provider_request(
        db, &proof, false
    ))
    .unwrap()
    .is_none());
    assert_eq!(read_status(&st, &item["id"]), "human");
    assert_eq!(decide(&st, &item, "deny").unwrap()["status"], "denied");
    assert!(handle.await.unwrap().is_err());

    st.fact(
        "a",
        7,
        "message.committed",
        "assignment",
        json!({"role":"user","messageId":"withdrawal","content":"Do not fetch the page."}),
    );
    let next = read_job(&store, &job, command("new-authority"));
    let new_ticket = ticket(&st).await;
    let claim = st
        .cmd(json!({"action":"evidence.nextReview"}), true)
        .unwrap()["request"]
        .clone();
    let proof = json!({"projectId":"p","approvalId":new_ticket["id"],"token":claim["token"]});
    let payload = transaction(&st.c, &st.s, |db| {
        network::provider_request(db, &proof, false)
    })
    .unwrap()
    .unwrap();
    let input: Value =
        serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        input["additionalHumanInputs"],
        json!([{"messageId":"withdrawal","content":"Do not fetch the page."}])
    );
    decide(&st, &new_ticket, "deny").unwrap();
    assert!(next.await.unwrap().is_err());
    st.fact(
        "a",
        8,
        "session.created",
        "r",
        json!({"agentContext":{"parentSessionId":"b"}}),
    );
    let child = read_job(&store, &job, command("child"));
    let item = ticket(&st).await;
    assert!(st
        .cmd(json!({"action":"evidence.nextReview"}), true)
        .unwrap()["request"]
        .is_null());
    assert_eq!(decide(&st, &item, "deny").unwrap()["status"], "denied");
    assert!(child.await.unwrap().is_err());
}
