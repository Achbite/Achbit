use super::*;
use tempfile::TempDir;

fn profiles() -> Vec<Value> {
    let mut profiles: Vec<_> = [
        "flash",
        "beta",
        "registered",
        "later",
        "from-template",
        "pinned",
        "updated",
        "complex",
        "alpha",
        "plan-profile",
        "work-profile",
        "review-profile",
        "other",
    ]
    .into_iter()
    .map(|id| json!({"profileId":id}))
    .collect();
    profiles.extend([
        json!({"profileId":"native-flash","model":"deepseek-flash","name":"Flash"}),
        json!({"profileId":"model-a","name":"Shared"}),
        json!({"profileId":"model-b","name":"Shared"}),
    ]);
    profiles
}

fn dispatch(db: &Connection, v: &Value, internal: bool) -> R<Value> {
    dispatch_with_profiles(db, v, internal, Ok(&profiles()))
}

pub(crate) struct Store {
    _root: TempDir,
    pub(crate) c: PathBuf,
    pub(crate) s: PathBuf,
}
impl Store {
    pub(crate) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let c = root.path().join("catalog");
        let s = root.path().join("session");
        let db = Connection::open(&c).unwrap();
        db.execute_batch(include_str!(
            "../../../../contracts/agent-runtime/catalog.sql"
        ))
        .unwrap();
        db.execute_batch("INSERT INTO projects VALUES('p','project','1','1'),('other','other','1','1');
        INSERT INTO workspaces VALUES('w','workspace','/workspace',NULL,'1');INSERT INTO project_workspace_bindings VALUES('p',0,'w');
        INSERT INTO session_catalog VALUES('a','A','p','[]',NULL,'1','1'),('b','B','p','[]',NULL,'1','1'),('c','C','other','[]',NULL,'1','1');").unwrap();
        let j = Connection::open(&s).unwrap();
        j.execute_batch(include_str!(
            "../../../../contracts/agent-runtime/session.sql"
        ))
        .unwrap();
        j.execute_batch("INSERT INTO sessions VALUES('a','A',NULL,'1'),('b','B',NULL,'1');")
            .unwrap();
        Self { _root: root, c, s }
    }
    pub(crate) fn run_command(&self, v: Value, internal: bool) -> Value {
        self.cmd(v, internal).unwrap()
    }
    pub(crate) fn rejected(&self, value: Value) -> bool {
        self.cmd(value, false).is_err()
    }
    fn cmd(&self, v: Value, internal: bool) -> R<Value> {
        transaction(&self.c, &self.s, |db| dispatch(db, &v, internal))
    }
    pub(crate) fn save(
        &self,
        id: &str,
        reg: &str,
        manager: Option<&str>,
        s: Option<&str>,
    ) -> Value {
        self.cmd(json!({"action":"member.save","projectId":"p","expectedRevision":0,"entity":{"id":id,"name":id,"registrationId":reg,"managerId":manager,"sessionId":s,"canDelegate":true,"canBroadcast":true,"subscriptions":["help"],"enabled":true}}),false).unwrap()
    }
    #[cfg(all(windows, feature = "debug-control"))]
    pub(crate) fn command_is_rejected(&self, value: Value) -> bool {
        self.cmd(value, false).is_err()
    }
    pub(crate) fn fact(&self, s: &str, n: i64, kind: &str, run: &str, p: Value) {
        Connection::open(&self.s)
            .unwrap()
            .execute(
                "INSERT INTO session_events VALUES(?,?,?,?,?,NULL,?,'2026-12-02T00:00:00Z')",
                params![s, n, format!("{s}-{n}"), kind, run, p.to_string()],
            )
            .unwrap();
    }
}
mod duty;
mod member_requests;
mod registry;
mod registry_removal_tests;
mod scope_domain;
mod task_materials_tests;

#[test]
fn mail_receipt_survives_reopen_without_polling_and_revocation_rechecks_visibility() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    let mut b = st.save("bob", "native", Some("alice"), Some("b"));
    let send = json!({"projectId":"p","action":"message.send","requestId":"send1","sessionId":"a","to":["bob"],"subscribers":true,"tags":["help"],"text":"sample?"});
    let result = st.cmd(send.clone(), true).unwrap();
    assert_eq!(result["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(st.cmd(send.clone(), true).unwrap(), result);
    let mut collision = send;
    collision["text"] = json!("different");
    assert!(st.cmd(collision, true).is_err());
    let recv = json!({"action":"message.recv","projectId":"p","sessionId":"b"});
    let got = st.cmd(recv.clone(), true).unwrap()["deliveries"][0].clone();
    assert_eq!(got["text"], "sample?");
    assert!(st
        .cmd(
            json!({"action":"message.recv","projectId":"p","sessionId":"c"}),
            true
        )
        .is_err());
    let other = st
        .cmd(
            json!({"action":"message.wait","projectId":"p","sessionId":"b","replyTo":"different"}),
            true,
        )
        .unwrap();
    assert_eq!(other["deliveries"], json!([]));
    b["receiveTypes"] = json!(["approval"]);

    st.cmd(
        json!({"action":"member.save","projectId":"p","expectedRevision":1,"entity":b}),
        false,
    )
    .unwrap();
    assert_eq!(st.cmd(recv, true).unwrap()["deliveries"], json!([]));
    assert!(st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"disallowed","type":"message","text":"outside recipient types","to":["bob"]}),true).is_err());
    assert!(st.cmd(json!({"action":"message.ack","projectId":"p","sessionId":"b","deliveryId":got["deliveryId"]}),true).is_err());
}
#[test]
fn external_claim_is_single_and_retry_pins_a_new_configuration_and_rejects_late_outcome() {
    let st = Store::new();
    let mut reg =
        json!({"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":true,"model":"first"});
    st.cmd(
        json!({"action":"registry.save","expectedRevision":0,"entity":reg}),
        false,
    )
    .unwrap();
    st.save("alice", "native", None, Some("a"));
    st.save("pi", "pi", Some("alice"), None);
    let t=st.cmd(json!({"action":"task.create","projectId":"p","requestId":"q1","memberId":"pi","sessionId":"a","title":"review"}),true).unwrap();
    reg["model"] = json!("next");
    st.cmd(
        json!({"action":"registry.save","expectedRevision":1,"entity":reg}),
        false,
    )
    .unwrap();
    let first = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(first.model, "first");
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    recover_external(&st.c, &st.s).unwrap();
    let project = st
        .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
        .unwrap();
    let user_member = project["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "pi")
        .unwrap();
    st.cmd(json!({"action":"member.save","projectId":"p","adoptRegistration":true,"expectedRevision":user_member["revision"],"entity":user_member}),false).unwrap();
    st.cmd(
        json!({"action":"task.retry","requestId":"q2","projectId":"p","taskId":t["id"]}),
        false,
    )
    .unwrap();
    let second = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_ne!(second.attempt_id, first.attempt_id);
    assert_eq!(second.model, "next");
    let receipts = vec![json!({"itemId":"cmd1","status":"declined"})];
    record_external_commands(&st.c, &st.s, &first, receipts.clone()).unwrap();
    record_external_commands(&st.c, &st.s, &first, receipts.clone()).unwrap();
    assert!(
        record_external_commands(&st.c, &st.s, &first, vec![json!({"itemId":"other"})]).is_err()
    );
    finish_external(&st.c, &st.s, &first, "succeeded", "late").unwrap();
    finish_external(&st.c, &st.s, &second, "succeeded", "current").unwrap();
    let read=st.cmd(json!({"action":"attempt.read","projectId":"p","attemptId":second.attempt_id,"taskId":t["id"]}),false).unwrap();
    assert_eq!(read["attempt"]["result"], "current");
    assert!(read["attempt"].get("commandEvidence").is_none());
    assert_eq!(
        read["task"]["attempts"][0]["commandEvidence"],
        json!(receipts)
    );
    assert_eq!(read["task"]["attempts"][0]["status"], "failed");
    let got = st
        .cmd(
            json!({"action":"message.wait","projectId":"p","sessionId":"a","replyTo":t["id"]}),
            true,
        )
        .unwrap();
    assert_eq!(got["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(got["deliveries"][0]["text"], "current");
    let history = st
        .cmd(
            json!({"action":"message.recv","projectId":"p","sessionId":"a"}),
            true,
        )
        .unwrap();
    assert_eq!(history["deliveries"].as_array().unwrap().len(), 2);
}
#[test]
fn native_worker_recovers_terminal_fact_and_uses_authoritative_result() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    st.save("bob", "native", Some("alice"), Some("b"));
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"1","sessionId":"a","memberId":"bob","title":"investigate"}),true).unwrap();
    let j = st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
    assert_eq!(j["sessionId"], "b");
    assert!(st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].is_null());
    st.cmd(json!({"action":"native.bind","projectId":"p","taskId":j["taskId"],"attemptId":j["attemptId"],"sessionId":"b","runId":j["runId"]}),true).unwrap();
    let run = j["runId"].as_str().unwrap();
    st.fact("b", 1, "run.started", run, json!({"runtimeSnapshot":{}}));
    st.fact(
        "b",
        2,
        "message.committed",
        run,
        json!({"role":"assistant","messageId":"final","content":"the result"}),
    );
    st.fact(
        "b",
        3,
        "run.settled",
        run,
        json!({"outcome":"completed","finalMessageId":"final"}),
    );
    let cmd = json!({"action":"project.snapshot","projectId":"p"});
    let snap = st.cmd(cmd.clone(), false).unwrap();
    assert_eq!(snap["tasks"][0]["attempts"][0]["result"], "the result");
    assert_eq!(snap, st.cmd(cmd, false).unwrap());
    let task = &snap["tasks"][0];
    let attempt = &task["attempts"][0];
    let mut review = json!({"action":"task.review","projectId":"p","taskId":task["id"],"attemptId":attempt["id"],"requestId":"review-1","decision":"accept","decisionId":"stale"});
    assert!(st.cmd(review.clone(), false).is_err());
    review["decisionId"] = attempt["review"]["decisionId"].clone();
    assert!(st.cmd(review.clone(), true).is_err());
    let reviewed = st.cmd(review.clone(), false).unwrap();
    assert_eq!(reviewed["attempts"][0]["review"]["status"], "accepted");
    assert_eq!(st.cmd(review, false).unwrap(), reviewed);

    let recv = st
        .cmd(
            json!({"action":"message.recv","projectId":"p","sessionId":"a"}),
            true,
        )
        .unwrap();
    let mail = &recv["deliveries"][0];
    let ack = json!({"action":"message.ack","projectId":"p","sessionId":"a","deliveryId":mail["deliveryId"]});
    assert_eq!(
        st.cmd(ack.clone(), true).unwrap(),
        st.cmd(ack, true).unwrap()
    );
}
#[test]
fn planner_role_is_frozen_per_active_run_and_event_rule_fires_once() {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "run.started",
        "planner",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let manager = st
        .cmd(
            json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"planner"}),
            true,
        )
        .unwrap();
    st.save("bob", "native", manager["id"].as_str(), Some("b"));
    let mut rule = json!({"id":"watch","name":"read sample","source":"event","eventType":"message.sent","tag":"help","targetId":"bob","enabled":true});
    st.cmd(
        json!({"action":"rule.save","projectId":"p","expectedRevision":0,"entity":rule}),
        false,
    )
    .unwrap();
    rule["name"] = json!("changed");
    assert!(st
        .cmd(
            json!({"action":"rule.save","projectId":"p","expectedRevision":0,"entity":rule}),
            false
        )
        .is_err());
    let mailbox = json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"planner","requestId":"q","to":["bob"],"tags":["help"],"text":"handle"});
    st.cmd(mailbox.clone(), true).unwrap();
    st.cmd(mailbox, true).unwrap();
    let cmd = json!({"action":"project.snapshot","projectId":"p"});
    assert_eq!(
        st.cmd(cmd.clone(), false).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    st.fact(
        "a",
        2,
        "run.settled",
        "planner",
        json!({"outcome":"cancelled"}),
    );
    st.fact(
        "a",
        3,
        "run.started",
        "standard",
        json!({"runtimeSnapshot":{"collaborationRole":"standard"}}),
    );
    let ctx = st
        .cmd(
            json!({"action":"project.context","sessionId":"a","runId":"standard"}),
            true,
        )
        .unwrap();
    assert!(ctx["memberId"].is_null());
    assert!(st
        .cmd(
            json!({"action":"message.recv","projectId":"p","sessionId":"a","runId":"standard"}),
            true
        )
        .is_err());
    assert_eq!(
        st.cmd(cmd, false).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
#[test]
fn external_wait_releases_slot_and_only_matching_mail_resumes_with_frozen_checkpoint() {
    let st = Store::new();
    st.cmd(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":"pi","model":"pinned"}}),false).unwrap();
    st.save("bob", "native", None, Some("b"));
    st.save("pi", "pi", Some("bob"), None);
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"create","memberId":"pi","title":"get the report"}),false).unwrap();
    let first = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let call = |v| external_message(&st.c, &st.s, "p", "pi", &first.attempt_id, v);
    record_external_commands(
        &st.c,
        &st.s,
        &first,
        vec![json!({"itemId":"last","status":"failed"})],
    )
    .unwrap();
    let sent = call(
        json!({"action":"message.send","requestId":"ask","to":["bob"],"text":"send the report"}),
    )
    .unwrap();
    assert_eq!(call(json!({"action":"message.wait","replyTo":sent["messageId"],"checkpoint":"checked cover pages"})).unwrap()["waiting"],true);
    assert!(external_cancelled(&st.c, &first).unwrap());
    finish_external(&st.c, &st.s, &first, "cancelled", "released").unwrap();
    let letter = st.run_command(
        json!({"action":"message.send","projectId":"p","sessionId":"b",
        "requestId":"handoff","to":["pi"],"type":"handoff","text":"Proofread a separate label"}),
        true,
    );
    let separate = claimed_external(&st.c, &st.s)
        .unwrap()
        .expect("a released member can receive a new handoff");
    assert_ne!(separate.task_id, first.task_id);
    assert!(!separate.prompt.contains("checked cover pages"));
    let batch = offer_external_mail(&st.c, &st.s, &separate).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0]["messageId"], letter["messageId"]);
    assert!(batch[0]["replyTo"].is_null());
    resolve_external_mail(
        &st.c,
        &st.s,
        &separate,
        &[batch[0]["deliveryId"].as_str().unwrap().to_owned()],
        ExternalMailReceipt::Accepted,
    )
    .unwrap();
    finish_external(&st.c, &st.s, &separate, "succeeded", "Proofread").unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    let original=st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"b","requestId":"reply","to":["pi"],"replyTo":sent["messageId"],"text":"matching report"}),true).unwrap();
    let resumed = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_ne!(resumed.attempt_id, first.attempt_id);
    assert_eq!(resumed.model, "pinned");
    assert!(resumed.prompt.contains("checked cover pages"));
    assert!(!resumed.prompt.contains("matching report"));
    Connection::open(&st.c).unwrap().execute("INSERT INTO collab_withdrawals(project,delivery,reason) VALUES('p',?,'withdrawn during startup')",
        [original["deliveries"][0]["deliveryId"].as_str().unwrap()]).unwrap();
    assert!(offer_external_mail(&st.c, &st.s, &resumed)
        .unwrap_err()
        .contains("waiting"));
    finish_external(
        &st.c,
        &st.s,
        &resumed,
        "failed",
        "driver exited after parking",
    )
    .unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"b","requestId":"replacement","to":["pi"],
         "replyTo":sent["messageId"],"text":"replacement report"}),true).unwrap();
    let resumed = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let batch = offer_external_mail(&st.c, &st.s, &resumed).unwrap();
    assert!(batch.iter().all(|m| m["text"] != "matching report"));
    assert_eq!(
        batch
            .iter()
            .filter(|m| m["text"] == "replacement report")
            .count(),
        1
    );
    assert!(offer_external_mail(&st.c, &st.s, &resumed)
        .unwrap()
        .is_empty());
    assert!(call(json!({"action":"message.recv"})).is_err());
    let request = json!({"action":"task.cancel","projectId":"p","taskId":resumed.task_id,"requestId":"cancel"});
    let pending = st.cmd(request, false).unwrap();
    assert_eq!(pending["status"], "running");
    assert_eq!(pending["cancelRequested"], true);
    assert!(external_cancelled(&st.c, &resumed).unwrap());
    finish_external(&st.c, &st.s, &resumed, "cancelled", "terminated").unwrap();
    let tasks = st.run_command(json!({"action":"project.snapshot","projectId":"p"}), false);
    let t = tasks["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == first.task_id)
        .unwrap();
    assert_eq!(t["status"], "cancelled");
    assert_eq!(t["attempts"][0]["commandEvidence"][0]["itemId"], "last");
    assert!(t["attempts"][1].get("commandEvidence").is_none());
}
#[test]
fn native_cancel_is_scoped_to_actual_run_and_terminal_state_follows_the_journal() {
    let st = Store::new();
    st.save("bob", "native", None, Some("b"));
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"q","memberId":"bob","title":"review"}),false).unwrap();
    let j = st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
    let run = j["runId"].as_str().unwrap();
    st.cmd(json!({"action":"native.bind","projectId":"p","taskId":j["taskId"],"attemptId":j["attemptId"],"sessionId":"b","runId":run}),true).unwrap();
    st.fact("b", 1, "run.started", run, json!({}));
    let pending = st
        .cmd(
            json!({"action":"task.cancel","projectId":"p","taskId":j["taskId"],"requestId":"stop"}),
            false,
        )
        .unwrap();
    assert_eq!(pending["status"], "running");
    let cmd = st.cmd(json!({"action":"native.next"}), true).unwrap();
    assert_eq!(cmd["cancel"]["sessionId"], "b");
    assert_eq!(cmd["cancel"]["runId"], run);
    assert!(st.cmd(json!({"action":"native.next"}), true).unwrap()["cancel"].is_null());
    st.fact("b", 2, "run.settled", run, json!({"outcome":"cancelled"}));
    let t = st
        .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
        .unwrap()["tasks"][0]
        .clone();
    assert_eq!(t["status"], "cancelled");
    assert!(t["cancelRequested"].is_null());
}

#[test]
fn native_wait_is_authorized_and_the_snapshot_only_lists_unanswered_dependencies() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    st.save("bob", "native", Some("alice"), Some("b"));
    let send=st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"q","text":"document?","to":["bob"]}),true).unwrap();
    let wait = json!({"action":"message.await","projectId":"p","sessionId":"a","runId":"run-a","replyTo":send["messageId"],"requestId":"wait"});
    assert_eq!(st.cmd(wait.clone(), true).unwrap()["ready"], false);
    assert_eq!(st.cmd(wait.clone(), true).unwrap()["ready"], false);
    let mut later_call = wait.clone();
    later_call["requestId"] = json!("wait-after-other-work");
    assert_eq!(st.cmd(later_call.clone(), true).unwrap()["ready"], false);
    let snapshot = json!({"action":"project.snapshot","projectId":"p"});
    assert_eq!(
        st.cmd(snapshot.clone(), false).unwrap()["waiting"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut invalid = wait.clone();
    invalid["replyTo"] = json!("foreign");
    invalid["requestId"] = json!("bad");
    assert!(st.cmd(invalid, true).is_err());
    st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"b","requestId":"r","replyTo":send["messageId"],"to":["alice"],"text":"found it"}),true).unwrap();
    let resolved = st.cmd(snapshot, false).unwrap();
    assert_eq!(resolved["waiting"], json!([]));
    let resumed = resolved["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["type"] == "member.resumed")
        .count();
    assert_eq!(resumed, 1);
    assert_eq!(st.cmd(later_call, true).unwrap()["ready"], true);
    assert_eq!(st.cmd(wait.clone(), true).unwrap()["ready"], true);
    let mut later = wait;
    later["requestId"] = json!("already-answered");
    let ready = st.cmd(later, true).unwrap();
    assert_eq!(ready["ready"], true);
    assert_eq!(ready["delivery"]["text"], "found it");
}
#[test]
fn moving_a_session_revokes_pending_mail_and_reclassification_alone_cannot_restore_authority() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    st.save("bob", "native", Some("alice"), Some("b"));
    st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"q","text":"sensitive","to":["bob"]}),true).unwrap();
    let cat = Connection::open(&st.c).unwrap();
    cat.execute(
        "UPDATE session_catalog SET project_id='other' WHERE session_id='b'",
        [],
    )
    .unwrap();
    cat.execute(
        "UPDATE session_catalog SET project_id='p' WHERE session_id='b'",
        [],
    )
    .unwrap();
    let cmd = json!({"action":"message.recv","projectId":"p","sessionId":"b"});
    assert!(st.cmd(cmd.clone(), true).is_err());
    st.cmd(json!({"action":"member.save","projectId":"p","expectedRevision":2,"entity":{"id":"bob","name":"Bob","sessionId":"b","managerId":"alice","registrationId":"native","enabled":true}}),false).unwrap();
    assert_eq!(st.cmd(cmd, true).unwrap()["deliveries"], json!([]));
}

#[test]
fn template_revision_and_probe_receipt_require_explicit_adoption() {
    let store = Store::new();
    let default = store
        .cmd(json!({"action":"registry.resolve","id":"native"}), false)
        .unwrap();
    transaction(&store.c, &store.s, |db| {
        save_probe(db, &default, &Err("probe unavailable".into()))
    })
    .unwrap();
    let probed = store
        .cmd(json!({"action":"registry.resolve","id":"native"}), false)
        .unwrap();
    assert_eq!(probed["probe"]["status"], "failed");
    assert!(probed["probe"]["verifiedAt"].is_string());
    let mut reg = default.clone();
    reg["model"] = json!("registered");
    let current = store
        .cmd(
            json!({"action":"registry.save","expectedRevision":1,"entity":reg}),
            false,
        )
        .unwrap();
    assert!(current["probe"].is_null());
    assert!(transaction(&store.c, &store.s, |db| save_probe(
        db,
        &default,
        &Ok(json!({"available":true}))
    ))
    .is_err());
    let mut template = json!({"id":"team","name":"Team","members":[
        {"id":"worker","name":"Reviewer","registrationId":"native","model":"from-template","managerId":"manager"},
        {"id":"manager","name":"Lead","registrationId":"native","canDelegate":true}
    ]});
    store
        .cmd(
            json!({"action":"template.save","expectedRevision":0,"entity":template}),
            false,
        )
        .unwrap();
    let install = json!({"action":"template.apply","projectId":"p","templateId":"team","templateRevision":1,"requestId":"apply"});
    let applied = store.cmd(install.clone(), false).unwrap();
    assert_eq!(store.cmd(install, false).unwrap(), applied);
    let mut worker = applied["members"][0].clone();
    assert_eq!(worker["managerId"], applied["members"][1]["id"]);
    let first=store.cmd(json!({"action":"task.create","projectId":"p","requestId":"first","title":"inspect","memberId":worker["id"]}),false).unwrap();
    assert_eq!(first["attempts"][0]["sources"]["model"], "template");
    template["members"][0]["model"] = json!("later");
    store
        .cmd(
            json!({"action":"template.save","expectedRevision":1,"entity":template}),
            false,
        )
        .unwrap();
    let second=store.cmd(json!({"action":"task.create","projectId":"p","requestId":"second","title":"inspect","memberId":worker["id"]}),false).unwrap();
    assert_eq!(
        second["attempts"][0]["registration"]["model"],
        "from-template"
    );
    worker["effort"] = json!("high");
    store.cmd(json!({"action":"member.save","projectId":"p","expectedRevision":worker["revision"],"entity":worker}),false).unwrap();
    let newer=store.cmd(json!({"action":"template.apply","projectId":"p","templateId":"team","templateRevision":2,"requestId":"adopt"}),false).unwrap();
    assert_eq!(newer["members"][0]["id"], worker["id"]);
    let latest=store.cmd(json!({"action":"task.create","projectId":"p","requestId":"third","title":"inspect","memberId":worker["id"]}),false).unwrap();
    let a = &latest["attempts"][0];
    assert_eq!(a["registration"]["model"], "later");
    assert_eq!(a["sources"]["effort"], "member");
    assert_eq!(a["sources"]["templateRevision"], 2);
    let read=store.cmd(json!({"action":"attempt.read","projectId":"p","taskId":first["id"],"attemptId":first["attempts"][0]["id"]}),false).unwrap();
    assert_eq!(read["attempt"]["sources"]["templateRevision"], 1);
}
#[test]
fn scripted_source_rescans_and_missed_schedules_have_durable_occurrence_receipts() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    let rule = json!({
        "id":"issue","name":"Review issue","targetId":"alice","source":"event","eventType":"source.received","tag":"issue","enabled":true
    });
    st.cmd(
        json!({"action":"rule.save","projectId":"p","expectedRevision":0,"entity":rule}),
        false,
    )
    .unwrap();
    let mut incoming = json!({"action":"source.ingest","projectId":"p","requestId":"first","source":"issues","sourceId":"issue-51-created","text":"Issue 51","tags":["issue"]});
    let received = st.cmd(incoming.clone(), false).unwrap();
    incoming["requestId"] = json!("rescan");
    assert_eq!(received, st.cmd(incoming, false).unwrap());
    let clock = json!({"id":"clock","name":"Review inbox","targetId":"alice","source":"timer","intervalSeconds":60,"enabled":true});
    st.cmd(
        json!({"action":"rule.save","projectId":"p","expectedRevision":0,"entity":clock}),
        false,
    )
    .unwrap();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "UPDATE collab_rules SET due=unixepoch()-125 WHERE project='p' AND id='clock'",
            [],
        )
        .unwrap();
    let cmd = json!({"action":"project.snapshot","projectId":"p"});
    let snap = st.cmd(cmd.clone(), false).unwrap();
    assert_eq!(snap["tasks"].as_array().unwrap().len(), 2);
    assert!(snap["tasks"][0]["title"]
        .as_str()
        .unwrap()
        .contains("Issue 51"));
    assert!(snap["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["type"] == "duty.fired" && e["payload"]["intervalsElapsed"] == 3));
    assert_eq!(st.cmd(cmd, false).unwrap()["tasks"], snap["tasks"]);
    assert!(next_duty_delay(&st.c).unwrap().unwrap().as_secs() <= 60);
    assert_eq!(snap["tasks"][0]["attempts"][0]["dutyReadOnly"], true);
    let mut disabled = rule;
    disabled["enabled"] = json!(false);
    st.cmd(
        json!({"action":"rule.save","projectId":"p","expectedRevision":1,"entity":disabled}),
        false,
    )
    .unwrap();
    let job = st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
    assert_eq!(job["dutyReadOnly"], true);
    assert_eq!(job["taskId"], snap["tasks"][1]["id"]);
    let updated = st
        .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
        .unwrap();
    assert_eq!(updated["tasks"][0]["status"], "cancelled");
}

#[test]
fn concurrent_claims_serialize_while_a_wal_session_writer_is_active() {
    let st = Store::new();
    st.cmd(json!({"action":"registry.save","entity":{"id":"pi","name":"Pi","kind":"pi","executable":"pi","enabled":true},"expectedRevision":0}),false).unwrap();
    st.save("pi", "pi", None, None);
    st.cmd(json!({"action":"task.create","projectId":"p","memberId":"pi","requestId":"claim","title":"review"}),false).unwrap();
    let active = Connection::open(&st.s).unwrap();
    active
        .execute_batch(
            "PRAGMA journal_mode=WAL; BEGIN IMMEDIATE; INSERT INTO session_events
        VALUES('a',1,'uncommitted','run.started','live',NULL,'{}','1');",
        )
        .unwrap();
    let barrier = std::sync::Barrier::new(2);
    let jobs = std::thread::scope(|scope| {
        let claim = || {
            barrier.wait();
            claimed_external(&st.c, &st.s).unwrap()
        };
        let a = scope.spawn(claim);
        let b = scope.spawn(claim);
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(jobs.iter().flatten().count(), 1);
    active.execute_batch("ROLLBACK").unwrap();
}

#[test]
fn manual_pairing_is_local_one_use_scoped_and_revocable() {
    let st = Store::new();
    st.cmd(json!({"action":"registry.save","entity":{"id":"pi","name":"Pi","kind":"pi","executable":"pi","launchMode":"manual","enabled":true},"expectedRevision":0}),false).unwrap();
    st.save("pi", "pi", None, None);
    let task=st.cmd(json!({"action":"task.create","projectId":"p","memberId":"pi","title":"Review","requestId":"first"}),false).unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    let issue = json!({"projectId":"p","memberId":"pi","taskId":task["id"],"attemptId":task["attempts"][0]["id"],"action":"pairing.issue"});
    let received = st.cmd(issue.clone(), false).unwrap();
    let mut redeem = issue.clone();
    redeem["action"] = json!("pairing.redeem");
    redeem["code"] = received["code"].clone();
    let call = |v: &Value, token: Option<&str>| {
        transaction(&st.c, &st.s, |db| pairing::command(db, v, token))
    };
    let mut wrong = redeem.clone();
    wrong["memberId"] = json!("other");
    assert!(call(&wrong, None).is_err());
    let token = call(&redeem, None).unwrap();
    assert!(call(&redeem, None).is_err());
    let key = token["memberToken"].as_str();
    assert!(call(&json!({"action":"member.contacts"}), key).is_ok());
    assert!(call(&json!({"action":"registry.list"}), key).is_err());
    assert!(call(&json!({"action":"message.recv","projectId":"other"}), key).is_err());
    let db = Connection::open(&st.c).unwrap();
    let (a, b): (String, String) = db
        .query_row(
            "SELECT code_hash,token_hash FROM collab_pairings",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_ne!(Some(a.as_str()), received["code"].as_str());
    assert_ne!(Some(b.as_str()), key);
    st.cmd(
        json!({"action":"pairing.revoke","projectId":"p","pairingId":received["pairingId"]}),
        false,
    )
    .unwrap();
    assert!(call(&json!({"action":"message.recv"}), key).is_err());
    let t = st
        .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
        .unwrap()["tasks"][0]
        .clone();
    assert_eq!(t["status"], "failed");

    let next = st
        .cmd(
            json!({"action":"task.retry","projectId":"p","taskId":task["id"],"requestId":"retry"}),
            false,
        )
        .unwrap();
    let mut issue = issue;
    issue["attemptId"] = work::current_attempt(&next).unwrap()["id"].clone();
    let expired = st.cmd(issue.clone(), false).unwrap();
    db.execute(
        "UPDATE collab_pairings SET code_expires=0 WHERE id=?",
        [expired["pairingId"].as_str().unwrap()],
    )
    .unwrap();
    redeem["attemptId"] = issue["attemptId"].clone();
    redeem["code"] = expired["code"].clone();
    assert!(call(&redeem, None).is_err());
    let fresh = st.cmd(issue, false).unwrap();
    redeem["code"] = fresh["code"].clone();
    let grant = call(&redeem, None).unwrap();
    let completed = call(
        &json!({"action":"task.finish","outcome":"succeeded","result":"report"}),
        grant["memberToken"].as_str(),
    )
    .unwrap();
    assert_eq!(completed["status"], "succeeded");
}
#[test]
fn custom_stdio_requires_an_explicit_protocol_and_preserves_literal_argv() {
    let st = Store::new();
    let mut entry = json!({"id":"once","kind":"custom","name":"Formatter","executable":std::env::current_exe().unwrap(),"enabled":true,"args":["-x","", "-x","space here"],"timeoutMs":4300});
    assert!(st
        .cmd(
            json!({"action":"registry.save","entity":entry,"expectedRevision":0}),
            false
        )
        .is_err());
    entry["transport"] = json!("oneshot-stdio");
    st.cmd(
        json!({"action":"registry.save","entity":entry,"expectedRevision":0}),
        false,
    )
    .unwrap();
    st.save("once", "once", None, None);
    st.cmd(json!({"action":"task.create","projectId":"p","memberId":"once","title":"one","requestId":"run"}),false).unwrap();
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(job.args, ["-x", "", "-x", "space here"]);
    assert_eq!(job.timeout_ms, 4300);
}

#[test]
fn native_recovery_reattaches_only_unsettled_actors_and_waiters_release_capacity() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    st.save("bob", "native", Some("alice"), Some("b"));
    for m in ["alice", "bob"] {
        st.cmd(json!({"action":"task.create","projectId":"p","memberId":m,"requestId":m,"title":"inspect"}),false).unwrap();
    }
    let next = json!({"action":"native.next","maxConcurrent":1});
    let first = st.cmd(next.clone(), true).unwrap()["job"].clone();
    assert_eq!(first["memberId"], "alice");
    st.cmd(json!({"action":"native.bind","projectId":"p","taskId":first["taskId"],"attemptId":first["attemptId"],"runId":first["runId"],"sessionId":"a"}),true).unwrap();
    st.fact(
        "a",
        1,
        "run.started",
        first["runId"].as_str().unwrap(),
        json!({}),
    );
    assert!(st.cmd(next.clone(), true).unwrap()["job"].is_null());
    let ask=st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"ask","text":"need summary","to":["bob"]}),true).unwrap();
    st.cmd(json!({"action":"message.await","projectId":"p","sessionId":"a","runId":first["runId"],"replyTo":ask["messageId"],"requestId":"wait"}),true).unwrap();
    let second = st.cmd(next, true).unwrap()["job"].clone();
    assert_eq!(second["memberId"], "bob");
    st.cmd(json!({"action":"native.bind","projectId":"p","taskId":second["taskId"],"attemptId":second["attemptId"],"runId":second["runId"],"sessionId":"b"}),true).unwrap();
    st.fact(
        "b",
        1,
        "run.started",
        second["runId"].as_str().unwrap(),
        json!({}),
    );
    let recover = json!({"action":"native.recover"});
    assert_eq!(
        st.cmd(recover.clone(), true).unwrap()["runs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    st.fact(
        "a",
        2,
        "run.settled",
        first["runId"].as_str().unwrap(),
        json!({"outcome":"cancelled"}),
    );
    assert_eq!(
        st.cmd(recover, true).unwrap()["runs"],
        json!([{"sessionId":"b","runId":second["runId"]}])
    );
}

#[test]
fn recovery_preserves_unread_model_questions_without_turning_them_into_answers() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    st.save("bob", "native", Some("alice"), Some("b"));
    let send = |text: &str, kind: &str| {
        st.run_command(
            json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":text,
            "to":["bob"],"type":kind,"text":text}),
            true,
        )
    };
    let receive = |n, message: &Value, sender_awaiting_reply: bool| {
        let delivery = &message["deliveries"][0]["deliveryId"];
        st.run_command(
            json!({"action":"message.ack","projectId":"p","sessionId":"b","deliveryId":delivery}),
            true,
        );
        st.fact(
            "b",
            n,
            "agent.message.received",
            "old",
            if sender_awaiting_reply {
                json!({"deliveryId":delivery,"messageId":message["messageId"],"senderAwaitingReply":true})
            } else {
                json!({"deliveryId":delivery,"messageId":message["messageId"]})
            },
        );
    };
    receive(1, &send("Already handled", "question"), false);
    st.fact(
        "b",
        2,
        "context.composed",
        "old",
        json!({"purpose":"agent","modelView":{"throughSequence":1}}),
    );
    st.fact(
        "b",
        3,
        "agent.control.completed",
        "old",
        json!({"operation":{"action":"projectWait","replyTo":"result-A"},
        "result":{"ready":false,"wait":{"afterSequence":1}}}),
    );
    receive(4, &send("An ordinary update", "update"), false);
    let first = send("Can we connect the editors?", "question");
    receive(5, &first, false);
    receive(6, &send("Peer-reviewed final copy", "终稿交付"), false);
    let pending = || {
        transaction(&st.c,&st.s,|db| {
        let actor = member(db,"p","bob")?;
        let attempt = json!({"recoverySessionId":"b","previousRunId":"old","previousAttemptId":"old-attempt","replyTo":"result-A","checkpoint":"awaiting result"});
        recovery::continuation(db,"p",&attempt,&actor)
    }).unwrap()
    };
    let awaited = send("Ready for your handoff", "update");
    receive(7, &awaited, true);
    let recovered = pending().unwrap();
    assert_eq!(recovered["replyTo"], "result-A");
    assert_eq!(recovered["delivery"]["messageId"], first["messageId"]);
    assert_eq!(recovered["pendingInputs"].as_array().unwrap().len(), 3);
    assert_eq!(
        recovered["pendingInputs"][1]["text"],
        "Peer-reviewed final copy"
    );
    assert_eq!(recovered["pendingInputs"][1]["type"], "终稿交付");
    assert!(recovered["pendingInputs"][1].get("replyWith").is_none());
    assert_eq!(
        recovered["pendingInputs"][2]["replyWith"],
        json!({"replyTo":awaited["messageId"]})
    );
    st.fact(
        "b",
        8,
        "context.composed",
        "old",
        json!({"purpose":"agent","modelView":{"throughSequence":7}}),
    );
    assert!(pending().is_none());
}

#[test]
fn native_recovery_requires_proven_wait_and_release_and_reads_acknowledged_answer() {
    for (confirmed_release, already_read) in [(true, true), (true, false), (false, false)] {
        let st = Store::new();
        st.save("alice", "native", None, Some("a"));
        let mut bob = st.save("bob", "native", Some("alice"), Some("b"));
        let t=st.cmd(json!({"action":"task.create","projectId":"p","sessionId":"a","memberId":"bob","title":"inspect","requestId":"task"}),true).unwrap();
        let next = json!({"action":"native.next"});
        let job = st.cmd(next.clone(), true).unwrap()["job"].clone();
        let run = job["runId"].as_str().unwrap();
        let aid = job["attemptId"].as_str().unwrap();
        st.cmd(json!({"action":"native.bind","projectId":"p","taskId":t["id"],"attemptId":aid,"runId":run,"sessionId":"b"}),true).unwrap();
        st.fact("b", 1, "run.started", run, json!({}));
        let question=st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"b","requestId":"q","to":["alice"],"text":"need code"}),true).unwrap();
        st.cmd(json!({"action":"message.ack","projectId":"p","sessionId":"a","deliveryId":question["deliveries"][0]["deliveryId"]}),true).unwrap();
        let ask = question["messageId"].as_str().unwrap().to_string();
        st.cmd(json!({"action":"message.await","projectId":"p","sessionId":"b","runId":run,"requestId":"call-wait","replyTo":ask}),true).unwrap();
        let park = json!({"action":"native.parkRecovered","sessionId":"b","runId":run,"replyTo":ask,"checkpoint":"Independent checks done."});
        assert!(
            st.cmd(park.clone(), true).is_err(),
            "Host project wait alone cannot authorize handoff"
        );
        assert_eq!(st.cmd(json!({"sessionId":"a","runId":"unbound-planner","replyTo":ask,"checkpoint":"x","action":"native.parkRecovered"}),true).unwrap()["parked"],false);
        st.fact("b",2,"agent.control.completed",run,json!({"operation":{"action":"projectWait","replyTo":ask},"result":{"ready":false,"replyTo":ask,"wait":{"afterSequence":1}}}));
        let journal = Connection::open(&st.s).unwrap();
        journal
            .execute(
                "UPDATE session_events SET call_id='call-wait' WHERE session_id='b' AND sequence=2",
                [],
            )
            .unwrap();
        let receipt = st.cmd(park.clone(), true).unwrap();
        assert_eq!(receipt["attemptId"], aid);
        assert_eq!(st.cmd(park.clone(), true).unwrap(), receipt);
        assert!(st.cmd(park.clone(), false).is_err());
        let mut altered = park.clone();
        altered["checkpoint"] = json!("changed");
        assert!(st.cmd(altered, true).is_err());
        assert!(st.cmd(next.clone(), true).unwrap()["job"].is_null());
        let cancel = format!("recover-wait-{aid}");
        journal
            .execute(
                "INSERT INTO session_commands VALUES('b',?,?,?,2,'now')",
                params![
                    cancel,
                    json!({"type":"run.cancel","runId":run}).to_string(),
                    json!({"status":"accepted"}).to_string()
                ],
            )
            .unwrap();
        st.fact(
            "b",
            3,
            "run.runtime.released",
            run,
            json!({"recoveredAfterRestart":confirmed_release}),
        );
        st.fact("b", 4, "run.settled", run, json!({"outcome":"cancelled"}));
        assert!(st.cmd(next.clone(), true).unwrap()["job"].is_null());
        let snap = st
            .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
            .unwrap();
        let task = &snap["tasks"][0];
        assert_eq!(task["attempts"][0]["status"], "cancelled");
        if !confirmed_release {
            assert_eq!(task["status"], "cancelled");
            assert_eq!(task["attempts"].as_array().unwrap().len(), 1);
            continue;
        }
        assert_eq!(task["status"], "waiting");
        assert_eq!(task["attempts"].as_array().unwrap().len(), 2);
        assert_eq!(task["attempts"][1]["replyTo"], ask);
        assert_eq!(st.cmd(park.clone(), true).unwrap(), receipt);
        st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"other","text":"unrelated","to":["bob"]}),true).unwrap();
        assert!(st.cmd(next.clone(), true).unwrap()["job"].is_null());
        let answer=st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"answer","text":"Atlas-42","to":["bob"],"replyTo":ask}),true).unwrap();
        if already_read {
            st.cmd(json!({"action":"message.ack","projectId":"p","sessionId":"b","deliveryId":answer["deliveries"][0]["deliveryId"]}),true).unwrap();
            bob["receiveTypes"] = json!(["other"]);
            st.cmd(
                json!({"action":"member.save","projectId":"p","entity":bob,"expectedRevision":1}),
                false,
            )
            .unwrap();
            assert!(
                st.cmd(next.clone(), true).unwrap()["job"].is_null(),
                "Revoked history cannot be supplied to a new run"
            );
            bob["receiveTypes"] = json!(["message"]);
            st.cmd(
                json!({"action":"member.save","projectId":"p","entity":bob,"expectedRevision":2}),
                false,
            )
            .unwrap();
        }
        let resumed = st.cmd(next.clone(), true).unwrap()["job"].clone();
        assert_eq!(resumed["taskId"], t["id"]);
        assert_eq!(resumed["sessionId"], "b");
        assert_ne!(resumed["runId"], run);
        assert_ne!(resumed["attemptId"], aid);
        assert_eq!(resumed["attemptId"], task["attempts"][1]["id"]);
        let recovery = &resumed["recovery"];
        assert_eq!(recovery["previousRunId"], run);
        assert_eq!(recovery["previousAttemptId"], aid);
        assert_eq!(recovery["checkpoint"], park["checkpoint"]);
        assert_eq!(recovery["delivery"]["messageId"], answer["messageId"]);
        assert_eq!(recovery["delivery"]["text"], "Atlas-42");
        assert!(st.cmd(next.clone(), true).unwrap()["job"].is_null());
        let delivery = answer["deliveries"][0]["deliveryId"].clone();
        let unread = || {
            st.cmd(
                json!({"action":"message.recv","projectId":"p","sessionId":"b","replyTo":ask}),
                true,
            )
            .unwrap()["deliveries"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(unread(), if already_read { 0 } else { 1 });
        st.cmd(json!({"action":"native.bind","projectId":"p","taskId":t["id"],"attemptId":resumed["attemptId"],"runId":resumed["runId"],"sessionId":"b"}),true).unwrap();
        assert_eq!(
            unread(),
            if already_read { 0 } else { 1 },
            "A lease is not proof of durable session input"
        );
        journal
            .execute(
                "INSERT INTO session_commands VALUES('b',?,?,?,5,'now')",
                params![
                    resumed["attemptId"].as_str(),
                    json!({"type":"message.submit"}).to_string(),
                    json!({"status":"accepted"}).to_string()
                ],
            )
            .unwrap();
        st.fact(
            "b",
            5,
            "run.started",
            resumed["runId"].as_str().unwrap(),
            json!({}),
        );
        assert_eq!(
            unread(),
            0,
            "Do not inject the same text again after it was committed in the continuation input"
        );
        let snap = st
            .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
            .unwrap();
        assert_eq!(
            snap["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["type"] == "message.acknowledged"
                    && e["payload"]["deliveryId"] == delivery)
                .count(),
            1
        );
        let snap = st
            .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
            .unwrap();
        let sent = snap["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "message.sent")
            .collect::<Vec<_>>();
        assert_eq!(
            sent.len(),
            3,
            "No question or terminal notification is replayed"
        );
        assert_eq!(snap["tasks"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn planning_turn_recovers_in_the_same_session_and_role_downgrade_requires_human() {
    for downgraded in [false, true] {
        let st = Store::new();
        let run = "run-atlas-planner";
        st.fact(
            "a",
            1,
            "session.collaboration.updated",
            run,
            json!({"role":"planner"}),
        );
        st.fact(
            "a",
            2,
            "input.accepted",
            run,
            json!({"messageId":"origin","text":"Validate Atlas"}),
        );
        st.fact(
            "a",
            3,
            "run.started",
            run,
            json!({"inputMessageId":"origin","runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        let lead = st
            .cmd(
                json!({"action":"coordinator.bind","sessionId":"a","runId":run,"projectId":"p"}),
                true,
            )
            .unwrap();
        st.save("bob", "native", lead["id"].as_str(), Some("b"));
        let question=st.cmd(json!({"action":"message.send","sessionId":"a","runId":run,"projectId":"p","requestId":"q","text":"What number?","to":["bob"]}),true).unwrap();
        st.cmd(json!({"action":"message.ack","projectId":"p","sessionId":"b","deliveryId":question["deliveries"][0]["deliveryId"]}),true).unwrap();
        let reply = &question["messageId"];
        st.cmd(json!({"action":"message.await","sessionId":"a","runId":run,"requestId":"wait","projectId":"p","replyTo":reply}),true).unwrap();
        let park = json!({"action":"native.parkRecovered","sessionId":"a","runId":run,"checkpoint":"All other files complete","replyTo":reply});
        assert!(st.cmd(park.clone(), true).is_err());
        let snap = || {
            st.cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
                .unwrap()
        };
        assert_eq!(snap()["tasks"], json!([]));
        st.fact("a",4,"agent.control.completed",run,json!({"operation":{"action":"projectWait","replyTo":reply},"result":{"ready":false,"replyTo":reply,"wait":{"afterSequence":3}}}));
        let j = Connection::open(&st.s).unwrap();
        j.execute(
            "UPDATE session_events SET call_id='wait' WHERE session_id='a' AND sequence=4",
            [],
        )
        .unwrap();
        let recovery = st.cmd(park.clone(), true).unwrap();
        assert_eq!(st.cmd(park.clone(), true).unwrap(), recovery);
        assert_eq!(snap()["tasks"][0]["title"], "Validate Atlas");
        let cancel = format!("recover-wait-{}", recovery["attemptId"].as_str().unwrap());
        j.execute(
            "INSERT INTO session_commands VALUES('a',?,?,?,4,'now')",
            params![
                cancel,
                json!({"type":"run.cancel","runId":run}).to_string(),
                json!({"status":"accepted"}).to_string()
            ],
        )
        .unwrap();
        st.fact(
            "a",
            5,
            "run.runtime.released",
            run,
            json!({"recoveredAfterRestart":true}),
        );
        st.fact("a", 6, "run.settled", run, json!({"outcome":"cancelled"}));
        let next = json!({"action":"native.next"});
        assert!(st.cmd(next.clone(), true).unwrap()["job"].is_null());
        if downgraded {
            st.fact(
                "a",
                7,
                "session.collaboration.updated",
                run,
                json!({"role":"standard"}),
            );
        }
        st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"b","requestId":"answer","text":"47","to":[lead["id"]],"replyTo":reply}),true).unwrap();
        let job = st.cmd(next.clone(), true).unwrap()["job"].clone();
        let view = snap();
        let tasks = view["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["attempts"][0]["runId"], run);
        assert_eq!(tasks[0]["plannerSource"]["sessionId"], "a");
        assert_eq!(
            view["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["type"] == "task.created")
                .count(),
            0
        );
        if downgraded {
            assert!(job.is_null());
            assert_eq!(
                tasks[0]["attempts"][1]["supervision"]["reason"],
                "planner_role_changed"
            );
            st.fact(
                "a",
                8,
                "session.collaboration.updated",
                run,
                json!({"role":"planner"}),
            );
            assert!(
                st.cmd(next, true).unwrap()["job"].is_null(),
                "The recorded human decision remains pending"
            );
        } else {
            assert_eq!(job["taskId"], recovery["taskId"]);
            assert_eq!(job["sessionId"], "a");
            assert_eq!(job["recovery"]["planner"], true);
            assert_eq!(job["recovery"]["delivery"]["text"], "47");
        }
    }
}

#[path = "tests/evidence.rs"]
mod evidence_tests;
#[path = "tests/opinion.rs"]
mod opinion_tests;
#[path = "tests/review.rs"]
mod review_tests;
#[path = "tests/supervision.rs"]
mod supervision_tests;

#[path = "tests/model_config.rs"]
mod model_config_tests;

#[path = "tests/inbox_wake.rs"]
mod inbox_wake_tests;

#[test]
fn session_delete_checks_running_drivers_and_fences_new_dispatch_without_cancelling() {
    let st = Store::new();
    st.cmd(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":true}}),false).unwrap();
    st.save("lead", "native", None, Some("a"));
    st.save("worker", "pi", Some("lead"), None);
    let db = Connection::open(&st.c).unwrap();
    let create = |key: &str| {
        st.cmd(json!({"action":"task.create","projectId":"p","requestId":key,"sessionId":"a","memberId":"worker","title":"check"}),true)
    };
    let task = create("first").unwrap();
    let ids = vec!["a".to_owned()];
    let check = || check_session_delete(&db, &ids, &st.s);
    assert!(check().unwrap_err().contains("queued"));
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert!(check().unwrap_err().contains(&job.attempt_id));
    assert!(!external_cancelled(&st.c, &job).unwrap());
    assert!(check_session_delete(&db, &["b".into()], &st.s)
        .unwrap()
        .is_empty());
    st.cmd(
        json!({"action":"task.cancel","projectId":"p","requestId":"stop","taskId":task["id"]}),
        false,
    )
    .unwrap();
    assert!(external_cancelled(&st.c, &job).unwrap());
    assert!(check().is_err());
    finish_external(&st.c, &st.s, &job, "cancelled", "external_agent_cancelled").unwrap();
    assert!(check().unwrap().is_empty());
    db.execute_batch(include_str!(
        "../../../../contracts/agent-runtime/session-family-cleanup.sql"
    ))
    .unwrap();
    db.execute("INSERT INTO session_family_cleanup(session_id,root_session_id,ordinal,attachment_root,output_root) VALUES('a','a',0,'/test/att','/test/out')",[]).unwrap();
    assert!(create("during-delete").is_err());
    assert!(st
        .cmd(
            json!({"action":"task.retry","projectId":"p","requestId":"retry","taskId":task["id"]}),
            false
        )
        .is_err());
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    assert_eq!(
        db.query_row("SELECT count(*) FROM collab_tasks", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn session_delete_releases_waits_and_cursors_but_preserves_project_receipts_and_other_sessions() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    st.save("peer", "native", Some("lead"), Some("b"));
    let send=st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"receipt","to":["peer"],"text":"hold"}),true).unwrap();
    let db = Connection::open(&st.c).unwrap();
    db.execute_batch("INSERT INTO collab_waits VALUES ('p','lead','a','r1','req','m'),('p','lead','a','r1','retry','m'),('p','lead','a','r2','req','n'),('p','peer','b','rp','req','keep');
        INSERT OR REPLACE INTO collab_sources VALUES('p','a',1),('p','b',9);
        DELETE FROM session_catalog WHERE session_id='a';").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM collab_waits WHERE session='a'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM collab_events WHERE type='member.resumed' AND member='lead'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT session FROM collab_sources WHERE session IN ('a','b')",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "b"
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM collab_waits WHERE session='b'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT reason FROM collab_withdrawals WHERE delivery=?",
            [send["deliveries"][0]["deliveryId"].as_str().unwrap()],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "session_deleted"
    );
}

mod activity;

mod team;

#[test]
fn codex_account_source_is_explicit_and_only_available_to_user_management() {
    let st = Store::new();
    for provider in ["codex", "dsh"] {
        let key = format!("{provider}-test");
        let mut entry = json!({"id":key,"kind":provider,"name":provider,"executable":provider});
        let save = |entry: &Value, revision: u64| {
            st.cmd(
                json!({
                    "action":"registry.save","entity":entry,"expectedRevision":revision
                }),
                false,
            )
        };
        assert_eq!(save(&entry, 0).unwrap()["accountProfile"], "managed");
        entry["accountProfile"] = json!("official");
        assert_eq!(save(&entry, 1).unwrap()["accountProfile"], "official");
        entry.as_object_mut().unwrap().remove("accountProfile");
        assert_eq!(save(&entry, 2).unwrap()["accountProfile"], "official");
        entry["accountProfile"] = json!("/untrusted/location");
        assert!(save(&entry, 3).is_err());
        for action in ["status", "login", "cancel", "usage", "logout"] {
            let request = json!({"action": format!("registry.account.{action}"), "id":key});
            assert!(st.cmd(request.clone(), true).is_err());
            assert_eq!(
                st.cmd(request, false).unwrap()["accountProfile"],
                "official"
            );
        }
    }
}

#[test]
fn assignment_guidance_model_and_retirement_follow_one_scoped_appointment() {
    let store = Store::new();
    store.fact(
        "a",
        1,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    store.fact(
        "a",
        2,
        "run.started",
        "plan",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let scoped = json!({"projectId":"p","scopeSessionId":"a"});
    let mut cmd = scoped.clone();
    cmd["action"] = json!("team.activate");
    let coordinator = store.cmd(cmd, false).unwrap();
    for (name, contact) in [("design", ""), ("worker", "design")] {
        let m = json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
            "entity":{"id":name,"name":name,"registrationId":"native","model":"complex","managerId":coordinator["id"],"contacts":if contact.is_empty(){vec![]}else{vec![contact]}}});
        store.cmd(m, false).unwrap();
    }
    let m=store.cmd(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":1,"rememberAsDefault":false,
        "entity":{"id":"design","name":"design","registrationId":"native","managerId":coordinator["id"],"contacts":["worker"]}}),false).unwrap();
    assert_eq!(m["revision"], 2);
    let mut create = json!({"action":"task.create","projectId":"p","scopeSessionId":"a","memberId":"worker","title":"check","requestId":"first","model":"flash",
        "consult":[{"member":"design","topic":"wire format"}]});
    let first = store.cmd(create.clone(), false).unwrap();
    let attempt = &first["attempts"][0];
    assert_eq!(attempt["registration"]["model"], "flash");
    assert_eq!(attempt["sources"]["model"], "attempt");
    assert_eq!(first["contactGuide"]["contacts"][0]["memberId"], "design");
    assert_eq!(
        first["contactGuide"]["escalateTo"]["memberId"],
        coordinator["id"]
    );
    assert!(work::assignment(&first, attempt)
        .unwrap()
        .contains("wire format"));
    assert_eq!(store.cmd(create.clone(), false).unwrap()["id"], first["id"]);
    create["requestId"] = json!("second");
    create.as_object_mut().unwrap().remove("model");
    let second = store.cmd(create.clone(), false).unwrap();
    assert_eq!(second["attempts"][0]["registration"]["model"], "complex");
    let mut retire = json!({"action":"member.retire","projectId":"p","scopeSessionId":"a","memberId":"worker","expectedRevision":1,"requestId":"retire1","policy":"whenIdle"});
    let blocked = store.cmd(retire.clone(), false).unwrap();
    assert_eq!(blocked["state"], "blocked");
    assert_eq!(blocked["affectedAttempts"].as_array().unwrap().len(), 2);
    retire["requestId"] = json!("retire2");
    retire["policy"] = json!("afterCurrent");
    let draining = store.cmd(retire.clone(), false).unwrap();
    assert_eq!(draining["state"], "draining");
    create["requestId"] = json!("closed");
    assert!(store.cmd(create, false).is_err());
    retire["requestId"] = json!("retire3");
    retire["policy"] = json!("stop");
    retire["expectedRevision"] = draining["revision"].clone();
    let done = store.cmd(retire.clone(), false).unwrap();
    assert_eq!(done["state"], "retired");
    assert_eq!(store.cmd(retire, false).unwrap(), done);
    let history=store.cmd(json!({"action":"member.history","projectId":"p","scopeSessionId":"a","memberId":"worker"}),false).unwrap();
    assert_eq!(history["tasks"].as_array().unwrap().len(), 2);
    let view = store
        .cmd(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
            false,
        )
        .unwrap();
    assert_eq!(view["retiredMembers"][0]["id"], "worker");
    assert!(!view["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == "worker"));
}

#[test]
fn custom_executor_declares_argv_slots_and_coordinator_uses_explicit_authority() {
    let store = Store::new();
    store.fact(
        "a",
        1,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    store.fact(
        "a",
        2,
        "run.started",
        "plan",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    store
        .cmd(
            json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
            false,
        )
        .unwrap();
    let create = json!({"action":"member.createForSession","projectId":"p","sessionId":"a","runId":"plan","name":"reader","registrationId":"native","requestId":"new"});
    assert!(store.cmd(create.clone(), true).is_err());
    store.cmd(json!({"action":"team.setCustomizationPolicy","projectId":"p","scopeSessionId":"a","requestId":"enable","enabled":true}),false).unwrap();
    let m = store.cmd(create.clone(), true).unwrap();
    assert_eq!(store.cmd(create, true).unwrap()["id"], m["id"]);
    let executor = json!({"name":"Local reader","kind":"custom","transport":"oneshot-stdio","executable":std::env::current_exe().unwrap(),"args":[]});
    let custom=store.cmd(json!({"action":"member.createForSession","projectId":"p","sessionId":"a","runId":"plan","name":"private","requestId":"private","executor":executor}),true).unwrap();
    assert!(custom["registrationDefaults"].get("executable").is_none());
    assert_eq!(custom["registrationDefaults"]["kind"], "custom");
    let key = id(&custom, "registrationId").unwrap();
    let writer = store.cmd(json!({"action":"member.createForSession","projectId":"p","sessionId":"a","runId":"plan",
        "name":"writer","registrationId":"native","requestId":"writer","contacts":["reader",m["id"]]}),true).unwrap();
    let inspect = || {
        store
            .cmd(
                json!({"action":"project.context","sessionId":"a","runId":"plan"}),
                true,
            )
            .unwrap()
    };
    let find = |context: &Value, name: &str| {
        context["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == name)
            .unwrap()
            .clone()
    };
    let team = inspect();
    let executors = team["availableExecutors"].as_array().unwrap();
    let limited = executors
        .iter()
        .find(|r| r["registrationId"] == key)
        .unwrap();
    assert_eq!(limited["adapter"]["protocol"], "oneshot-stdio");
    assert_eq!(
        limited["adapter"]["capabilities"]["inTurnRequests"],
        json!([])
    );
    assert_eq!(limited["adapter"]["capabilities"]["steer"], false);
    assert!(executors
        .iter()
        .find(|r| r["kind"] == "native")
        .unwrap()
        .get("adapter")
        .is_none());
    assert_eq!(writer["contacts"], json!([m["id"]]));
    assert!(entities::may_send(
        &find(&team, "reader"),
        &writer,
        "handoff"
    ));
    assert!(!entities::may_send(
        &find(&team, "private"),
        &writer,
        "handoff"
    ));
    let connect = json!({"action":"member.connectForSession","projectId":"p","sessionId":"a","runId":"plan",
        "requestId":"join","member":"writer","peer":custom["id"]});
    let receipt = store.cmd(connect.clone(), true).unwrap();
    assert_eq!(
        receipt,
        json!({"memberId":writer["id"],"peerId":custom["id"]})
    );
    assert_eq!(store.cmd(connect.clone(), true).unwrap(), receipt);
    let team = inspect();
    assert!(entities::may_send(
        &find(&team, "private"),
        &find(&team, "writer"),
        "handoff"
    ));
    assert!(entities::may_send(
        &find(&team, "writer"),
        &find(&team, "private"),
        "handoff"
    ));
    let owner = id(&team, "memberId").unwrap();
    store
        .cmd(
            json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,
        "entity":{"id":"fixed","name":"fixed","registrationId":"native","managerId":owner}}),
            false,
        )
        .unwrap();
    let mut invalid = connect.clone();
    invalid["requestId"] = json!("fixed-link");
    invalid["peer"] = json!("fixed");
    assert!(store.cmd(invalid, true).is_err());
    assert!(find(&inspect(), "fixed")["contacts"]
        .as_array()
        .unwrap()
        .is_empty());
    store
        .cmd(
            json!({"action":"team.setCustomizationPolicy","projectId":"p","scopeSessionId":"a",
        "requestId":"disable","enabled":false}),
            false,
        )
        .unwrap();
    let mut revoked = connect;
    revoked["requestId"] = json!("revoked");
    assert!(store.cmd(revoked, true).is_err());
    let registry = store.cmd(json!({"action":"registry.list"}), false).unwrap();
    assert!(!registry["registrations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == key));
    assert!(store.cmd(json!({"action":"template.save","expectedRevision":0,"entity":{"id":"cannot-export","name":"private","members":[{"id":"role","name":"reader","registrationId":key}]}}),false).is_err());
    let saved=store.cmd(json!({"action":"template.save","expectedRevision":0,"entity":{"id":"demo","name":"sample","members":[{"id":"role","name":"reader","registrationId":"native"}]}}),false).unwrap();
    let delete = json!({"action":"template.delete","templateId":"demo","expectedRevision":saved["revision"],"requestId":"del"});
    assert_eq!(
        store.cmd(delete.clone(), false).unwrap(),
        store.cmd(delete, false).unwrap()
    );
    transaction(&store.c, &store.s, |db| {
        team_delete::purge(db, &["a".to_owned()]).map_err(Failure)?;
        assert!(registration(db, key).is_err());
        Ok(())
    })
    .unwrap();
    let manifest = json!({"kind":"custom","args":["--model={model}","--flag"],"model":"x y"});
    assert_eq!(
        appointment::custom_args(&manifest).unwrap(),
        vec!["--model=x y", "--flag"]
    );
    assert!(!appointment::accepts(&manifest, "effort"));
}

#[path = "tests/request_versions.rs"]
mod request_versions;
