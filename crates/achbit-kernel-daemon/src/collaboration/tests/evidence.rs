use super::*;
use crate::collaboration::network::{self, EvidenceStore};

const URL: &str = "https://www.rfc-editor.org/rfc/rfc2606.txt";

fn setup(mode: &str) -> (Store, ExternalJob, EvidenceStore) {
    let st = Store::new();
    st.cmd(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":true}}),false).unwrap();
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
    eprintln!(
        "Verified SQLite evidence {}: {} {} HTTP {}; task={} attempt={} starts={} receipt_time_ms={}",
        item["id"],
        receipt["method"],
        receipt["url"],
        receipt["statusCode"],
        job.task_id,
        job.attempt_id,
        entries,
        receipt["retrievedAtMs"]
    );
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

#[cfg(any(unix, all(windows, feature = "debug-control")))]
#[tokio::test]
async fn file_decisions_reach_only_the_issuing_attempt_and_replay_the_receipt() {
    let st = Store::new();
    st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":true}}),false);
    st.fact(
        "a",
        1,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    st.run_command(
        json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"entity":{"id":"pi","name":"Pi","registrationId":"pi","managerId":"coordinator-a","enabled":true}}),false);
    st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","memberId":"pi","requestId":"dispatch","title":"Review one external write"}),false);
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let store = EvidenceStore {
        catalog: st.c.clone(),
        session: st.s.clone(),
        settings: st._root.path().join("settings.json"),
    };
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("outside.txt");
    #[cfg(unix)]
    std::fs::write(&target, "original").unwrap();
    let before = if cfg!(unix) { Some("original") } else { None };
    for (request, decision, expected) in [
        ("no", "deny", before),
        ("yes", "allow", Some("approved text")),
    ] {
        let command = json!({"action":"file.write","requestId":request,"path":target,"content":"approved text","reason":"Apply the requested change"});
        let writer = store.clone();
        let attempt = job.attempt_id.clone();
        let outgoing = command.clone();
        let handle =
            tokio::spawn(async move { writer.write_file("p", "pi", &attempt, &outgoing).await });
        let item = tokio::time::timeout(Duration::from_secs(8), async {
            let mut wake = subscribe_changes();
            loop {
                let rows = transaction(&st.c, &st.s, |db| {
                    file_approval::pending(db, "p", &work::scoped_task_ids(db, "p", "a")?)
                })
                .unwrap();
                if let Some(row) = rows.into_iter().find(|r| r["requestId"] == request) {
                    break row;
                }
                let _ = tokio::time::timeout(Duration::from_millis(150), wake.changed()).await;
            }
        })
        .await
        .expect("pending scoped proposal");
        assert_eq!(item["preview"], Value::Null);
        let view=st.cmd(json!({"action":"attempt.read","projectId":"p","memberId":"pi","scopeSessionId":"a","taskId":job.task_id,"attemptId":job.attempt_id}),false).unwrap();
        assert!(view["fileApprovals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["approvalId"] == item["approvalId"] && v["preview"] == "approved text"));
        assert_eq!(std::fs::read_to_string(&target).ok().as_deref(), before);
        let mut cmd = json!({"action":"file.decide","requestId":request,"scopeSessionId":"a","projectId":"p","attemptId":job.attempt_id,"memberId":"alice","taskId":job.task_id,"approvalId":item["approvalId"],"decision":decision});
        assert!(st.cmd(cmd.clone(), false).is_err());
        cmd["memberId"] = json!("pi");
        let command_id = format!("user-decision-{request}");
        cmd["requestId"] = json!(command_id);
        let first = st.cmd(cmd.clone(), false).unwrap();
        assert_eq!(st.cmd(cmd, false).unwrap(), first);
        let matches = st.cmd(json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","objectId":command_id,"tag":"file.write"}),false).unwrap();
        let decision_event = matches["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["type"] == "file.write.decided")
            .unwrap();
        assert_eq!(decision_event["payload"]["decisionId"], command_id);
        assert_eq!(decision_event["payload"]["requestId"], request);
        let receipt = handle.await.unwrap();
        if decision == "deny" {
            let receipt = receipt.unwrap();
            assert_eq!(receipt["status"], "denied");
            assert_eq!(receipt["error"], "file_write_denied");
            assert_eq!(receipt["approvalId"], item["approvalId"]);
        } else {
            let receipt = receipt.unwrap();
            assert_eq!(receipt["authority"], "user");
            assert_eq!(receipt["approvalId"], item["approvalId"]);
            assert_eq!(
                store
                    .write_file("p", "pi", &job.attempt_id, &command)
                    .await
                    .unwrap(),
                receipt
            );
        }
        assert_eq!(std::fs::read_to_string(&target).ok().as_deref(), expected);
        let db = Connection::open(&st.c).unwrap();
        let payloads:String=db.query_row("SELECT group_concat(payload) FROM collab_events WHERE attempt=? AND type LIKE 'file.write.%'",[&job.attempt_id],|r|r.get(0)).unwrap();
        assert!(!payloads.contains("approved text"));
        assert_eq!(
            db.query_row(
                "SELECT content IS NULL FROM collab_file_approvals WHERE id=?",
                [item["approvalId"].as_str().unwrap()],
                |r| r.get::<_, bool>(0)
            )
            .unwrap(),
            true
        );
    }
}
#[cfg(any(unix, all(windows, feature = "debug-control")))]
#[tokio::test]
async fn file_review_fences_steering_and_intervening_file_changes() {
    let (st, job, store) = setup("review");
    st.fact(
        "a",
        3,
        "session.permissions.updated",
        "r",
        json!({"patches":{"agent.permissions.external":"review"}}),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new-file");
    let command = json!({"requestId":"w","path":path,"content":"one","reason":"requested"});
    let writer = store.clone();
    let attempt = job.attempt_id.clone();
    let joined =
        tokio::spawn(async move { writer.write_file("p", "pi", &attempt, &command).await });
    let request = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let r = st
                .cmd(json!({"action":"evidence.nextReview"}), true)
                .unwrap();
            if !r["request"].is_null() {
                break r["request"].clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("reviewer received a scoped request");
    let proof = json!({"approvalId":request["id"],"token":request["token"],"projectId":"p"});
    let payload = transaction(&st.c, &st.s, |db| file_approval::review_request(db, &proof))
        .unwrap()
        .unwrap();
    assert!(payload["messages"][1]["content"]
        .as_str()
        .unwrap()
        .contains("new-file"));
    assert!(
        transaction(&st.c, &st.s, |db| file_approval::review_request(db, &proof))
            .unwrap()
            .is_none()
    );
    st.fact(
        "a",
        4,
        "message.committed",
        "r",
        json!({"role":"user","messageId":"reconsider","content":"Please wait"}),
    );
    assert!(
        !transaction(&st.c, &st.s, |db| file_approval::review_active(
            db, &proof, true
        ))
        .unwrap()
    );
    std::fs::write(&path, "somebody else's change").unwrap();
    st.cmd(json!({"action":"file.decide","requestId":"user","scopeSessionId":"a","projectId":"p","attemptId":job.attempt_id,"memberId":"pi","taskId":job.task_id,"approvalId":request["id"],"decision":"allow"}),false).unwrap();
    let receipt = joined.await.unwrap().unwrap();
    assert_eq!(receipt["status"], "failed");
    assert_eq!(receipt["reason"], "file_write_target_changed");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "somebody else's change"
    );
}

#[test]
fn only_a_new_human_request_after_a_cancelled_run_supersedes_its_uncommitted_queue() {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "message.committed",
        "first",
        json!({"messageId":"first","role":"user","content":"Inspect one file"}),
    );
    st.fact(
        "a",
        2,
        "run.started",
        "first",
        json!({"inputMessageId":"first"}),
    );
    st.fact(
        "a",
        3,
        "input.queued",
        "first",
        json!({"messageId":"later","text":"Wait for me."}),
    );
    let ctx = |key: &str| {
        transaction(&st.c, &st.s, |db| {
            network::review_context(db, &json!({"sessionId":"a","messageId":key}))
        })
        .unwrap()
    };
    assert!(ctx("first").is_none());
    st.fact(
        "a",
        4,
        "run.settled",
        "first",
        json!({"outcome":"cancelled"}),
    );
    assert!(ctx("first").is_none());
    st.fact(
        "a",
        5,
        "message.committed",
        "second",
        json!({"messageId":"second","role":"user","content":"Write the approved file."}),
    );
    st.fact(
        "a",
        6,
        "run.started",
        "second",
        json!({"inputMessageId":"second"}),
    );
    assert_eq!(ctx("second").unwrap().0, "Write the approved file.");
}

#[cfg(unix)]
#[tokio::test]
async fn readonly_review_cannot_propose_an_external_mutation() {
    let (st, job, store) = setup("ask");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("reviewer.txt");
    let db = Connection::open(&st.c).unwrap();
    db.execute(
        "UPDATE collab_attempts SET data=json_set(data,'$.dutyReadOnly',json('true')) WHERE id=?",
        [&job.attempt_id],
    )
    .unwrap();
    let result = store
        .write_file(
            "p",
            "pi",
            &job.attempt_id,
            &json!({"requestId":"read-only","path":file,"content":"text","reason":"test"}),
        )
        .await;
    assert!(result.unwrap_err().contains("read_only_duty"));
    assert!(!file.exists());
    assert_eq!(
        db.query_row("SELECT count(*) FROM collab_file_approvals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[cfg(any(unix, all(windows, feature = "debug-control")))]
#[tokio::test]
async fn file_approval_restart_marks_executing_unconfirmed_without_replaying() {
    let (st, job, store) = setup("ask");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("restart-target.txt");
    let command = json!({"action":"file.write","requestId":"restart-file","path":path,
                        "content":"new proposal","reason":"Check recovery"});
    let writer = store.clone();
    let attempt = job.attempt_id.clone();
    let outgoing = command.clone();
    let waiting =
        tokio::spawn(async move { writer.write_file("p", "pi", &attempt, &outgoing).await });
    let id = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            // Persist the already-claimed stage without invoking the publisher:
            // this is the on-disk state a new Host can encounter after stopping.
            let id = transaction(&st.c, &st.s, |db| {
                let rows = file_approval::pending(db, "p", &work::scoped_task_ids(db, "p", "a")?)?;
                if let Some(row) = rows.first() {
                    let approval = file_approval::decide(db, &json!({
                        "projectId": "p", "scopeSessionId": "a", "memberId": "pi",
                        "taskId": job.task_id, "attemptId": job.attempt_id,
                        "approvalId": row["approvalId"], "requestId": "allow-restart-write",
                        "decision": "allow"
                    }), false)?;
                    assert_eq!(approval["state"], "approved");
                    assert_eq!(db.execute(
                        "UPDATE collab_file_approvals SET state='executing' WHERE id=? AND state='approved'",
                        [row["approvalId"].as_str().unwrap()],
                    )?, 1);
                    return Ok(row["approvalId"].as_str().map(str::to_owned));
                }
                Ok(None)
            })
            .unwrap();
            if let Some(id) = id {
                break id;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("approval persisted");
    // A final observation by the old Host must still see the claimed write.
    let observed = transaction(&st.c, &st.s, |db| {
        file_approval::pending(db, "p", &work::scoped_task_ids(db, "p", "a")?)
    })
    .unwrap();
    assert_eq!(observed[0]["state"], "executing");
    assert!(!path.exists());
    recover_external(&st.c, &st.s).unwrap();
    let receipt = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(receipt["approvalId"], id);
    assert_eq!(receipt["status"], "cancelled");
    assert_eq!(receipt["reason"], "write_result_unconfirmed");
    assert!(store
        .write_file("p", "pi", &job.attempt_id, &command)
        .await
        .is_err());
    assert!(!path.exists());
}

#[test]
fn provider_continuation_preserves_review_scope_and_human_corrections() {
    let st = Store::new();
    let origin = json!({"sessionId":"a","messageId":"original"});
    let context = || {
        transaction(&st.c, &st.s, |db| {
            Ok((
                network::input_sequence(db, &origin)?,
                network::review_context(db, &origin)?,
            ))
        })
        .unwrap()
    };
    for (start, key, text) in [
        (1, "original", "Inspect a file"),
        (6, "later", "不要修改文件。 "),
    ] {
        st.fact(
            "a",
            start,
            "input.accepted",
            "",
            json!({"messageId":key,"text":text}),
        );
        st.fact(
            "a",
            start + 1,
            "message.committed",
            "",
            json!({"role":"user","messageId":key,"content":text}),
        );
        st.fact(
            "a",
            start + 2,
            "run.started",
            key,
            json!({"inputMessageId":key}),
        );
        st.fact(
            "a",
            start + 3,
            "run.settled",
            key,
            json!({"outcome":"failed"}),
        );
        let before = context();
        assert_eq!(before.0, start + 1);
        st.fact(
            "a",
            start + 4,
            "run.started",
            &format!("continue-{key}"),
            json!({"inputMessageId":key,"continuation":{"runId":key}}),
        );
        assert_eq!(context(), before);
    }
    assert_eq!(
        context().1.unwrap(),
        (
            "Inspect a file".into(),
            vec![json!({"messageId":"later","content":"不要修改文件。 "})]
        )
    );
}
