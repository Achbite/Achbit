use super::*;
use crate::collaboration::{self, tests::Store};
use rusqlite::{params, Connection};
use tokio::io::{duplex, split, AsyncRead, AsyncWrite};

fn setup(kind: &str) -> Store {
    let st = Store::new();
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,"entity":{
        "id":kind,"kind":kind,"name":kind,"enabled":true,"executable":kind}}),
        false,
    );
    let mut sender = st.save("sender", "native", None, Some("a"));
    sender["name"] = json!("Coordinator");
    st.run_command(
        json!({"action":"member.save","projectId":"p","expectedRevision":1,"entity":sender}),
        false,
    );
    st.save("worker", kind, Some("sender"), None);
    st
}

fn mail(st: &Store, kind: &str, body: &str) -> String {
    let receipt = st.run_command(
        json!({"projectId":"p","action":"message.send","requestId":body,
        "sessionId":"a","to":["worker"],"tags":["evidence"],"type":kind,"text":body}),
        true,
    );
    receipt["deliveries"][0]["deliveryId"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn state(st: &Store, delivery: &str) -> (String, bool) {
    Connection::open(&st.c).unwrap().query_row(
        "SELECT i.state,d.ack FROM collab_external_inputs i JOIN collab_deliveries d ON d.project=i.project AND d.id=i.delivery WHERE i.project='p' AND i.delivery=?",
        [delivery], |row| Ok((row.get(0)?,row.get(1)?))).unwrap()
}

async fn next(reader: &mut BufReader<impl AsyncRead + Unpin>) -> Value {
    let raw = tokio::time::timeout(Duration::from_secs(8), next_frame(reader))
        .await
        .expect("missing vendor request")
        .unwrap()
        .unwrap();
    serde_json::from_slice(&raw).unwrap()
}

async fn send(out: &mut (impl AsyncWrite + Unpin), frame: Value) {
    out.write_all(format!("{frame}\n").as_bytes())
        .await
        .unwrap();
    out.flush().await.unwrap();
}

async fn finish(kind: Kind, out: &mut (impl AsyncWrite + Unpin), id: &Value, text: &str) {
    match kind {
        Kind::Pi => {
            send(out,json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":text}],"stopReason":"stop"}})).await;
            send(out, json!({"type":"agent_settled","aborted":false})).await;
        }
        Kind::Dsh => {
            send(out,json!({"method":"session/update","params":{"sessionId":"thread","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}})).await;
            send(out, json!({"id":id,"result":{"stopReason":"end_turn"}})).await;
        }
        Kind::Codex => {
            send(out,json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"type":"agentMessage","text":text}}})).await;
            // A separate async notification has the same phase as a final assistant answer.
            send(out,json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"id":"notice","type":"agentMessage","phase":"final_answer","delivery":"async","text":"An update","questions":[{"title":"Choose","options":["Day","Night"]}]}}})).await;
            send(out,json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":"completed"}}})).await;
        }
        Kind::Custom => unreachable!(),
    }
}

async fn vendor_exchange(kind: Kind, name: &str, first_kind: &str, first_result: &str) {
    let st = setup(name);
    let first = mail(&st, first_kind, "first idle delivery");
    let second = mail(&st, first_kind, "second idle delivery");
    let job = collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .unwrap();
    assert!(collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .is_none());
    assert_eq!(state(&st, &first), ("scheduled".into(), false));
    let (driver, vendor) = duplex(65536);
    let (read, write) = split(driver);
    let (vread, mut out) = split(vendor);
    let mut req = BufReader::new(vread);
    let mut wire = Wire::new(kind, BufReader::new(read), write);
    let tmp = st.c.parent().unwrap();
    wire.inbox = Some(inbox::Inbox::new(&Run {
        job: &job,
        home: tmp.to_owned(),
        catalog: &st.c,
        session: &st.s,
        settings: tmp,
        cancel: watch::channel(false).1,
    }));
    let vendor = async {
        if kind != Kind::Pi {
            let start = next(&mut req).await;
            let (method, reply) = if kind == Kind::Codex {
                ("thread/start", json!({"thread":{"id":"thread"}}))
            } else {
                ("session/new", json!({"sessionId":"thread"}))
            };
            assert_eq!(start["method"], method);
            send(&mut out, json!({"id":start["id"],"result":reply})).await;
        }
        let start = next(&mut req).await;
        let content = match kind {
            Kind::Pi => &start["message"],
            Kind::Codex => &start["params"]["input"][0]["text"],
            _ => &start["params"]["prompt"][0]["text"],
        };
        let input = content.as_str().unwrap();
        let messages: Vec<Value> = serde_json::from_str(input.lines().last().unwrap()).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages,
            vec![
                json!({"type":first_kind,"text":"first idle delivery"}),
                json!({"type":first_kind,"text":"second idle delivery"})
            ]
        );
        assert!(
            !input.contains("Coordinator") && !input.contains(&first) && !input.contains(&second)
        );
        assert_eq!(state(&st, &first), ("offered".into(), false));
        let manual = collaboration::external_message(
            &st.c,
            &st.s,
            "p",
            "worker",
            &job.attempt_id,
            json!({"action":"message.recv"}),
        )
        .unwrap();
        assert!(manual["deliveries"].as_array().unwrap().is_empty());
        let late = mail(&st, "note", "while working");
        assert!(collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .is_none());
        if kind == Kind::Pi {
            send(&mut out,json!({"type":"response","command":"prompt","id":start["id"],"success":true,"data":{"disposition":"started"}})).await;
        } else if kind == Kind::Codex {
            send(
                &mut out,
                json!({"id":start["id"],"result":{"turn":{"id":"turn"}}}),
            )
            .await;
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(80), req.fill_buf())
                .await
                .is_err(),
            "ordinary mail must not be written during a live vendor turn"
        );
        finish(kind, &mut out, &start["id"], first_result).await;
        let next_turn = next(&mut req).await;
        assert_eq!(state(&st, &late), ("offered".into(), false));
        assert_eq!(state(&st, &first), ("accepted".into(), true));
        let input = match kind {
            Kind::Pi => {
                assert_eq!(next_turn["type"], "prompt");
                send(&mut out,json!({"type":"response","command":"prompt","id":next_turn["id"],"success":true,"data":{"disposition":"started"}})).await;
                &next_turn["message"]
            }
            Kind::Codex => {
                assert_eq!(next_turn["method"], "turn/start");
                assert!(next_turn["params"].get("expectedTurnId").is_none());
                assert_eq!(next_turn["params"]["threadId"], "thread");
                send(
                    &mut out,
                    json!({"id":next_turn["id"],"result":{"turn":{"id":"next-turn"}}}),
                )
                .await;
                &next_turn["params"]["input"][0]["text"]
            }
            Kind::Dsh => {
                assert_eq!(next_turn["method"], "session/prompt");
                assert_eq!(next_turn["params"]["sessionId"], "thread");
                &next_turn["params"]["prompt"][0]["text"]
            }
            _ => unreachable!(),
        };
        assert!(input.as_str().unwrap().contains("while working"));
        assert!(!input.as_str().unwrap().contains(&late));
        if kind == Kind::Codex {
            // A late frame from the first turn must not settle the second.
            finish(kind, &mut out, &start["id"], "stale").await;
            send(&mut out,json!({"method":"item/completed","params":{"threadId":"thread","turnId":"next-turn","item":{"type":"agentMessage","text":"receipt only"}}})).await;
            send(&mut out,json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"next-turn","status":"completed"}}})).await;
        } else {
            finish(kind, &mut out, &next_turn["id"], "receipt only").await;
        }
        late
    };
    let (result, late) = tokio::join!(wire.execute(tmp, tmp, tmp, &job.prompt, "", ""), vendor);
    let result = result.unwrap();
    assert_eq!(result, first_result);
    assert_eq!(state(&st, &late), ("accepted".into(), true));
    collaboration::finish_external(&st.c, &st.s, &job, "succeeded", &result).unwrap();
    assert!(collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .is_none());
    let db = Connection::open(&st.c).unwrap();
    let stats:(i64,i64)=db.query_row("SELECT (SELECT COUNT(*) FROM collab_tasks),(SELECT COUNT(*) FROM collab_events WHERE type='message.external.accepted' AND attempt=?)",params![job.attempt_id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(stats, (1, 3));
}

#[tokio::test]
async fn managed_pi_delivers_busy_mail_only_after_settlement() {
    vendor_exchange(Kind::Pi, "pi", "note", "original delivery").await;
}
#[tokio::test]
async fn managed_codex_starts_a_followup_in_the_same_thread_after_completion() {
    vendor_exchange(Kind::Codex, "codex", "note", "original delivery").await;
}
#[tokio::test]
async fn managed_acp_handles_busy_mail_at_a_turn_boundary_and_preserves_delivery() {
    vendor_exchange(Kind::Dsh, "dsh", "note", "original delivery").await;
}

#[tokio::test]
async fn a_successful_notice_only_turn_preserves_its_receipt_across_vendor_drivers() {
    for (kind, name) in [(Kind::Codex, "codex"), (Kind::Dsh, "dsh"), (Kind::Pi, "pi")] {
        vendor_exchange(kind, name, "notice", "").await;
    }
}

#[tokio::test]
async fn activity_is_replayable_before_provider_returns_and_is_scoped_to_its_attempt() {
    for (kind, name) in [(Kind::Pi, "pi"), (Kind::Dsh, "dsh"), (Kind::Codex, "codex")] {
        let st = setup(name);
        let task=st.run_command(json!({"action":"task.create","projectId":"p","memberId":"worker","title":"work","requestId":"start"}),false);
        let job = collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .unwrap();
        let request = json!({"action":"attempt.read","projectId":"p","taskId":task["id"],"attemptId":job.attempt_id});
        let (driver, vendor) = duplex(8192);
        let (read, write) = split(driver);
        let (rx, mut out) = split(vendor);
        let mut req = BufReader::new(rx);
        let mut wire = Wire::new(kind, BufReader::new(read), write);
        let tmp = st.c.parent().unwrap();
        wire.inbox = Some(inbox::Inbox::new(&Run {
            job: &job,
            home: tmp.into(),
            catalog: &st.c,
            session: &st.s,
            settings: tmp,
            cancel: watch::channel(false).1,
        }));
        let vendor = async {
            if kind != Kind::Pi {
                let start = next(&mut req).await;
                let reply = if kind == Kind::Codex {
                    json!({"thread":{"id":"thread"}})
                } else {
                    json!({"sessionId":"thread"})
                };
                send(&mut out, json!({"id":start["id"],"result":reply})).await;
            }
            let prompt = next(&mut req).await;
            // Tool events can race the initial prompt/turn acknowledgement.
            match kind {
                Kind::Pi=>{
                    send(&mut out,json!({"type":"tool_execution_start","toolCallId":"tool1","toolName":"read","args":{"x":"private"}})).await;
                    send(&mut out,json!({"type":"response","command":"prompt","id":prompt["id"],"success":true,"data":{"disposition":"started"}})).await;
                }
                Kind::Dsh=>send(&mut out,json!({"method":"session/update","params":{"sessionId":"thread","update":{
                    "sessionUpdate":"tool_call","toolCallId":"tool1","title":"read","status":"in_progress","rawInput":{"x":"private"}}}})).await,
                Kind::Codex=>{
                    send(&mut out,json!({"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"id":"tool1","type":"commandExecution","command":"private"}}})).await;
                    send(&mut out,json!({"id":prompt["id"],"result":{"turn":{"id":"turn"}}})).await;
                }
                _=>unreachable!(),
            }
            let mut changes = collaboration::subscribe_changes();
            let live = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let page = st.run_command(request.clone(), false);
                    if !page["activity"].as_array().unwrap().is_empty() {
                        break page;
                    }
                    changes.changed().await.unwrap();
                }
            })
            .await
            .expect("activity must be visible before result");
            assert_eq!(live["attempt"]["status"], "running");
            assert_eq!(live["activity"][0]["state"], "running");
            assert_eq!(live["activity"][0]["itemId"], "tool1");
            assert!(!live["activity"].to_string().contains("private"));
            finish(kind, &mut out, &prompt["id"], "final answer").await;
        };
        let (result, ()) = tokio::join!(wire.execute(tmp, tmp, tmp, "work", "", ""), vendor);
        assert_eq!(result.unwrap(), "final answer");
        let batch = (0..105)
            .map(
                |idx| json!({"kind":"message","state":"completed","text":format!("message-{idx}")}),
            )
            .collect();
        collaboration::activity::record_external(&st.c, &st.s, &job, batch).unwrap();
        collaboration::finish_external(&st.c, &st.s, &job, "succeeded", "final answer").unwrap();
        let history = st.run_command(request.clone(), false);
        assert_eq!(history["activity"].as_array().unwrap().len(), 100);
        assert_eq!(history["activity"][0]["text"], "message-5");
        let mut previous = request.clone();
        previous["beforeActivitySequence"] = history["nextBeforeActivitySequence"].clone();
        let older = st.run_command(previous, false);
        assert!(older["nextBeforeActivitySequence"].is_null());
        assert_eq!(older["activity"][0]["itemId"], "tool1");
        assert_eq!(
            older["activity"].as_array().unwrap().last().unwrap()["text"],
            "message-4"
        );
        assert!(
            collaboration::activity::record_external(&st.c, &st.s, &job, vec![json!({})]).is_err()
        );
        let bus = st.run_command(
            json!({"action":"events.read","projectId":"p","afterSequence":0}),
            false,
        );
        assert!(!bus["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["type"] == "attempt.activity" && e["attemptId"] == job.attempt_id));
        assert!(!bus["events"].to_string().contains("message-104"));
    }
}

#[tokio::test]
async fn interrupted_owned_acp_keeps_public_output_without_confirming_delivery() {
    let st = Store::new();
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"dsh","kind":"dsh","name":"DSH","enabled":true,"executable":"dsh"}}),
        false,
    );
    st.fact(
        "a",
        1,
        "run.started",
        "active",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(
        json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"active"}),
        true,
    );
    st.save("worker", "dsh", Some("coordinator-a"), None);
    let delivery = st.run_command(
        json!({"action":"message.send","projectId":"p","sessionId":"a",
            "runId":"active","requestId":"incomplete-1","to":["worker"],"text":"fixture"}),
        true,
    )["deliveries"][0]["deliveryId"]
        .as_str()
        .unwrap()
        .to_owned();
    let job = collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .unwrap();
    assert_eq!(job.owner_session.as_deref(), Some("a"));
    let unconfirmed = "# Visible partial\n\n".to_owned() + &"table data ".repeat(85);
    let (driver, vendor) = duplex(65536);
    let (read, write) = split(driver);
    let (vread, mut out) = split(vendor);
    let mut req = BufReader::new(vread);
    let mut wire = Wire::new(Kind::Dsh, BufReader::new(read), write);
    let tmp = st.c.parent().unwrap();
    wire.inbox = Some(inbox::Inbox::new(&Run {
        job: &job,
        home: tmp.to_owned(),
        catalog: &st.c,
        session: &st.s,
        settings: tmp,
        cancel: watch::channel(false).1,
    }));
    let fixture = async {
        let first = next(&mut req).await;
        assert_eq!(first["method"], "session/new");
        send(
            &mut out,
            json!({"id":first["id"],"result":{"sessionId":"thread"}}),
        )
        .await;
        let second = next(&mut req).await;
        assert_eq!(second["method"], "session/prompt");
        for (owner, kind, text) in [
            ("another", "agent_message_chunk", "foreign content"),
            ("thread", "agent_thought_chunk", "private reasoning"),
            ("thread", "agent_message_chunk", unconfirmed.as_str()),
        ] {
            send(
                &mut out,
                json!({"method":"session/update","params":{"sessionId":owner,"update":{
                "sessionUpdate":kind,"content":{"type":"text","text":text}}}}),
            )
            .await;
        }
        out.shutdown().await.unwrap();
    };
    let (result, _) = tokio::join!(wire.execute(tmp, tmp, tmp, "", "", ""), fixture);
    assert_eq!(result.unwrap_err(), "external_agent_unexpected_eof");
    assert_eq!(state(&st, &delivery), ("offered".into(), false));
    wire.preserve_incomplete_output().await.unwrap();
    wire.preserve_incomplete_output().await.unwrap();
    collaboration::finish_external(
        &st.c,
        &st.s,
        &job,
        "failed",
        "external_agent_unexpected_eof",
    )
    .unwrap();
    assert_eq!(state(&st, &delivery), ("uncertain".into(), false));
    let view = st.run_command(
        json!({"action":"attempt.read","projectId":"p","scopeSessionId":"a",
        "memberId":"worker","taskId":job.task_id,"attemptId":job.attempt_id}),
        false,
    );
    let activity = view["activity"].as_array().unwrap();
    let partial = activity
        .iter()
        .filter(|row| row["source"] == "achbit.incompleteAcpOutput")
        .collect::<Vec<_>>();
    assert_eq!(partial.len(), 1);
    assert_eq!(partial[0]["text"], unconfirmed);
    assert_eq!(partial[0]["state"], "failed");
    assert!(partial[0].get("phase").is_none());
    assert!(
        !view.to_string().contains("foreign content")
            && !view.to_string().contains("private reasoning")
    );
}

pub(super) fn codex_member(program: &std::path::Path) -> (Store, collaboration::ExternalJob) {
    let st = Store::new();
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,"entity":{
        "id":"codex","kind":"codex","name":"Codex","enabled":true,"executable":program}}),
        false,
    );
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
    st.save("worker", "codex", Some("coordinator-a"), None);
    st.run_command(
        json!({"action":"task.create","projectId":"p","scopeSessionId":"a",
        "memberId":"worker","requestId":"start","title":"Remember amber"}),
        false,
    );
    let job = collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .unwrap();
    (st, job)
}

#[tokio::test]
async fn codex_turn_enables_blocking_questions_for_a_conversation_member() {
    let (st, job) = codex_member(std::path::Path::new("codex"));
    let tmp = st.c.parent().unwrap();
    let (driver, vendor) = duplex(65536);
    let (read, write) = split(driver);
    let (rx, mut out) = split(vendor);
    let mut reader = BufReader::new(rx);
    let mut wire = Wire::new(Kind::Codex, BufReader::new(read), write);
    wire.vendor_execution = true;
    wire.inbox = Some(inbox::Inbox::new(&Run {
        job: &job,
        home: tmp.into(),
        catalog: &st.c,
        session: &st.s,
        settings: tmp,
        cancel: watch::channel(false).1,
    }));
    let peer = async {
        let start = next(&mut reader).await;
        assert_eq!(start["method"], "thread/start");
        assert_eq!(
            start["params"]["config"]["features.default_mode_request_user_input"],
            true
        );
        assert!(start["params"].get("sandbox").is_none());
        send(
            &mut out,
            json!({"id":start["id"],"result":{"thread":{"id":"thread"}}}),
        )
        .await;
        let turn = next(&mut reader).await;
        assert_eq!(turn["method"], "turn/start");
        assert!(turn["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("request_user_input"));
        // The server may retract a question before acknowledging turn/start.
        let question = json!({"id":91,"method":"item/tool/requestUserInput","params":{
            "threadId":"thread","turnId":"turn","questions":[{"id":"q","question":"Already closed?"}]
        }});
        send(&mut out, question.clone()).await;
        send(
            &mut out,
            json!({"method":"serverRequest/resolved","params":{
                "threadId":"thread","requestId":91
            }}),
        )
        .await;
        send(&mut out, question.clone()).await;
        send(
            &mut out,
            json!({"id":turn["id"],"result":{"turn":{"id":"turn"}}}),
        )
        .await;
        send(&mut out, question).await;
        finish(Kind::Codex, &mut out, &turn["id"], "original delivery").await;
    };
    let (result, ()) = tokio::join!(wire.execute(tmp, tmp, tmp, &job.prompt, "", ""), peer);
    assert_eq!(result.unwrap(), "original delivery");
    let count: i64 = Connection::open(&st.c)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM collab_vendor_inputs WHERE attempt=?",
            [&job.attempt_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0, "a resolved question must never become actionable");
}

#[tokio::test]
async fn vendor_questions_return_on_the_open_wire_and_link_the_original_bus_attempt() {
    for (kind, name, request, expected, answer) in [
        (
            Kind::Pi,
            "pi",
            json!({"type":"extension_ui_request","method":"select","id":"same","title":"Choose","options":["alpha","beta"]}),
            json!({"id":"same","type":"extension_ui_response","value":"beta"}),
            "beta",
        ),
        (
            Kind::Dsh,
            "dsh",
            json!({"id":7,"method":"session/request_permission","params":{"sessionId":"vendor","toolCall":{"title":"Read file"},"options":[{"optionId":"once","name":"Allow once"}]}}),
            json!({"id":7,"jsonrpc":"2.0","result":{"outcome":{"outcome":"selected","optionId":"once"}}}),
            "once",
        ),
        (
            Kind::Codex,
            "codex",
            json!({"id":"same","method":"item/tool/requestUserInput","params":{"threadId":"vendor","turnId":"turn","questions":[{"id":"field","question":"Choose","options":[{"label":"beta"}]}]}}),
            json!({"jsonrpc":"2.0","id":"same","result":{"answers":{"field":{"answers":["beta"]}}}}),
            "beta",
        ),
    ] {
        let st = Store::new();
        st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":name,"name":name,"kind":name,"enabled":true,"executable":name}}),false);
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
        st.save("worker", name, Some("coordinator-a"), None);
        st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","memberId":"worker","requestId":"start","title":"work"}),false);
        let job = collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .unwrap();
        let root = st.c.parent().unwrap();
        // Independent pipes allow the vendor to lose its answer reader while stdout stays open.
        let (read, mut output) = duplex(65536);
        let (write, vread) = duplex(65536);
        let mut input = BufReader::new(vread);
        let mut wire = Wire::new(kind, BufReader::new(read), write);
        wire.vendor_execution = true;
        wire.session = "vendor".into();
        wire.turn = "turn".into();
        let inbox = inbox::Inbox::new(&Run {
            job: &job,
            home: root.to_owned(),
            catalog: &st.c,
            session: &st.s,
            settings: root,
            cancel: watch::channel(false).1,
        });
        inbox
            .bind(json!({"kind":"official","driver":name,"sessionId":"vendor","turnId":"turn","file":"/private/vendor-test/transcript"}))
            .await
            .unwrap();
        collaboration::activity::record_backend(&st.c, &st.s, &job,
            &json!({"kind":"vendor","transport":"stdio","profilePath":"/private/vendor-test/profile"})).unwrap();
        wire.inbox = Some(inbox);
        st.fact(
            "a",
            2,
            "run.started",
            "coordinate",
            json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        let inspect = || {
            let receipt = st.run_command(
                json!({"action":"attempt.read","projectId":"p","sessionId":"a",
                "runId":"coordinate","taskId":job.task_id,"attemptId":job.attempt_id}),
                true,
            );
            assert!(receipt.get("vendorInputs").is_none());
            receipt
        };
        let inspect_status = || inspect()["vendorInputStatus"].clone();
        let context = st.run_command(
            json!({"action":"project.context","sessionId":"a","runId":"coordinate"}),
            true,
        );
        let executor = context["availableExecutors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["registrationId"] == name)
            .unwrap();
        assert_eq!(executor["adapter"]["protocol"], kind.protocol());
        assert_eq!(
            executor["adapter"]["capabilities"],
            kind.capabilities(job.vendor_execution)
        );
        let first = inspect();
        for attempt in [
            &context["tasks"][0]["attempts"][0],
            &first["task"]["attempts"][0],
            &first["attempt"],
        ] {
            assert_eq!(attempt["id"], job.attempt_id);
            assert_eq!(attempt["registration"]["kind"], name);
            assert!(attempt.get("workspaceSnapshot").is_none());
            assert!(attempt["registration"].get("executable").is_none());
            assert!(!attempt.to_string().contains("/private/vendor-test/"));
        }
        assert_eq!(first["recentReturnedVendorInputs"], json!([]));
        assert_eq!(
            inspect_status(),
            json!({"pending":0,"answered":0,"returned":0,"closed":0})
        );
        let mut changes = collaboration::subscribe_changes();
        let exchange = async {
            send(&mut output, request.clone()).await;
            // An unfinished subsequent frame must never delay a reply on the other pipe.
            output.write_all(b"{").await.unwrap();
            let question = loop {
                let snapshot = st.run_command(
                    json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
                    false,
                );
                if let Some(q) = snapshot["pendingVendorInputs"].get(0) {
                    break q.clone();
                }
                changes.changed().await.unwrap();
            };
            let detail=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","sequence":question["sequence"]}),false);
            assert_eq!(detail["payload"]["text"], question["prompt"]);
            assert_eq!(detail["event"]["memberId"], "worker");
            assert_eq!(detail["event"]["attemptId"], job.attempt_id);
            assert_eq!(
                inspect_status(),
                json!({"pending":1,"answered":0,"returned":0,"closed":0})
            );
            let mut command = question.clone();
            command["action"] = json!("vendor.input.respond");
            command["projectId"] = json!("p");
            command["requestId"] = json!("answer");
            command["response"] = json!(answer);
            let mut wrong = command.clone();
            wrong["vendorTurnId"] = json!("other");
            assert!(st.rejected(wrong));
            let mut wrong = command.clone();
            wrong["scopeSessionId"] = json!("b");
            assert!(st.rejected(wrong));
            let mut wrong = command.clone();
            wrong["vendorRequestId"] = json!("unrelated");
            assert!(st.rejected(wrong));
            let receipt = st.run_command(command.clone(), false);
            assert_eq!(receipt, st.run_command(command.clone(), false));
            assert_eq!(next(&mut input).await, expected);
            command["requestId"] = json!("stale");
            assert!(st.rejected(command));
            output.write_all(br#""boundary":true}"#).await.unwrap();
            output.write_all(b"\n").await.unwrap();
        };
        tokio::time::timeout(Duration::from_secs(12), async {
            let (frame, ()) = tokio::join!(wire.read(), exchange);
            assert_eq!(frame.unwrap(), json!({"boundary":true}));
        })
        .await
        .unwrap();
        let receipt=st.run_command(json!({"action":"attempt.read","projectId":"p","scopeSessionId":"a","memberId":"worker","taskId":job.task_id,"attemptId":job.attempt_id}),false);
        let card = &receipt["vendorInputs"][0];
        assert_eq!(card["response"], answer);
        assert_eq!(
            receipt["attempt"]["historySource"]["file"],
            "/private/vendor-test/transcript"
        );
        assert_eq!(
            receipt["attempt"]["executionBackend"]["profilePath"],
            "/private/vendor-test/profile"
        );
        assert_eq!(receipt["attempt"]["registration"]["executable"], name);
        let returned = json!([{"interactionId":card["interactionId"], "requestSequence":card["sequence"],
            "vendorSessionId":"vendor", "vendorTurnId":"turn", "vendorRequestId":request["id"]}]);
        assert_eq!(inspect()["recentReturnedVendorInputs"], returned);
        assert_eq!(
            inspect_status(),
            json!({"pending":0,"answered":0,"returned":1,"closed":0})
        );
        assert_eq!(receipt["attempt"]["status"], "running");
        let db = Connection::open(&st.c).unwrap();
        let status: String = db
            .query_row("SELECT state FROM collab_vendor_inputs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "returned");

        // Stop between accepting a second UI answer and writing it to the vendor.
        let mut second = request;
        second["id"] = json!("disconnect");
        send(&mut output, second).await;
        send(&mut output, json!({"boundary":2})).await;
        assert_eq!(wire.read().await.unwrap(), json!({"boundary":2}));
        let snapshot = st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
            false,
        );
        let mut response = snapshot["pendingVendorInputs"][0].clone();
        assert_eq!(response["vendorRequestId"], "disconnect");
        response["action"] = json!("vendor.input.respond");
        response["projectId"] = json!("p");
        response["requestId"] = json!("answer-before-disconnect");
        response["response"] = json!(answer);
        st.run_command(response, false);
        assert_eq!(
            inspect_status(),
            json!({"pending":0,"answered":1,"returned":1,"closed":0})
        );

        assert_eq!(inspect()["recentReturnedVendorInputs"], returned);
        drop(input);
        let failed_write = tokio::time::timeout(Duration::from_secs(5), wire.read())
            .await
            .unwrap();
        assert!(failed_write.is_err());
        assert_eq!(
            inspect_status(),
            json!({"pending":0,"answered":1,"returned":1,"closed":0})
        );
        collaboration::finish_external(&st.c, &st.s, &job, "failed", "Vendor disconnected")
            .unwrap();
        assert_eq!(
            inspect_status(),
            json!({"pending":0,"answered":0,"returned":1,"closed":1})
        );

        assert_eq!(inspect()["recentReturnedVendorInputs"], returned);
        let next_task = st.run_command(
            json!({"action":"task.create","projectId":"p","scopeSessionId":"a","memberId":"worker",
                "requestId":"next-task","title":"Independent task on the same CLI"}),
            false,
        );
        let next = collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .unwrap();
        assert_eq!(next.task_id, next_task["id"]);
        let other = st.run_command(
            json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"coordinate",
                "taskId":next.task_id,"attemptId":next.attempt_id}),
            true,
        );
        assert_eq!(other["recentReturnedVendorInputs"], json!([]));
        assert_eq!(
            other["vendorInputStatus"],
            json!({"pending":0,"answered":0,"returned":0,"closed":0})
        );
    }
}
