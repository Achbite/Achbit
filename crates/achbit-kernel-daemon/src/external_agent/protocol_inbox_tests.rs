use super::*;
use crate::collaboration::{self, tests::Store};
use rusqlite::{Connection, params};
use tokio::io::{AsyncRead, AsyncWrite, duplex, split};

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

fn mail(st: &Store, body: &str) -> String {
    let receipt = st.run_command(
        json!({"projectId":"p","action":"message.send","requestId":body,
        "sessionId":"a","to":["worker"],"tags":["evidence"],"type":"note","text":body}),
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
            send(out,json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":"completed"}}})).await;
        }
        Kind::Custom => unreachable!(),
    }
}

async fn vendor_exchange(kind: Kind, name: &str) {
    let st = setup(name);
    let first = mail(&st, "first idle delivery");
    let second = mail(&st, "second idle delivery");
    let job = collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .unwrap();
    assert!(
        collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .is_none()
    );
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
        assert_eq!(messages[0]["fromName"], "Coordinator");
        assert_eq!(messages[0]["tags"], json!(["evidence"]));
        assert_eq!(messages[0]["type"], "note");
        assert_eq!(messages[0]["deliveryId"], first);
        assert_eq!(messages[1]["deliveryId"], second);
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
        let late = mail(&st, "while working");
        assert!(
            collaboration::claimed_external(&st.c, &st.s)
                .unwrap()
                .is_none()
        );
        if kind == Kind::Dsh {
            finish(kind, &mut out, &start["id"], "original delivery").await;
        } else if kind == Kind::Pi {
            send(&mut out,json!({"type":"response","command":"prompt","id":start["id"],"success":true,"data":{"disposition":"started"}})).await;
        } else {
            send(
                &mut out,
                json!({"id":start["id"],"result":{"turn":{"id":"turn"}}}),
            )
            .await;
        }
        let next_turn = next(&mut req).await;
        assert_eq!(state(&st, &late), ("offered".into(), false));
        assert_eq!(state(&st, &first), ("accepted".into(), true));
        let input = match kind {
            Kind::Pi => {
                assert_eq!(next_turn["type"], "steer");
                send(&mut out,json!({"type":"response","command":"steer","id":next_turn["id"],"success":true,"data":{"disposition":"queued"}})).await;
                &next_turn["message"]
            }
            Kind::Codex => {
                assert_eq!(next_turn["method"], "turn/steer");
                assert_eq!(next_turn["params"]["expectedTurnId"], "turn");
                assert_eq!(next_turn["params"]["threadId"], "thread");
                send(
                    &mut out,
                    json!({"id":next_turn["id"],"result":{"turnId":"turn"}}),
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
        assert!(input.as_str().unwrap().contains(&late));
        finish(
            kind,
            &mut out,
            &next_turn["id"],
            if kind == Kind::Dsh {
                "receipt only"
            } else {
                "original delivery"
            },
        )
        .await;
        late
    };
    let (result, late) = tokio::join!(wire.execute(tmp, tmp, tmp, &job.prompt, "", ""), vendor);
    assert_eq!(result.unwrap(), "original delivery");
    assert_eq!(state(&st, &late), ("accepted".into(), true));
    collaboration::finish_external(&st.c, &st.s, &job, "succeeded", "original delivery").unwrap();
    assert!(
        collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .is_none()
    );
    let db = Connection::open(&st.c).unwrap();
    let stats:(i64,i64)=db.query_row("SELECT (SELECT COUNT(*) FROM collab_tasks),(SELECT COUNT(*) FROM collab_events WHERE type='message.external.accepted' AND attempt=?)",params![job.attempt_id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(stats, (1, 3));
}

#[tokio::test]
async fn managed_pi_accepts_idle_mail_and_live_steering() {
    vendor_exchange(Kind::Pi, "pi").await;
}
#[tokio::test]
async fn managed_codex_accepts_idle_mail_and_steers_only_its_active_turn() {
    vendor_exchange(Kind::Codex, "codex").await;
}
#[tokio::test]
async fn managed_acp_handles_busy_mail_at_a_turn_boundary_and_preserves_delivery() {
    vendor_exchange(Kind::Dsh, "dsh").await;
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
        assert!(
            !bus["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["type"] == "attempt.activity" && e["attemptId"] == job.attempt_id)
        );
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
