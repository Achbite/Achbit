//! Native Windows vendor-loop evidence. No network, user credentials or vendor production flag.
use super::{
    Run,
    inbox::Inbox,
    protocol::{Kind, Wire},
};
use crate::collaboration::{self, tests::Store};
use achbit_kernel_runtime::workspace_sandbox::windows::codex_probe::run_pi_offline_fixture;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::PathBuf;
use tokio::{
    io::{BufReader, split},
    sync::watch,
};

#[test]
#[ignore = "requires pinned official Pi and PC0 disposable runtime"]
fn windows_official_pi_loop_receives_host_mail() {
    let path = |key| PathBuf::from(std::env::var_os(key).unwrap());
    let workspace = path("ACHBIT_TEST_PI_EXEC_WORKSPACE");
    let entry = path("ACHBIT_TEST_PI_HISTORY_ENTRY");
    let node = path("ACHBIT_TEST_PI_HISTORY_NODE");
    let fixture = path("ACHBIT_TEST_PI_EXEC_PROVIDER");
    let st = Store::new();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "UPDATE workspaces SET canonical_root=? WHERE workspace_id='w'",
            [workspace.to_str().unwrap()],
        )
        .unwrap();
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
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":entry
        }}),
        false,
    );
    st.save("worker", "pi", Some("coordinator-a"), None);
    let send = |n: u8, marker: &str| {
        st.run_command(
            json!({"action":"message.send","projectId":"p","sessionId":"a",
            "runId":"active","requestId":format!("round-{n}"),"to":["worker"],"text":marker}),
            true,
        )["deliveries"][0]["deliveryId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first = send(1, "PC0-PI-FIRST");
    let job = collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .unwrap();
    assert_eq!(job.owner_session.as_deref(), Some("a"));
    let home =
        super::session_home::private_home(st.c.parent().unwrap(), "a", "worker", &job.storage_key)
            .unwrap();
    let dir = home
        .join("pi-sessions")
        .join(super::session_home::digest(&job.attempt_id));
    std::fs::create_dir_all(&dir).unwrap();
    let area = tempfile::tempdir().unwrap();
    let scratch = area.path().join("scratch");
    std::fs::create_dir(&scratch).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let handle = runtime.handle().clone();
    let (_stop, cancel) = watch::channel(false);
    let run = Run {
        job: &job,
        home: home.clone(),
        catalog: &st.c,
        session: &st.s,
        settings: area.path(),
        cancel,
    };
    let verify_receipt = |id: &str| {
        let db = Connection::open(&st.c).unwrap();
        let (state, attempt, ack): (String,String,u8) = db.query_row(
            "SELECT i.state,i.attempt,d.ack FROM collab_external_inputs i JOIN collab_deliveries d ON d.project=i.project AND d.id=i.delivery WHERE i.project='p' AND i.delivery=?",
            [id],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        ).unwrap();
        assert_eq!(
            (state.as_str(), attempt.as_str(), ack),
            ("accepted", job.attempt_id.as_str(), 1)
        );
    };
    let scope =
        achbit_kernel_runtime::file_access::process_visible_path(&dir.canonicalize().unwrap());
    run_pi_offline_fixture(
        &node,
        &entry,
        &fixture,
        std::env::var_os("ACHBIT_TEST_PI_SDK_CARRIER").is_some(),
        &workspace,
        &home,
        &dir,
        &scratch,
        handle,
        |stream| async {
            let (input, output) = split(stream);
            let mut wire = Wire::new(Kind::Pi, BufReader::new(input), output);
            wire.inbox = Some(Inbox::new(&run));
            wire.pi_session_dir = Some(PathBuf::from(scope));
            wire.provider_profile = Some("pc0-offline".into());
            eprintln!("v16 phase: before initialize");
            assert_eq!(wire.initialize().await?["model"], "pc0-fixture");
            eprintln!("v16 phase: initialized");
            let session = wire.session.clone();
            let out = wire
                .execute(&workspace, &node, &scratch, "", "", "")
                .await?;
            assert!(
                out.contains("PC0-PI-FIRST") && out.contains("轮次=1"),
                "{out}"
            );
            verify_receipt(&first);
            eprintln!("v16 phase: first accepted");
            let second = send(2, "PC0-PI-SECOND");
            let out = wire
                .execute(&workspace, &node, &scratch, "", "", "")
                .await?;
            assert!(
                out.contains("PC0-PI-SECOND") && out.contains("轮次=2"),
                "{out}"
            );
            verify_receipt(&second);
            eprintln!("v16 phase: second accepted");
            let state = wire.request("get_state", json!({}), false).await?;
            assert_eq!(state["sessionId"], session);
            let messages = wire.request("get_messages", json!({}), false).await?;
            let rows = messages["messages"]
                .as_array()
                .ok_or("missing Pi messages")?;
            // Verify exactly two user deliveries plus the corresponding final replies.
            for (i, marker) in ["PC0-PI-FIRST", "PC0-PI-SECOND"].into_iter().enumerate() {
                let users = rows
                    .iter()
                    .filter(|r| r["role"] == "user")
                    .collect::<Vec<&Value>>();
                let answers = rows
                    .iter()
                    .filter(|r| r["role"] == "assistant")
                    .collect::<Vec<&Value>>();
                assert_eq!(users.len(), 2);
                assert_eq!(answers.len(), 2);
                assert!(users[i]["content"].to_string().contains(marker));
                assert!(!users[i]["content"].to_string().contains(if i == 0 {
                    "PC0-PI-SECOND"
                } else {
                    "PC0-PI-FIRST"
                }));
                assert!(answers[i]["content"].to_string().contains(marker));
            }
            Ok(())
        },
    )
    .unwrap();
    collaboration::finish_external(&st.c, &st.s, &job, "succeeded", "PC0 offline two rounds")
        .unwrap();
    let cmd = json!({"action":"attempt.read","projectId":"p","scopeSessionId":"a","memberId":"worker",
        "taskId":job.task_id,"attemptId":job.attempt_id});
    let mut history = st.run_command(cmd.clone(), false);
    runtime
        .block_on(super::history::enrich(&st.c, &cmd, &mut history, None))
        .unwrap();
    let rows = history["activity"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .filter(|r| r["text"].as_str().unwrap_or("").starts_with("离线回执"))
            .count(),
        2,
        "{}",
        history["attempt"]["historySource"]
    );
    println!(
        "PC0 native Windows LPAC, official Pi 1.8.0, two durable directed receipts, same CLI session, both final replies recovered"
    );
}

#[test]
#[ignore = "requires pinned official Pi and PC0 disposable runtime"]
fn windows_official_pi_cancel_keeps_sibling_and_receipts_isolated() {
    use std::time::Duration;
    let path = |key| PathBuf::from(std::env::var_os(key).expect(key));
    let workspace = path("ACHBIT_TEST_PI_EXEC_WORKSPACE");
    let entry = path("ACHBIT_TEST_PI_HISTORY_ENTRY");
    let node = path("ACHBIT_TEST_PI_HISTORY_NODE");
    let fixture = path("ACHBIT_TEST_PI_EXEC_PROVIDER");
    let st = Store::new();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "UPDATE workspaces SET canonical_root=? WHERE workspace_id='w'",
            [workspace.to_str().unwrap()],
        )
        .unwrap();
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
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":entry
        }}),
        false,
    );
    let send = |request: &str, recipient: &str, marker: &str| {
        st.run_command(
            json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"active",
            "requestId":request,"to":[recipient],"text":marker}),
            true,
        )["deliveries"][0]["deliveryId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let claim = |member: &str, marker: &str| {
        st.save(member, "pi", Some("coordinator-a"), None);
        let accepted = send(member, member, marker);
        let job = collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .unwrap();
        assert_eq!(job.member_id, member);
        assert_eq!(job.owner_session.as_deref(), Some("a"));
        let home = super::session_home::private_home(
            st.c.parent().unwrap(),
            "a",
            member,
            &job.storage_key,
        )
        .unwrap();
        let dir = home
            .join("pi-sessions")
            .join(super::session_home::digest(&job.attempt_id));
        std::fs::create_dir_all(&dir).unwrap();
        (job, home, dir, accepted)
    };
    let (a, a_home, a_dir, a_delivery) = claim("worker", "PC0-PI-CANCEL");
    let (b, b_home, b_dir, b_delivery) = claim("neighbor", "PC0-PI-SIBLING-FIRST");
    let area = tempfile::tempdir().unwrap();
    let a_scratch = area.path().join("a");
    let b_scratch = area.path().join("b");
    std::fs::create_dir(&a_scratch).unwrap();
    std::fs::create_dir(&b_scratch).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let receipt = |id: &str| -> (String, String, bool) {
        let db = Connection::open(&st.c).unwrap();
        db.busy_timeout(Duration::from_secs(2)).unwrap();
        db.query_row(
            "SELECT i.state,coalesce(i.attempt,''),d.ack FROM collab_external_inputs i JOIN collab_deliveries d ON d.project=i.project AND d.id=i.delivery WHERE i.project='p' AND i.delivery=?",
            [id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        ).unwrap()
    };
    let accepted = |id: &str, attempt: &str| {
        assert_eq!(receipt(id), ("accepted".into(), attempt.into(), true));
    };
    let ready = tokio::sync::Notify::new();
    let a_released = tokio::sync::Notify::new();
    let (_unused, a_cancel) = watch::channel(false);
    let (_unused, b_cancel) = watch::channel(false);
    let a_run = Run {
        job: &a,
        home: a_home.clone(),
        catalog: &st.c,
        session: &st.s,
        settings: area.path(),
        cancel: a_cancel,
    };
    let b_run = Run {
        job: &b,
        home: b_home.clone(),
        catalog: &st.c,
        session: &st.s,
        settings: area.path(),
        cancel: b_cancel,
    };
    let visible_dir = |p: &std::path::Path| {
        achbit_kernel_runtime::file_access::process_visible_path(&p.canonicalize().unwrap())
    };
    let a_scope = visible_dir(&a_dir);
    let b_scope = visible_dir(&b_dir);
    let mut a_session = String::new();
    let mut b_session = String::new();
    let mut outstanding = String::new();
    let mut next = String::new();
    std::thread::scope(|threads| {
        let b_session = &mut b_session;
        let sibling = threads.spawn(|| {
            run_pi_offline_fixture(
                &node,
                &entry,
                &fixture,
                false,
                &workspace,
                &b_home,
                &b_dir,
                &b_scratch,
                runtime.handle().clone(),
                |stream| async {
                    let (input, output) = split(stream);
                    let mut wire = Wire::new(Kind::Pi, BufReader::new(input), output);
                    wire.inbox = Some(Inbox::new(&b_run));
                    wire.pi_session_dir = Some(PathBuf::from(b_scope));
                    wire.provider_profile = Some("pc0-offline".into());
                    wire.initialize().await?;
                    *b_session = wire.session.clone();
                    let out = wire
                        .execute(&workspace, &node, &b_scratch, "", "", "")
                        .await?;
                    assert!(
                        out.contains("PC0-PI-SIBLING-FIRST") && out.contains("轮次=1"),
                        "{out}"
                    );
                    accepted(&b_delivery, &b.attempt_id);
                    ready.notify_one();
                    a_released.notified().await;
                    let id = send("neighbor-after", "neighbor", "PC0-PI-SIBLING-AFTER");
                    let out = wire
                        .execute(&workspace, &node, &b_scratch, "", "", "")
                        .await?;
                    assert!(
                        out.contains("PC0-PI-SIBLING-AFTER") && out.contains("轮次=2"),
                        "{out}"
                    );
                    accepted(&id, &b.attempt_id);
                    assert_eq!(
                        wire.request("get_state", json!({}), false).await?["sessionId"],
                        *b_session
                    );
                    let rows = wire.request("get_messages", json!({}), false).await?;
                    assert!(!rows.to_string().contains("PC0-PI-CANCEL"));
                    Ok(())
                },
            )
        });
        let a_result = run_pi_offline_fixture(
            &node,
            &entry,
            &fixture,
            false,
            &workspace,
            &a_home,
            &a_dir,
            &a_scratch,
            runtime.handle().clone(),
            |stream| async {
                let (input, output) = split(stream);
                let mut wire = Wire::new(Kind::Pi, BufReader::new(input), output);
                wire.inbox = Some(Inbox::new(&a_run));
                wire.pi_session_dir = Some(PathBuf::from(a_scope));
                wire.provider_profile = Some("pc0-offline".into());
                wire.initialize().await?;
                a_session = wire.session.clone();
                ready.notified().await;
                // The provider holds this turn for ten seconds. Wait for its actual prompt receipt.
                let confirm = async {
                    while !receipt(&a_delivery).2 {
                        tokio::time::sleep(Duration::from_millis(15)).await;
                    }
                };
                tokio::select! {
                    out=wire.execute(&workspace,&node,&a_scratch,"","","")=>
                        return Err(format!("Pi ended before host cancellation: {out:?}")),
                    _=tokio::time::timeout(Duration::from_secs(5),confirm)=>
                        accepted(&a_delivery,&a.attempt_id),
                };
                // At this boundary the Host has offered a second input but has not written it to this CLI.
                outstanding = send("unconfirmed", "worker", "PC0-PI-UNCONFIRMED");
                let batch = collaboration::offer_external_mail(&st.c, &st.s, &a)?;
                assert_eq!(batch.len(), 1);
                assert_eq!(batch[0]["deliveryId"], outstanding);
                assert_eq!(
                    receipt(&outstanding),
                    ("offered".into(), a.attempt_id.clone(), false)
                );
                let status = st.run_command(
                    json!({"action":"task.cancel","projectId":"p","scopeSessionId":"a",
                    "taskId":a.task_id,"requestId":"cancel-running-pi"}),
                    false,
                );
                assert_eq!(status["cancelRequested"], true);
                assert!(collaboration::external_cancelled(&st.c, &a)?);
                assert!(!collaboration::external_cancelled(&st.c, &b)?);
                assert!(collaboration::offer_external_mail(&st.c, &st.s, &a).is_err());
                wire.cancel().await;
                tokio::time::timeout(Duration::from_secs(4), async {
                    loop {
                        let frame = wire.read().await?;
                        if frame["type"] == "agent_settled" {
                            if frame["aborted"] == true {
                                break Ok(());
                            }
                            break Err("Pi settled without abort".to_string());
                        }
                    }
                })
                .await
                .map_err(|_| "no vendor abort settlement")??;
                let rows = wire.request("get_messages", json!({}), false).await?;
                let visible = rows.to_string();
                assert!(
                    visible.contains("PC0-PI-CANCEL")
                        && !visible.contains("PC0-PI-SIBLING")
                        && !visible.contains("PC0-PI-UNCONFIRMED")
                );
                Ok(())
            },
        );
        if a_result.is_ok() {
            collaboration::finish_external_with_release(
                &st.c,
                &st.s,
                &a,
                "cancelled",
                "official Pi aborted",
                true,
            )
            .unwrap();
            accepted(&a_delivery, &a.attempt_id);
            assert_eq!(
                receipt(&outstanding),
                ("uncertain".into(), a.attempt_id.clone(), false)
            );
            assert!(collaboration::offer_external_mail(&st.c, &st.s, &a).is_err());
            next = send("post-cancel", "worker", "PC0-PI-NEXT-ONLY");
        }
        a_released.notify_one();
        a_result.unwrap();
        sibling.join().unwrap().unwrap();
    });
    assert_ne!(a_session, b_session);
    collaboration::finish_external_with_release(
        &st.c,
        &st.s,
        &b,
        "succeeded",
        "neighbor finished",
        true,
    )
    .unwrap();
    let later = collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .unwrap();
    assert_eq!(later.member_id, "worker");
    assert_ne!(later.attempt_id, a.attempt_id);
    let offered = collaboration::offer_external_mail(&st.c, &st.s, &later).unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0]["deliveryId"], next);
    assert_eq!(
        receipt(&outstanding),
        ("uncertain".into(), a.attempt_id.clone(), false)
    );
    println!(
        "official Pi Abort settled, exact child Job released, 1 accepted and 1 uncertain not replayed, independently active sibling kept same session"
    );
}
