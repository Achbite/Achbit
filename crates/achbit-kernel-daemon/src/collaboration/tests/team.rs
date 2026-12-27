use super::*;

fn finish_direct(st: &Store, task: &Value, outcome: &str, text: &str) -> Value {
    transaction(&st.c, &st.s, |db| {
        let key = json!({"taskId":task["id"],"attemptId":work::current_attempt(task)?["id"]});
        let running = work::task_action(db, "p", "task.claim", &key, None)?;
        work::settle(
            db,
            "p",
            &running,
            work::current_attempt(&running)?.clone(),
            outcome,
            text,
        )
    })
    .unwrap()
}

#[test]
fn direct_result_uses_the_planners_address_book_and_the_ordinary_bus() {
    let st = Store::new();
    for s in ["a", "b"] {
        planner(&st, s);
        activate(&st, s);
    }
    let setup = |s| {
        st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":s,"requestId":"init","enabled":true}),false)
    };
    let team = setup("a")["classicTeam"].clone();
    let other = setup("b");
    let target = &team["workerIds"][0];
    let send = json!({"action":"task.create","projectId":"p","scopeSessionId":"a","member":"方案策划者","requestId":"direct","title":"Evaluate","deliverTo":"执行者"});
    let mut invalid = send.clone();
    for address in [
        other["classicTeam"]["workerIds"][0].clone(),
        json!("Nobody"),
        team["plannerId"].clone(),
    ] {
        invalid["deliverTo"] = address;
        assert!(st.rejected(invalid.clone()));
    }
    let find = json!({"action":"team.resolve","projectId":"p","scopeSessionId":"a","member":"方案策划者","deliverTo":"执行者"});
    let route = st.run_command(find, false);
    assert_eq!(route["member"]["id"], team["plannerId"]);
    assert_eq!(route["recipient"]["id"], *target);
    let task = st.run_command(send.clone(), false);
    assert!(task.get("classic").is_none());
    assert_eq!(task["deliverTo"], *target);
    assert_eq!(task, st.run_command(send, false));
    let finished = finish_direct(&st, &task, "succeeded", "Use option B");
    assert_eq!(finished["status"], "succeeded");
    let bus = |s| {
        st.run_command(
            json!({"action":"events.read","projectId":"p","scopeSessionId":s}),
            false,
        )["events"]
            .clone()
    };
    let events = bus("a");
    let messages: Vec<_> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["type"] == "message.sent")
        .collect();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["messageType"], "task.result");
    assert_eq!(messages[1]["recipientIds"], json!(["coordinator-a"]));
    let deliveries: Vec<_> = messages
        .into_iter()
        .filter(|e| e["recipientIds"] == json!([target]))
        .collect();
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    let delivery = deliveries[0];
    assert_eq!(delivery["senderId"], team["plannerId"]);
    assert_eq!(delivery["recipientIds"], json!([target]));
    assert_eq!(delivery["taskId"], task["id"]);
    assert_eq!(delivery["attemptId"], task["attempts"][0]["id"]);
    assert_eq!(delivery["messageType"], "message");
    assert_eq!(delivery["summary"], "Use option B");
    assert!(!bus("b").to_string().contains("Use option B"));
    transaction(&st.c, &st.s, |db| {
        let duplicate = work::task(db, "p", id(&task, "id")?)?;
        work::settle(
            db,
            "p",
            &duplicate,
            work::current_attempt(&duplicate)?.clone(),
            "succeeded",
            "Use option B",
        )?;
        assert_eq!(work::tasks(db, "p")?.len(), 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(bus("a"), events);
}

#[test]
fn direct_result_refuses_ambiguous_names_and_revoked_routes_without_losing_the_delivery() {
    let st = Store::new();
    planner(&st, "a");
    activate(&st, "a");
    let setup=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"init","enabled":true}),false);
    let roles = &setup["classicTeam"];
    let target = &roles["workerIds"][0];
    let save = |member: &Value, patch: Value| {
        let view = st.run_command(
            json!({"action":"project.snapshot","scopeSessionId":"a","projectId":"p"}),
            false,
        );
        let mut entity = view["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == *member)
            .unwrap()
            .clone();
        entity
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        st.run_command(
            json!({"action":"member.save","scopeSessionId":"a","projectId":"p","entity":entity,
            "expectedRevision":entity["revision"],"rememberAsDefault":false}),
            false,
        )
    };
    save(&roles["reviewerId"], json!({"name":"执行者"}));
    let mut send = json!({"action":"task.create","projectId":"p","scopeSessionId":"a","memberId":roles["plannerId"],
        "requestId":"send","title":"Evaluate","deliverTo":"执行者"});
    assert!(st
        .cmd(send.clone(), false)
        .unwrap_err()
        .to_string()
        .contains("Ambiguous"));
    send["deliverTo"] = target.clone();
    let task = st.run_command(send.clone(), false);
    save(target, json!({"receiveTypes":["question"]}));
    let finished = finish_direct(&st, &task, "succeeded", "confidential");
    assert_eq!(finished["attempts"][0]["result"], "confidential");
    send["requestId"] = json!("next");
    assert!(st.rejected(send));
    let events = st.run_command(
        json!({"action":"events.read","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    let events = events["events"].as_array().unwrap();
    assert!(events
        .iter()
        .any(|row| row["type"] == "task.delivery.failed" && row["taskId"] == task["id"]));
    let messages: Vec<_> = events
        .iter()
        .filter(|row| row["type"] == "message.sent")
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["messageType"], "task.result");
    assert_eq!(messages[0]["recipientIds"], json!(["coordinator-a"]));
    assert!(!events
        .iter()
        .any(|row| row["type"] == "message.sent" && row["recipientIds"] == json!([target])));
}

#[test]
fn direct_result_skips_unfinished_work_and_follows_the_original_id_after_a_rename() {
    let st = Store::new();
    planner(&st, "a");
    activate(&st, "a");
    let setup=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"init","enabled":true}),false);
    let roles = &setup["classicTeam"];
    let worker = &roles["workerIds"][0];
    let create = |request: &str| {
        st.run_command(
            json!({"action":"task.create","projectId":"p","scopeSessionId":"a",
        "member":"方案策划者","requestId":request,"title":"Plan","deliverTo":"执行者"}),
            false,
        )
    };
    for status in ["cancelled", "failed"] {
        let task = create(status);
        let finished = finish_direct(&st, &task, status, "No conclusion");
        assert_eq!(finished["status"], status);
    }
    let task = create("valid");
    for (key, name) in [(worker, "Builder"), (&roles["reviewerId"], "执行者")] {
        let view = st.run_command(
            json!({"action":"project.snapshot","scopeSessionId":"a","projectId":"p"}),
            false,
        );
        let mut member = view["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == *key)
            .unwrap()
            .clone();
        member["name"] = json!(name);
        st.run_command(
            json!({"action":"member.save","scopeSessionId":"a","projectId":"p","entity":member,
            "expectedRevision":member["revision"],"rememberAsDefault":false}),
            false,
        );
    }
    finish_direct(&st, &task, "succeeded", "Ready");
    let events = st.run_command(
        json!({"action":"events.read","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    let forwarded: Vec<_> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["type"] == "message.sent" && e["messageType"] == "message")
        .collect();
    assert_eq!(forwarded.len(), 1);
    assert_eq!(forwarded[0]["recipientIds"], json!([worker]));
    assert_eq!(forwarded[0]["summary"], "Ready");
}

#[test]
fn classic_assignments_only_use_the_explicit_review_focus_and_skip_handoffs_for_direct_mail() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.fact(
        "a",
        3,
        "message.committed",
        "",
        json!({"messageId":"q","role":"user","content":"Check the change"}),
    );
    st.fact(
        "a",
        4,
        "run.started",
        "r",
        json!({"inputMessageId":"q","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let setup=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"init","enabled":true,
        "bindings":[{"id":"reviewer","registrationId":"native","roleDescription":"Examine variable names"}]}),false);
    let team = &setup["classicTeam"];
    let request = json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"r","requestId":"one",
        "member":"方案策划者","title":"Plan","deliverTo":"执行者"});
    let direct = st.run_command(request, true);
    assert_eq!(direct["requestedBy"], root["id"]);
    assert!(direct.get("classic").is_none());
    assert_eq!(direct["deliverTo"], team["workerIds"][0]);
    let read = json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"r",
        "taskId":direct["id"],"attemptId":direct["attempts"][0]["id"]});
    assert_eq!(
        st.run_command(read.clone(), true)["directDelivery"]["status"],
        "notSent"
    );
    finish_direct(&st, &direct, "succeeded", "Do the work");
    let receipt = st.run_command(read, true);
    let sent = &receipt["directDelivery"];
    assert_eq!(sent["status"], "delivered");
    assert_eq!(sent["recipientId"], team["workerIds"][0]);
    assert!(sent["messageId"].is_string() && sent["deliveryId"].is_string());
    st.run_command(
        json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"r","requestId":"two",
        "memberId":team["workerIds"][0],"title":"Check a file"}),
        true,
    );
    finish_classic(&st, "execute", "Change whitespace", "Check a file");
    finish_classic(&st, "review", "Report", "Examine variable names");
}

fn direct_fixture() -> (Store, Value) {
    let st = Store::new();
    planner(&st, "a");
    activate(&st, "a");
    st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","name":"Pi","enabled":true,"kind":"pi","executable":"pi"}}),false);
    let roles=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"init","enabled":true}),false);
    (st, roles["classicTeam"].clone())
}

#[test]
fn native_template_resolves_the_model_before_save_and_binding() {
    let (st, _) = direct_fixture();
    let save = |model: &str, registration: &str| {
        json!({"action":"template.save","expectedRevision":0,
            "entity":{"id":"delivery","name":"Team","members":[{
                "id":"plan","name":"Plan","registrationId":registration,"model":model}]}})
    };
    assert!(st.rejected(save("unknown", "native")));
    assert!(st.rejected(save("Shared", "native")));
    let template = st.run_command(save("deepseek-flash", "native"), false);
    assert_eq!(template["members"][0]["model"], "native-flash");
    let mut cmd = json!({"action":"template.apply","projectId":"p","scopeSessionId":"a",
        "requestId":"apply","templateId":"delivery","templateRevision":1,"rememberAsDefault":false,
        "bindings":[{"id":"plan","registrationId":"native","model":"unknown"}]});
    assert!(st.rejected(cmd.clone()));
    cmd["bindings"][0]["model"] = json!("Flash");
    let installed = st.run_command(cmd, false);
    assert!(installed["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["templateModel"] == "native-flash"));
    let mut external = save("deepseek-flash", "pi");
    external["entity"]["id"] = json!("vendor");
    assert_eq!(
        st.run_command(external, false)["members"][0]["model"],
        "deepseek-flash"
    );
}

fn direct_order(st: &Store) -> Value {
    st.run_command(
        json!({"action":"task.create","projectId":"p","scopeSessionId":"a",
        "member":"方案策划者","requestId":"direct","title":"Plan","deliverTo":"执行者"}),
        false,
    )
}

#[test]
fn unavailable_native_model_finishes_the_original_attempt_without_claiming_again() {
    let (st, _) = direct_fixture();
    let order = direct_order(&st);
    transaction(&st.c,&st.s, |db| {
        let attempt = id(work::current_attempt(&order)?, "id")?;
        db.execute("UPDATE collab_attempts SET data=json_set(data,'$.registration.model','removed') WHERE project='p' AND id=?", [attempt])?;
        for _ in 0..2 {
            assert!(native::next(db,8,Ok(&[]))?["job"].is_null());
        }
        let task=work::task(db,"p",id(&order,"id")?)?;
        let done=work::current_attempt(&task)?;
        assert_eq!(done["id"],attempt);
        assert_eq!(task["status"],"failed");
        assert!(req(done,"result")?.contains("llm_profile_unavailable"));
        assert!(done.get("proposedSessionId").is_none());
        Ok(())
    }).unwrap();
}

#[test]
fn rebinding_does_not_strand_a_queued_assignment_or_transfer_an_incoming_result() {
    let (st, roles) = direct_fixture();
    let order = direct_order(&st);
    let change = |key: &str, reg: &str| {
        json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a",
        "requestId":format!("{key}-{reg}"),"enabled":true,"bindings":[{"id":key,"registrationId":reg,"model":"updated"}]})
    };
    assert!(st.rejected(change("planner", "pi")));
    st.run_command(change("planner", "native"), false);
    st.run_command(change("worker", "pi"), false);
    st.run_command(change("worker", "native"), false);
    let done = finish_direct(&st, &order, "succeeded", "Keep private");
    assert_eq!(done["status"], "succeeded");
    let events = st.run_command(
        json!({"action":"events.read","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    let events = events["events"].as_array().unwrap();
    assert!(events
        .iter()
        .any(|e| e["type"] == "task.delivery.failed" && e["taskId"] == order["id"]));
    assert!(!events
        .iter()
        .any(|e| e["type"] == "message.sent" && e["recipientIds"] == roles["workerIds"]));
    st.run_command(change("planner", "pi"), false);
}

#[test]
fn direct_result_tracks_immediate_and_deferred_gate_failure_on_the_original_attempt() {
    for immediate in [true, false] {
        let (st, roles) = direct_fixture();
        let mut route = json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,
            "entity":{"messageType":"message","enabled":true,"reviewerId":roles[if immediate {"plannerId"} else {"reviewerId"}]}});
        st.run_command(route.clone(), false);
        let order = direct_order(&st);
        finish_direct(&st, &order, "succeeded", "Requires review");
        let events = || {
            st.run_command(
                json!({"action":"events.read","projectId":"p","scopeSessionId":"a"}),
                false,
            )["events"]
                .as_array()
                .unwrap()
                .clone()
        };
        let status = || {
            transaction(&st.c, &st.s, |db| {
                direct::receipt(db, "p", &order, work::current_attempt(&order)?)
            })
            .unwrap()["status"]
                .clone()
        };
        if !immediate {
            assert_eq!(status(), "pendingReview");
            assert!(!events().iter().any(|e| e["type"] == "task.delivery.failed"));
            route["expectedRevision"] = json!(1);
            route["entity"]["enabled"] = json!(false);
            st.run_command(route, false);
            transaction(&st.c, &st.s, |db| gate::expire(db, "p")).unwrap();
        }
        assert_eq!(status(), "failed");
        let events = events();
        assert!(events.iter().any(|e| e["type"] == "message.review.decided"));
        assert_eq!(
            events
                .iter()
                .filter(|e| e["type"] == "task.delivery.failed"
                    && e["taskId"] == order["id"]
                    && e["attemptId"] == order["attempts"][0]["id"])
                .count(),
            1
        );
        assert!(!events
            .iter()
            .any(|e| e["type"] == "message.sent" && e["recipientIds"] == roles["workerIds"]));
    }
}

#[test]
fn classic_install_keeps_the_failure_reviewer_and_coordinator_revision() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.run_command(json!({"action":"template.save","expectedRevision":0,"entity":{
        "id":"config","name":"Config","failureReviewerRoleId":"reviewer","members":[
        {"id":"planner","name":"Plan"},{"id":"executor","name":"Build"},{"id":"reviewer","name":"Audit"}]}}),false);
    let roles=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"init",
        "enabled":true,"templateId":"config","templateRevision":1,"bindings":[
        {"id":"planner","registrationId":"native"},{"id":"executor","registrationId":"native"},{"id":"reviewer","registrationId":"native"}]}),false);
    let view = st.run_command(
        json!({"action":"project.snapshot","scopeSessionId":"a","projectId":"p"}),
        false,
    );
    let owner = view["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == root["id"])
        .unwrap();
    assert_eq!(
        owner["failureReviewerId"],
        roles["classicTeam"]["reviewerId"]
    );
    assert!(owner["revision"].as_i64().unwrap() > root["revision"].as_i64().unwrap());
}

#[test]
fn template_reversal_obeys_the_final_hierarchy_and_keeps_receipt_order() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    let mut save = json!({"action":"template.save","expectedRevision":0,"entity":{"id":"swap","name":"Swap","members":[
        {"id":"left","name":"Left","registrationId":"native"},
        {"id":"right","name":"Right","managerId":"left","registrationId":"native"}]}});
    let apply = |n: i64| {
        st.run_command(json!({"action":"template.apply","projectId":"p","scopeSessionId":"a",
        "requestId":format!("apply-{n}"),"templateId":"swap","templateRevision":n,"rememberAsDefault":false}),false)
    };
    st.run_command(save.clone(), false);
    let before = apply(1);
    save["expectedRevision"] = json!(1);
    save["entity"]["members"][0]["managerId"] = json!("right");
    assert!(st.rejected(save.clone()));
    save["entity"]["members"][1]
        .as_object_mut()
        .unwrap()
        .remove("managerId");
    st.run_command(save, false);
    let after = apply(2);
    assert_eq!(before["members"][0]["id"], after["members"][0]["id"]);
    assert_eq!(after["members"][0]["managerId"], before["members"][1]["id"]);
    assert_eq!(after["members"][1]["managerId"], root["id"]);
}

#[test]
fn portable_team_resolves_bindings_in_the_installation_only() {
    let st = Store::new();
    for s in ["a", "b"] {
        planner(&st, s);
        activate(&st, s);
    }
    let template = st.run_command(json!({"action":"template.save","expectedRevision":0,
        "entity":{"id":"portable","name":"Portable","members":[
            {"id":"design","name":"Designer","contacts":["code"],"roleDescription":"Specify criteria"},
            {"id":"code","name":"Implementer","contacts":["design"],"managerId":"design"}
        ]}}),false);
    assert!(template["members"][0].get("registrationId").is_none());
    let mut apply = json!({"action":"template.apply","projectId":"p","scopeSessionId":"a",
        "templateId":"portable","templateRevision":1,"requestId":"setup","rememberAsDefault":false});
    assert!(st.cmd(apply.clone(), false).is_err());
    let bind =
        json!({"id":"design","registrationId":"native","model":"alpha","roleDescription":""});
    for bad in [
        json!({"id":"code","registrationId":"missing"}),
        bind.clone(),
        json!({"id":"unknown","registrationId":"native"}),
    ] {
        apply["bindings"] = json!([bind, bad]);
        assert!(st.cmd(apply.clone(), false).is_err());
    }
    let snapshot = |s| {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":s}),
            false,
        )
    };
    assert_eq!(snapshot("a")["members"].as_array().unwrap().len(), 1);
    apply["bindings"] = json!([bind,{"id":"code","registrationId":"native"}]);
    let receipt = st.run_command(apply.clone(), false);
    assert_eq!(st.run_command(apply.clone(), false), receipt);
    let rows = &receipt["members"];
    assert_eq!(rows[1]["managerId"], rows[0]["id"]);
    assert_eq!(rows[0]["contacts"][0], rows[1]["id"]);
    assert_eq!(rows[0]["templateModel"], "alpha");
    assert!(rows[0]["roleDescription"].is_null());
    apply["requestId"] = json!("rebind");
    apply["bindings"][0]["model"] = json!("beta");
    let changed = st.run_command(apply, false);
    assert_eq!(changed["members"][0]["id"], rows[0]["id"]);
    assert_eq!(changed["members"][0]["templateModel"], "beta");
    assert_eq!(snapshot("a")["members"].as_array().unwrap().len(), 3);
    assert_eq!(snapshot("b")["members"].as_array().unwrap().len(), 1);
    let catalog = st.run_command(json!({"action":"template.list"}), false);
    assert!(catalog["templates"].as_array().unwrap().contains(&template));
}

#[test]
fn portable_team_classic_binds_executors_without_changing_the_main_conversation() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","name":"Pi","enabled":true,"kind":"pi","executable":"pi"}}),false);
    let mut setup = json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","enabled":true,"requestId":"init",
        "bindings":[{"id":"planner","registrationId":"pi","model":"alpha","roleDescription":"Write criteria"},
                    {"id":"worker","registrationId":"native","roleDescription":""}]});
    let team = st.run_command(setup.clone(), false)["classicTeam"].clone();
    let find = |key: &Value| {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
            false,
        )["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == *key)
            .unwrap()
            .clone()
    };
    let designer = find(&team["plannerId"]);
    assert_eq!(designer["registrationId"], "pi");
    assert_eq!(designer["model"], "alpha");
    assert_eq!(designer["roleDescription"], "Write criteria");
    assert!(find(&team["workerIds"][0])["roleDescription"].is_null());
    assert_eq!(designer["managerId"], root["id"]);
    assert_eq!(designer["contacts"].as_array().unwrap().len(), 2);
    setup["requestId"] = json!("edit");
    setup["bindings"] = json!([{"id":"planner","registrationId":"native"},{"id":"worker","registrationId":"invalid"}]);
    assert!(st.cmd(setup.clone(), false).is_err());
    assert_eq!(find(&team["plannerId"]), designer);
    setup["bindings"] = json!([{"id":"planner","registrationId":"native"}]);
    assert_eq!(st.run_command(setup, false)["classicTeam"], team);
    let updated = find(&team["plannerId"]);
    assert_eq!(updated["registrationId"], "native");
    assert!(updated["model"].is_null());
    assert_eq!(updated["roleDescription"], "Write criteria");
}

#[test]
fn session_identities_preserve_long_scope_and_run_in_collaboration_context() {
    let st = Store::new();
    let session = "团队会话".repeat(5600);
    let run = format!("run:{session}");
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "UPDATE session_catalog SET session_id=?1 WHERE session_id='a'",
            [&session],
        )
        .unwrap();
    Connection::open(&st.s)
        .unwrap()
        .execute(
            "UPDATE sessions SET session_id=?1 WHERE session_id='a'",
            [&session],
        )
        .unwrap();
    planner(&st, &session);
    let coordinator = activate(&st, &session);
    let root = format!("coordinator-{session}");
    assert_eq!(coordinator["id"], root);
    assert_eq!(activate(&st, &session)["id"], root);
    st.save("reviewer", "native", Some(&root), Some("b"));
    st.fact(
        &session,
        3,
        "run.started",
        &run,
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let ctx = st.run_command(
        json!({"action":"project.context","sessionId":session,"runId":run}),
        true,
    );
    assert_eq!(ctx["memberId"], coordinator["id"]);
    for (origin, recipient, key) in [
        (session.as_str(), "reviewer", "out"),
        ("b", root.as_str(), "back"),
    ] {
        let receipt = st.run_command(
            json!({"action":"message.send","sessionId":origin,"runId":run,
            "projectId":"p","requestId":key,"to":[recipient],"text":key}),
            true,
        );
        assert_eq!(receipt["deliveries"][0]["to"], recipient);
    }
    let bus = st.run_command(
        json!({"action":"events.read","projectId":"p","scopeSessionId":session}),
        false,
    );
    let messages: Vec<_> = bus["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["type"] == "message.sent")
        .collect();
    assert_eq!(messages.len(), 2);
    for (event, (from, to, body)) in messages.iter().zip([
        (root.as_str(), "reviewer", "out"),
        ("reviewer", root.as_str(), "back"),
    ]) {
        assert_eq!(event["senderId"], from);
        assert_eq!(event["recipientIds"], json!([to]));
        assert_eq!(event["summary"], body);
        assert!(event["payload"].get("text").is_none());
    }
    let team = st.run_command(
        json!({"action":"team.setClassic","projectId":"p","scopeSessionId":session,
        "requestId":"setup","enabled":true,"plannerId":root}),
        false,
    );
    let direct = st.run_command(json!({"action":"task.create","projectId":"p","sessionId":session,"runId":run,
        "requestId":"direct","memberId":team["classicTeam"]["workerIds"][0],"title":"Ask lead","deliverTo":coordinator["name"]}),true);
    let receipt = st.run_command(
        json!({"action":"attempt.read","projectId":"p","sessionId":session,"runId":run,
        "taskId":direct["id"],"attemptId":direct["attempts"][0]["id"]}),
        true,
    );
    assert_eq!(receipt["directDelivery"]["recipientId"], root);
    let too_long = "x".repeat(65537);
    for (field, value) in [("text", json!(too_long)), ("to", json!([too_long]))] {
        let mut invalid = json!({"action":"message.send","sessionId":session,"runId":run,
            "projectId":"p","requestId":"invalid","to":["reviewer"],"text":"sample"});
        invalid[field] = value;
        assert!(st.cmd(invalid, true).is_err());
    }
    assert!(id(&json!({"id":root}), "id").is_err());
}

fn activate(st: &Store, s: &str) -> Value {
    st.cmd(
        json!({"action":"team.activate","projectId":"p","scopeSessionId":s}),
        false,
    )
    .unwrap()
}
fn planner(st: &Store, s: &str) {
    st.fact(
        s,
        1,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    st.fact(
        s,
        2,
        "run.started",
        "plan",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
}

fn finish_classic(st: &Store, stage: &str, result: &str, expected: &str) {
    transaction(&st.c, &st.s, |db| {
        let tasks = work::tasks(db, "p")?;
        let t = tasks
            .iter()
            .find(|t| t["status"] == "queued" && t["classic"]["stage"] == stage)
            .unwrap_or_else(|| panic!("No {stage} in {tasks:?}"));
        let a = work::current_attempt(t)?;
        let prompt = classic::assignment(db, "p", t, a)?;
        assert!(prompt.contains(expected), "{prompt}");
        if matches!(stage, "plan" | "execute") {
            assert!(
                prompt.contains("projectSend")
                    && prompt.contains("projectWait")
                    && prompt.contains("messageId")
            );
            assert!(prompt.contains(t["classic"]["coordinatorId"].as_str().unwrap()));
        }
        if stage == "execute" {
            let coordinator = identity_field(&t["classic"], "coordinatorId")?.to_owned();
            assert!(classic::check_result_route(db, "p", id(t, "id")?, &[coordinator]).is_err());
            classic::check_result_route(
                db,
                "p",
                id(t, "id")?,
                &[id(&t["classic"], "reviewerId")?.to_owned()],
            )?;
        }
        let address = json!({"taskId":t["id"],"attemptId":a["id"]});
        let running = if stage == "review" {
            let claim = native::next(db, 8, Ok(&profiles()))?;
            let job = &claim["job"];
            assert_eq!(job["taskId"], t["id"], "{claim}");
            assert_eq!(job["projectOpinion"], true);
            assert_eq!(job["dutyReadOnly"], true);
            assert!(job.get("sessionId").is_none() && job["proposedSessionId"].is_string());
            let instructions = req(job, "title")?;
            assert!(
                instructions.contains(expected)
                    && instructions.contains("advisory")
                    && instructions.contains("code style")
            );
            assert!(!instructions.contains("DECISION pass"));
            assert!(!instructions.contains("For code, examine correctness"));
            if t["classic"]["reviewRoleConfigured"] == true && a["roleDescription"].is_string() {
                assert!(instructions.contains(req(a, "roleDescription")?));
            }
            if expected == "Examine variable names" {
                assert!(!instructions.contains("按需求和验收标准独立审查"));
            }
            work::task(db, "p", id(t, "id")?)?
        } else {
            work::task_action(db, "p", "task.claim", &address, None)?
        };
        work::settle(
            db,
            "p",
            &running,
            work::current_attempt(&running)?.clone(),
            "succeeded",
            result,
        )?;
        review::wake_idle(db, "p")?;
        Ok(())
    })
    .unwrap()
}

fn external_review(driver: &str) -> (Store, Value, ExternalJob) {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.fact(
        "a",
        3,
        "message.committed",
        "",
        json!({"messageId":"q","role":"user","content":"Check the patch"}),
    );
    st.fact(
        "a",
        4,
        "run.started",
        "r",
        json!({"inputMessageId":"q","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":driver,"name":driver,"enabled":true,"kind":driver,"executable":driver}}),false);
    st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
        "entity":{"id":"critic","name":"Critic","roleDescription":"Old assignment","registrationId":driver,"managerId":root["id"]}}),false);
    let team=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","enabled":true,"requestId":"setup","reviewerId":"critic","plannerId":root["id"]}),false)["classicTeam"].clone();
    let task=st.run_command(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"r","requestId":"go","title":"Check a file","memberId":team["workerIds"][0]}),true);
    finish_classic(&st, "execute", "Change whitespace", "Check a file");
    let j = claimed_external(&st.c, &st.s).unwrap().unwrap();
    (st, task, j)
}

#[test]
fn classic_external_reviewer_receives_evidence_without_peer_mail_or_authority() {
    let (st, task, j) = external_review("pi");
    assert!(j.prompt.contains("Change whitespace") && j.prompt.contains("advisory"));
    assert!(!j.vendor_execution && !j.network_access);
    assert_eq!(j.official_subagents, None);
    assert!(!j.prompt.contains("Old assignment") && !j.prompt.contains("Use project_mailbox"));
    st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"r","requestId":"q","type":"question","to":["critic"],"text":"Unrelated mail"}),true);
    assert!(external_inbox::offer_external_mail(&st.c, &st.s, &j)
        .unwrap()
        .is_empty());
    for action in [
        "message.recv",
        "message.send",
        "task.create",
        "task.review",
        "task.retry",
    ] {
        let err = external_message(
            &st.c,
            &st.s,
            "p",
            "critic",
            &j.attempt_id,
            json!({"action":action,"requestId":action}),
        )
        .unwrap_err();
        assert!(err.contains("independent report"), "{err}");
    }
    finish_external(&st.c, &st.s, &j, "succeeded", "See style issue.").unwrap();
    let receipt=st.run_command(json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"r","taskId":task["id"],"attemptId":task["attempts"][0]["id"]}),true);
    assert_eq!(receipt["reviewReport"]["text"], "See style issue.");
    assert_eq!(receipt["attempt"]["review"]["status"], "pending");
}

#[test]
fn independent_reviews_disable_supported_official_subagents() {
    for driver in ["codex", "dsh"] {
        let (_store, _task, job) = external_review(driver);
        assert_eq!(job.kind, driver);
        assert_eq!(job.official_subagents, Some(false));
        assert!(!job.vendor_execution && !job.network_access);
    }
}

#[test]
fn external_review_retry_waits_for_new_evidence_only_on_the_original_delivery() {
    for superseded in [false, true] {
        let (st, task, failed) = external_review("pi");
        finish_external(&st.c, &st.s, &failed, "failed", "Driver unavailable").unwrap();
        let delivery = json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"r",
            "taskId":task["id"],"attemptId":task["attempts"][0]["id"]});
        let read = || st.run_command(delivery.clone(), true);
        let decision = read()["attempt"]["review"]["decisionId"].clone();
        let retry = json!({"action":"task.retry","projectId":"p","requestId":"retry","scopeSessionId":"a",
            "taskId":failed.task_id,"attemptId":failed.attempt_id});
        if superseded {
            st.run_command(
                json!({"action":"task.review","projectId":"p","requestId":"cancel-review",
                "taskId":task["id"],"attemptId":delivery["attemptId"],"decisionId":decision,
                "decision":"revise","note":"Redo without whitespace changes"}),
                false,
            );
            let error = st.cmd(retry, false).unwrap_err();
            assert!(error
                .to_string()
                .contains("Review delivery is no longer pending"));
            assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
            continue;
        }
        let retried = st.run_command(retry, false);
        assert_eq!(read()["attempt"]["review"]["classicWaiting"], true);
        assert_eq!(retried["attempts"][0]["result"], "Driver unavailable");
        let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
        assert_ne!(job.attempt_id, failed.attempt_id);
        assert!(job.independent_report);
        finish_external(&st.c, &st.s, &job, "succeeded", "Second review").unwrap();
        let receipt = read();
        assert_eq!(receipt["reviewReport"]["text"], "Second review");
        assert_eq!(receipt["reviewReport"]["attemptId"], job.attempt_id);
        assert_eq!(receipt["attempt"]["review"]["decisionId"], decision);
        assert_eq!(receipt["attempt"]["review"]["status"], "pending");
        assert_eq!(retried["attempts"][1]["dutyReadOnly"], true);
    }
}

#[test]
fn retried_report_replaces_only_a_finished_review_notification() {
    for state in ["running", "reinspected", "finished", "queued"] {
        let running = matches!(state, "running" | "reinspected");
        let replace = matches!(state, "finished" | "running");
        let (st, delivery, job) = external_review("pi");
        finish_external(&st.c, &st.s, &job, "failed", "offline").unwrap();
        for (seq, run) in [(5, "plan"), (6, "r")] {
            st.fact("a", seq, "run.settled", run, json!({"outcome":"completed"}));
        }
        let notification = || {
            transaction(&st.c, &st.s, |db| {
                review::wake_idle(db, "p")?;
                let parent = work::task(db, "p", id(&delivery, "id")?)?;
                let review = &work::current_attempt(&parent)?["review"];
                work::task(db, "p", id(review, "wakeTaskId")?)
            })
            .unwrap()
        };
        let first = notification();
        assert_eq!(first["status"], "queued");
        let inspect = || {
            st.run_command(
                json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"inspect",
            "taskId":delivery["id"],"attemptId":delivery["attempts"][0]["id"]}),
                true,
            )
        };
        if state == "finished" {
            finish_direct(&st, &first, "succeeded", "Awaiting the retry");
        } else if running {
            transaction(&st.c, &st.s, |db| {
                work::task_action(db, "p", "task.claim", &json!({"taskId":first["id"],
                    "attemptId":first["attempts"][0]["id"],"targetSessionId":"a","runId":"inspect"}), None)
            }).unwrap();
            st.fact(
                "a",
                7,
                "run.started",
                "inspect",
                json!({"runtimeSnapshot":{"projectAssignment":true,"collaborationRole":"planner"}}),
            );
            assert_eq!(
                inspect()["attempt"]["review"]["inspectedBy"],
                first["memberId"]
            );
        }
        st.run_command(
            json!({"action":"task.retry","projectId":"p","requestId":"retry","scopeSessionId":"a",
            "taskId":job.task_id,"attemptId":job.attempt_id}),
            false,
        );
        let retried = claimed_external(&st.c, &st.s).unwrap().unwrap();
        finish_external(&st.c, &st.s, &retried, "succeeded", "Report now available").unwrap();
        if running {
            assert_eq!(notification()["id"], first["id"]);
            let source = transaction(&st.c, &st.s, |db| {
                review::session_request(db, "p", "a", "inspect")
            })
            .unwrap();
            assert_eq!(source.unwrap(), delivery["userRequest"]);
            if state == "reinspected" {
                assert_eq!(inspect()["reviewReport"]["text"], "Report now available");
            }
            finish_direct(&st, &first, "succeeded", "Awaiting a decision");
            st.fact(
                "a",
                8,
                "run.settled",
                "inspect",
                json!({"outcome":"completed"}),
            );
        }
        let current = notification();
        assert_eq!(
            current["status"],
            if state == "reinspected" {
                "succeeded"
            } else {
                "queued"
            }
        );
        assert_eq!(first["id"] != current["id"], replace);
        if replace {
            finish_direct(&st, &current, "succeeded", "No further action");
        }
        assert_eq!(notification()["id"], current["id"]);
        transaction(&st.c, &st.s, |db| {
            let tasks = work::tasks(db, "p")?;
            assert_eq!(tasks.iter().filter(|t| t["reviewWake"] == true).count(), if replace {2} else {1});
            let results: i64 = db.query_row(
                "SELECT count(*) FROM collab_events WHERE project='p' AND task=? AND type='message.sent' AND payload->>'$.type'='task.result'",
                [id(&delivery, "id")?], |r| r.get(0))?;
            assert_eq!(results, 1);
            Ok(())
        }).unwrap();
    }
}

#[test]
fn classic_worker_report_is_bound_to_the_formal_review_without_an_early_inbox_turn() {
    let st = Store::new();
    planner(&st, "a");
    activate(&st, "a");
    st.fact(
        "a",
        3,
        "message.committed",
        "",
        json!({"messageId":"q","role":"user","content":"Check the change"}),
    );
    st.fact(
        "a",
        4,
        "run.started",
        "r",
        json!({"inputMessageId":"q","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let team=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","enabled":true,"requestId":"setup"}),false)["classicTeam"].clone();
    st.run_command(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"r","requestId":"go","title":"Check a file","memberId":team["plannerId"]}),true);
    finish_classic(&st, "plan", "Plan for worker", "Check a file");
    transaction(&st.c,&st.s,|db|{
        let t=work::tasks(db,"p")?.into_iter().find(|t|t["classic"]["stage"]=="execute").unwrap();
        let a=work::current_attempt(&t)?;
        let running=work::task_action(db,"p","task.claim",&json!({"taskId":t["id"],"attemptId":a["id"]}),None)?;
        let v=json!({"messageId":"peer-report","type":"report","from":t["memberId"],"to":[team["reviewerId"]],"text":"separate style evidence"});
        let receipt=mail::publish(db,"p",&v,Some(id(&t,"id")?),Some(id(a,"id")?))?;
        assert_eq!(receipt["status"],"attached");
        for kind in ["answer","custom-report"] {
            let mut extra=v.clone();
            extra["messageId"]=json!(format!("extra-{kind}"));
            extra["type"]=json!(kind);
            assert_eq!(mail::publish(db,"p",&extra,Some(id(&t,"id")?),Some(id(a,"id")?))?["status"],"attached");
        }
        for ask in [json!({"type":"question"}),json!({"type":"answer","replyTo":"q"})] {
            assert!(classic::attach_material(db,"p",id(&t,"id")?,id(a,"id")?,id(&team,"reviewerId")?,&ask)?.is_none());
        }
        // The worker mistakenly threaded a delivery to D on a question to A.
        // A reference alone must not turn it into a reply or a waitable delivery.
        let worker=id(&t,"memberId")?;
        let reviewer=id(&team,"reviewerId")?;
        let owner=id(&t["classic"],"coordinatorId")?;
        let q=json!({"messageId":"ask-owner","type":"question","from":worker,"to":[owner],"text":"Which tone?"});
        let asked=mail::publish(db,"p",&q,Some(id(&t,"id")?),Some(id(a,"id")?))?;
        mail::command(db,"p",owner,"message.ack",&asked["deliveries"][0])?;
        let mut delivery=json!({"messageId":"for-audit","type":"delivery","from":worker,"to":[reviewer],"text":"draft","replyTo":"ask-owner"});
        let attached=mail::publish(db,"p",&delivery,Some(id(&t,"id")?),Some(id(a,"id")?))?;
        assert_eq!(attached["status"],"attached");
        let invalid=mail::command(db,"p",worker,"message.await",&json!({"sessionId":"c","runId":"c1","requestId":"wrong-wait","replyTo":"for-audit"})).unwrap_err();
        assert!(invalid.0.contains("final response"));
        assert!(mail::waiting(db,"p")?.is_empty());
        // An open question requires an answer before its owner can wait again.
        let owner_wait=json!({"sessionId":"a","runId":"r","requestId":"owner-awaits","replyTo":t["classic"]["orderId"]});
        assert_eq!(mail::command(db,"p",owner,"message.await",&owner_wait)?["ready"],false);
        assert_eq!(mail::command(db,"p",worker,"message.await",&json!({"sessionId":"c","runId":"c1","requestId":"waiting-for-owner","replyTo":"ask-owner"}))?["ready"],false);
        let owner_context=entities::context(db,"a",Some("r"))?;
        assert_eq!(owner_context["blockingClassicQuestion"],"ask-owner");
        let waiting_again=mail::command(db,"p",owner,"message.await",&owner_wait).unwrap_err();
        assert!(waiting_again.0.contains("ask-owner"));
        let response=json!({"messageId":"owner-response","type":"answer","from":owner,"to":[worker],"replyTo":"ask-owner","text":"Informal"});
        let replied=mail::publish(db,"p",&response,None,None)?;
        mail::command(db,"p",worker,"message.ack",&replied["deliveries"][0])?;
        mail::resolve_waits(db,"p")?;
        assert!(entities::context(db,"a",Some("r"))?["blockingClassicQuestion"].is_null());
        assert_eq!(mail::command(db,"p",owner,"message.await",&owner_wait)?["ready"],false);
        assert_eq!(mail::waiting(db,"p")?.len(),1);
        let original=json!({"messageId":"from-audit","type":"question","from":reviewer,"to":[worker],"text":"What changed?"});
        let received=mail::publish(db,"p",&original,None,None)?;
        mail::command(db,"p",worker,"message.ack",&received["deliveries"][0])?;
        delivery["replyTo"]=json!("from-audit");
        assert!(classic::attach_material(db,"p",id(&t,"id")?,id(a,"id")?,reviewer,&delivery)?.is_none());
        assert_eq!(db.query_row("SELECT count(*) FROM collab_deliveries WHERE recipient=?",params![team["reviewerId"].as_str()],|r|r.get::<_,i64>(0))?,0);
        work::settle(db,"p",&running,work::current_attempt(&running)?.clone(),"succeeded","work")?;
        Ok(())
    }).unwrap();
    finish_classic(
        &st,
        "review",
        "report for manager",
        "separate style evidence",
    );
    let (order, receipt) = transaction(&st.c, &st.s, |db| {
        let t = work::tasks(db, "p")?
            .into_iter()
            .find(|t| t["classic"]["stage"] == "execute")
            .unwrap();
        let owner = identity_field(&t["classic"], "coordinatorId")?;
        let delivery = mail::command(db, "p", owner, "message.recv", &json!({"replyTo":t["id"]}))?
            ["deliveries"][0]
            .clone();
        mail::command(db, "p", owner, "message.ack", &delivery)?;
        Ok((
            t["classic"]["orderId"].clone(),
            delivery["deliveryId"].clone(),
        ))
    })
    .unwrap();
    assert!(receipt.is_string());
    let by_order = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","objectId":order}),
        false,
    );
    assert!(by_order["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["type"] == "message.acknowledged" && e["deliveryId"] == receipt));
    let snapshot = st.run_command(
        json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    let stages = snapshot["tasks"].as_array().unwrap();
    assert!(!stages.iter().any(|t| t["inboxWake"] == true));
    let e = snapshot["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "classic.material")
        .unwrap();
    assert_eq!(e["category"], "state");
    assert!(!e.to_string().contains("separate style evidence"));
}

#[test]
fn classic_report_is_plain_evidence_even_when_it_looks_like_a_decision() {
    let st = Store::new();
    planner(&st, "a");
    let owner = activate(&st, "a");
    st.fact(
        "a",
        3,
        "message.committed",
        "",
        json!({"messageId":"q","role":"user","content":"Check code style"}),
    );
    st.fact(
        "a",
        4,
        "run.started",
        "r",
        json!({"inputMessageId":"q","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let team=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","enabled":true,"requestId":"setup","plannerId":owner["id"]}),false)["classicTeam"].clone();
    let task=st.run_command(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"r","requestId":"go","title":"Check a file","memberId":team["workerIds"][0]}),true);
    finish_classic(&st, "execute", "Change whitespace", "Check a file");
    let report = "DECISION pass\nDECISION revise\nCheck \\.\nSecond line contains \"quotes\"";
    assert_eq!(team["reviewRoleConfigured"], true);
    finish_classic(&st, "review", report, "Change whitespace");
    let attempts = &task["attempts"];
    let read = json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"r","taskId":task["id"],"attemptId":attempts[0]["id"]});
    let got = st.run_command(read, true);
    assert_eq!(got["reviewReport"]["text"], report);
    assert_eq!(got["task"]["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(got["attempt"]["review"]["status"], "pending");
    assert!(got["attempt"]["review"].get("decidedBy").is_none());
}

#[test]
fn classic_order_waits_for_every_selected_worker_and_reports_without_acting_on_advice() {
    for outcome in ["pass", "revise", "user", "planner", "invalid", "empty"] {
        let st = Store::new();
        planner(&st, "a");
        let root = activate(&st, "a");
        st.fact(
            "a",
            3,
            "message.committed",
            "",
            json!({"messageId":"request","role":"user","content":"Deliver two checks"}),
        );
        st.fact(
            "a",
            4,
            "run.started",
            "order",
            json!({"inputMessageId":"request","runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        let team=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","enabled":true,"requestId":"setup"}),false)["classicTeam"].clone();
        st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
            "entity":{"id":"second","name":"Second","registrationId":"native","managerId":root["id"]}}),false);
        let mut order = json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"order","requestId":"assign","title":"Verify both","memberId":team["plannerId"],"classicWorkerIds":[team["reviewerId"]]});
        assert!(st.cmd(order.clone(), true).is_err());
        order["classicWorkerIds"] = json!([team["workerIds"][0], "second"]);
        st.run_command(order, true);
        assert_eq!(project_context(&st, "a")["classicTeam"], team);
        st.fact(
            "a",
            5,
            "run.settled",
            "plan",
            json!({"outcome":"completed"}),
        );
        st.fact(
            "a",
            6,
            "run.settled",
            "order",
            json!({"outcome":"completed"}),
        );
        let snapshot = || {
            st.run_command(
                json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
                false,
            )
        };
        let count = |kind: &str| {
            snapshot()["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["type"] == kind)
                .count()
        };
        let wakes = || {
            snapshot()["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|t| t["reviewWake"] == true)
                .count()
        };
        finish_classic(&st, "plan", "Check separate parts", "second");
        finish_classic(&st, "execute", "Result A", "Check separate parts");
        finish_classic(&st, "execute", "Result B", "Check separate parts");
        finish_classic(
            &st,
            "review",
            r#"{"decision":"pass","note":"A passed"}"#,
            "Result A",
        );
        assert_eq!(wakes(), 0);
        assert_eq!(count("classic.reported"), 0);
        let answer = if outcome == "empty" {
            "   ".to_string()
        } else if outcome == "invalid" {
            "not a verdict".to_owned()
        } else {
            json!({"decision":outcome,"note":"What is the required threshold?"}).to_string()
        };
        finish_classic(&st, "review", &answer, "Result B");
        assert_eq!(wakes(), 1);
        assert_eq!(count("classic.reported"), usize::from(outcome != "empty"));
        assert_eq!(count("classic.escalated"), usize::from(outcome == "empty"));
        assert_eq!(count("attempt.reviewed"), 0);
        assert_eq!(count("classic.assigned"), 4);
        for event in snapshot()["events"].as_array().unwrap() {
            if event["type"] == "classic.assigned" {
                assert_eq!(event["category"], "state");
                assert!(event.get("senderId").is_none());
                assert!(event["payload"]["fromTaskId"].is_string());
                assert!(event["payload"]["sourceMemberId"].is_string());
                assert_eq!(event["payload"]["ownerId"], root["id"]);
            }
            if event["type"] == "classic.reported" {
                assert_eq!(event["category"], "state");
            }
        }
        assert_eq!(count("project.accepted"), 0);
    }
}

#[test]
fn classic_only_the_responsible_agent_can_request_a_revision_after_reading_the_report() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.fact(
        "a",
        3,
        "message.committed",
        "",
        json!({"messageId":"request","role":"user","content":"Deliver one short sentence"}),
    );
    st.fact(
        "a",
        4,
        "run.started",
        "order",
        json!({"inputMessageId":"request","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let configured=st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","enabled":true,"requestId":"setup"}),false);
    let team = &configured["classicTeam"];
    let start = json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"order","requestId":"assign","title":"Write the sentence","memberId":team["plannerId"]});
    let plan = st.run_command(start.clone(), true);
    assert_eq!(plan, st.run_command(start, true));
    assert_eq!(plan["classic"]["stage"], "plan");
    for role in [
        &team["workerIds"][0],
        &team["reviewerId"],
        &team["plannerId"],
    ] {
        let duplicate = json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"order",
            "requestId":format!("extra-{}",role.as_str().unwrap()),"title":"Do the same work again","memberId":role});
        assert!(
            matches!(st.cmd(duplicate, true),Err(Failure(reason)) if reason.contains("already covers") && reason.contains(plan["id"].as_str().unwrap()))
        );
    }
    assert_eq!(
        transaction(&st.c, &st.s, |db| work::tasks(db, "p"))
            .unwrap()
            .len(),
        1
    );
    st.fact(
        "a",
        5,
        "run.settled",
        "plan",
        json!({"outcome":"completed"}),
    );
    st.fact(
        "a",
        6,
        "run.settled",
        "order",
        json!({"outcome":"completed"}),
    );
    let all = || transaction(&st.c, &st.s, |db| work::tasks(db, "p")).unwrap();
    let finish =
        |stage: &str, result: &str, expected: &str| finish_classic(&st, stage, result, expected);
    finish(
        "plan",
        "One sentence. Acceptance criterion: end with a period.",
        "acceptance criteria",
    );
    assert!(all().iter().all(|t| t["memberId"] != root["id"]));
    finish("execute", "Not yet", "end with a period");
    let original = all()[1].clone();
    assert!(st.rejected(json!({"action":"task.review","projectId":"p","scopeSessionId":"a","taskId":original["id"],
        "attemptId":original["attempts"][0]["id"],"decisionId":original["attempts"][0]["review"]["decisionId"],"decision":"accept","requestId":"early"})));
    finish(
        "review",
        r#"{"decision":"revise","note":"Add the period"}"#,
        "Not yet",
    );
    let tasks = all();
    assert_eq!(tasks.iter().filter(|t| t["reviewWake"] == true).count(), 1);
    assert_eq!(tasks[1]["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(tasks[1]["attempts"][0]["review"]["status"], "pending");
    assert!(tasks[1]["attempts"][0]["review"].get("decidedBy").is_none());
    let wake = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    st.run_command(json!({"action":"native.bind","projectId":"p","sessionId":"a","runId":wake["runId"],"taskId":wake["taskId"],"attemptId":wake["attemptId"]}),true);
    let run = wake["runId"].as_str().unwrap();
    st.fact(
        "a",
        7,
        "message.committed",
        run,
        json!({"role":"system","messageId":"review-wake","content":"Review delivered work"}),
    );
    st.fact("a",8,"run.started",run,json!({"inputMessageId":"review-wake","runtimeSnapshot":{"collaborationRole":"planner","projectAssignment":true}}));
    let accept = json!({"action":"project.accept","projectId":"p","sessionId":"a","runId":run,"requestId":"all"});
    assert_eq!(st.run_command(accept.clone(), true)["accepted"], false);
    let first = &tasks[1]["attempts"][0];
    let read = json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":run,"taskId":tasks[1]["id"],"attemptId":first["id"]});
    let mut revise = read.clone();
    revise["action"] = json!("task.review");
    revise["requestId"] = json!("revise");
    revise["decisionId"] = first["review"]["decisionId"].clone();
    revise["decision"] = json!("revise");
    revise["note"] = json!("Add the period");
    assert!(st.cmd(revise.clone(), true).is_err());
    let inspected = st.run_command(read, true);
    assert_eq!(inspected["reviewReport"]["reviewerId"], team["reviewerId"]);
    assert!(inspected["reviewReport"]["text"]
        .as_str()
        .unwrap()
        .contains("Add the period"));
    st.run_command(revise, true);
    let revised = all();
    assert_eq!(revised[1]["attempts"][0]["review"]["decidedBy"], root["id"]);
    assert_eq!(
        revised[1]["attempts"][1]["revisionOf"],
        original["attempts"][0]["id"]
    );
    finish("execute", "Done.", "Add the period");
    finish("review", "Correct punctuation", "Done.");
    let tasks = all();
    assert_eq!(tasks.iter().filter(|t| t["reviewWake"] == true).count(), 1);
    assert_ne!(
        tasks[1]["attempts"][1]["review"]["classicReport"]["taskId"],
        first["review"]["classicReport"]["taskId"]
    );
    assert_ne!(
        tasks[2]["attempts"][0]["proposedSessionId"],
        tasks[4]["attempts"][0]["proposedSessionId"]
    );
    for (t, expected) in tasks[..2].iter().zip(["pending", "ready"]) {
        let a = work::current_attempt(t).unwrap();
        let read = json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":run,"taskId":t["id"],"attemptId":a["id"]});
        st.run_command(read.clone(), true);
        let mut cmd = read;
        cmd["action"] = json!("task.review");
        cmd["decision"] = json!("accept");
        cmd["decisionId"] = a["review"]["decisionId"].clone();
        cmd["note"] = json!("Checked against criteria");
        cmd["requestId"] = a["id"].clone();
        let decision = st.run_command(cmd, true);
        assert_eq!(decision["orderAcceptance"]["requiredCount"], 2);
        assert_eq!(decision["orderAcceptance"]["status"], expected);
    }
    let mut end = accept;
    end["requestId"] = json!("finished");
    let receipt = st.run_command(end.clone(), true);
    assert_eq!(receipt["accepted"], true);
    assert_eq!(receipt["requiredCount"], 2);
    assert_eq!(receipt, st.run_command(end, true));
    let snapshot = st.run_command(
        json!({"action":"project.snapshot","scopeSessionId":"a","projectId":"p"}),
        false,
    );
    let events = snapshot["events"].as_array().unwrap();
    let by_order=st.run_command(json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","objectId":tasks[0]["classic"]["orderId"]}),false);
    let indexed = by_order["events"].as_array().unwrap();
    assert!(indexed.iter().any(|e| e["type"] == "project.accepted"));
    for t in tasks.iter().filter(|t| t["classic"].is_object()) {
        assert!(indexed
            .iter()
            .any(|e| e["type"] == "task.created" && e["taskId"] == t["id"]));
    }
    for (kind, n) in [
        ("classic.assigned", 3),
        ("classic.reviewed", 2),
        ("classic.reported", 2),
        ("project.accepted", 1),
    ] {
        assert_eq!(
            events.iter().filter(|event| event["type"] == kind).count(),
            n,
            "{kind}"
        );
    }
}

#[test]
fn graph_preserves_nested_dual_edges_and_commits_visible_links_in_one_conversation() {
    let st = Store::new();
    planner(&st, "a");
    planner(&st, "b");
    let root = activate(&st, "a");
    assert_eq!(root["name"], "中心Agent");
    let view = |s: &str| {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":s}),
            false,
        )
    };
    let roles = json!({"id":"nested","name":"N","members":[
        {"id":"p","name":"owner","registrationId":"native","contacts":["w"],"canDelegate":true},
        {"id":"w","name":"worker","registrationId":"native","managerId":"p","contacts":["p"]},
        {"id":"r","name":"reviewer","registrationId":"native","contacts":["w"]},
        {"id":"t","name":"worker","registrationId":"native","managerId":"w"}
    ]});
    st.run_command(
        json!({"action":"template.save","entity":roles,"expectedRevision":0}),
        false,
    );
    st.run_command(
        json!({"action":"template.apply","scopeSessionId":"a","projectId":"p","requestId":"install",
        "templateId":"nested","templateRevision":1,"rememberAsDefault":false}),
        false,
    );
    let snapshot = view("a");
    let role = |key: &str| {
        snapshot["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["templateMemberKey"] == key)
            .unwrap()
    };
    let w = role("w");
    let p = role("p");
    let r = role("r");
    let edges = snapshot["teamRelations"].as_array().unwrap();
    assert_eq!(edges.iter().filter(|e| e["kind"] == "report").count(), 4);
    assert!(edges
        .iter()
        .any(|e| e["kind"] == "report" && e["from"] == w["id"] && e["to"] == p["id"]));
    assert_eq!(
        edges
            .iter()
            .filter(|e| e["kind"] == "contact" && e["mutual"] == true)
            .count(),
        1
    );
    assert!(edges
        .iter()
        .any(|e| e["from"] == r["id"] && e["to"] == w["id"] && e["mutual"] == false));
    let mut edit = json!({"action":"member.save","scopeSessionId":"a","projectId":"p","rememberAsDefault":false,
        "entity":w,"expectedRevision":w["revision"],"reciprocalContacts":[{"id":p["id"],"revision":p["revision"]}]});
    edit["entity"]["managerId"] = role("t")["id"].clone();
    edit["entity"]["contacts"] = json!([]);
    assert!(st.cmd(edit.clone(), false).is_err());
    edit["entity"]["managerId"] = r["id"].clone();
    edit["reciprocalContacts"][0]["revision"] = json!(0);
    assert!(st.cmd(edit.clone(), false).is_err());
    assert_eq!(view("a")["members"], snapshot["members"]);
    edit["reciprocalContacts"][0]["revision"] = p["revision"].clone();
    st.run_command(edit, false);
    let after = view("a");
    assert!(after["teamRelations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "report" && e["from"] == w["id"] && e["to"] == r["id"]));
    assert!(after["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == p["id"] && m["contacts"] == json!([])));
    assert_eq!(after["tasks"], json!([]));
    activate(&st, "b");
    assert_eq!(view("b")["members"].as_array().unwrap().len(), 1);
}

#[test]
fn classic_role_models_follow_selected_members_and_invalid_edits_roll_back() {
    let st = Store::new();
    planner(&st, "a");
    activate(&st, "a");
    let view = || {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
            false,
        )
    };
    let mut cmd = json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"default",
        "enabled":true,"roleModels":{"planner":"plan-profile","workers":["work-profile"],"reviewer":"review-profile"}});
    let team = st.run_command(cmd.clone(), false)["classicTeam"].clone();
    let before = view();
    assert_eq!(before["members"].as_array().unwrap().len(), 4);
    for (id, model) in [
        (&team["plannerId"], "plan-profile"),
        (&team["workerIds"][0], "work-profile"),
        (&team["reviewerId"], "review-profile"),
    ] {
        assert!(before["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == *id
                && m["model"] == model
                && m["contacts"].as_array().unwrap().len() == 2));
    }
    for key in ["plannerId", "workerIds", "reviewerId"] {
        cmd[key] = team[key].clone();
    }
    cmd["requestId"] = json!("bad");
    cmd["roleModels"] = json!({"planner":"other","workers":["one","two"]});
    assert!(st.cmd(cmd.clone(), false).is_err());
    assert_eq!(view()["members"], before["members"]);
    cmd["requestId"] = json!("clear");
    cmd["roleModels"] = json!({"workers":[""]});
    st.run_command(cmd, false);
    assert!(view()["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == team["workerIds"][0] && m["model"].is_null()));
}

#[test]
fn classic_installs_explicit_template_roles_and_projects_directional_permissions_in_one_chat() {
    let st = Store::new();
    planner(&st, "a");
    planner(&st, "b");
    let root = activate(&st, "a");
    let t = json!({"id":"t","name":"custom","members":[
        {"id":"b","name":"P","registrationId":"native","contacts":["c","d"],"canDelegate":true,"sendTypes":["progress"]},
        {"id":"c","name":"W","registrationId":"native","contacts":["b"]},
        {"id":"d","name":"R","registrationId":"native","contacts":[]}
    ]});
    st.run_command(
        json!({"action":"template.save","entity":t,"expectedRevision":0}),
        false,
    );
    let cmd = json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","enabled":true,"templateId":"t",
        "requestId":"setup","templateRevision":1,"plannerId":"b","reviewerId":"d","workerIds":["c"]});
    let snapshot = |s: &str| {
        st.run_command(
            json!({"action":"project.snapshot","scopeSessionId":s,"projectId":"p"}),
            false,
        )
    };
    for (field, val) in [
        ("plannerId", json!("gone")),
        ("templateRevision", json!(2)),
        ("workerIds", json!(["c", "c"])),
    ] {
        let mut bad = cmd.clone();
        bad[field] = val;
        assert!(st.cmd(bad, false).is_err());
        assert_eq!(snapshot("a")["members"].as_array().unwrap().len(), 1);
    }
    let applied = st.run_command(cmd.clone(), false);
    assert_eq!(st.run_command(cmd, false), applied);
    let view = snapshot("a");
    let roles = &applied["classicTeam"];
    let (b, c, d) = (
        &roles["plannerId"],
        &roles["workerIds"][0],
        &roles["reviewerId"],
    );
    assert_eq!(view["members"].as_array().unwrap().len(), 4);
    let route = |a: &Value, b: &Value, kind: &str| {
        view["teamRoutes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["from"] == *a && r["to"] == *b && r[kind] == true)
    };
    assert!(route(&root["id"], b, "delegate"));
    assert!(route(b, c, "delegate"));
    assert!(!route(b, c, "question"));
    assert!(route(c, b, "question"));
    assert!(!route(c, b, "delegate"));
    assert!(!route(b, d, "delegate"));
    assert!(!route(d, b, "question"));
    activate(&st, "b");
    assert_eq!(snapshot("b")["members"].as_array().unwrap().len(), 1);
}

#[test]
fn classic_preset_is_scoped_repeatable_and_keeps_the_user_team() {
    let st = Store::new();
    planner(&st, "a");
    planner(&st, "b");
    let root = activate(&st, "a");
    let command = json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","enabled":true,"requestId":"setup"});
    let result = st.run_command(command.clone(), false);
    assert_eq!(result, st.run_command(command.clone(), false));
    let mut same = command.clone();
    same["requestId"] = json!("repeat");
    assert_eq!(result, st.run_command(same, false));
    let team = &result["classicTeam"];
    assert_eq!(team["workerIds"].as_array().unwrap().len(), 1);
    assert_eq!(team["subagentLimit"], 3);
    assert_eq!(project_context(&st, "a")["classicTeam"], *team);
    activate(&st, "b");
    let snapshot = |s: &str| {
        st.run_command(
            json!({"action":"project.snapshot","scopeSessionId":s,"projectId":"p"}),
            false,
        )
    };
    assert_eq!(snapshot("a")["members"].as_array().unwrap().len(), 4);
    assert_eq!(snapshot("b")["members"].as_array().unwrap().len(), 1);
    let view = snapshot("a");
    let peers: Vec<_> = view["members"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["id"] != root["id"])
        .collect();
    for m in &peers {
        assert_eq!(m["managerId"], root["id"]);
        assert_eq!(m["contacts"].as_array().unwrap().len(), 2);
        for n in &peers {
            if m["id"] != n["id"] {
                assert!(entities::may_send(m, n, "question"));
                assert!(!entities::may_delegate(m, n));
            }
        }
    }
    let mut changed = command;
    changed["plannerId"] = root["id"].clone();
    changed["reviewerId"] = team["reviewerId"].clone();
    changed["workerIds"] = json!([team["reviewerId"]]);
    changed["requestId"] = json!("conflict");
    assert!(st.cmd(changed.clone(), false).is_err());
    changed["workerIds"] = team["workerIds"].clone();
    changed["requestId"] = json!("use-main");
    assert_eq!(
        st.run_command(changed.clone(), false)["classicTeam"]["plannerId"],
        root["id"]
    );
    changed["enabled"] = json!(false);
    changed["requestId"] = json!("off");
    st.run_command(changed, false);
    assert!(project_context(&st, "a").get("classicTeam").is_none());
    assert_eq!(snapshot("a")["members"].as_array().unwrap().len(), 4);
}
fn project_context(st: &Store, s: &str) -> Value {
    st.run_command(
        json!({"action":"project.context","sessionId":s,"runId":"plan"}),
        true,
    )
}
#[test]
fn local_rule_and_route_edits_do_not_publish_a_temporary_team() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
        "entity":{"id":"local","name":"Local","registrationId":"native","managerId":root["id"]}}),false);
    st.run_command(json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
        "entity":{"messageType":"plan.changed","reviewerId":"local","enabled":true}}),false);
    st.run_command(json!({"action":"rule.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
        "entity":{"id":"watch","name":"watch","targetId":"local","eventType":"message.sent","tag":"help","source":"event"}}),false);
    let snapshot = |s: &str| {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":s}),
            false,
        )
    };
    let a = snapshot("a");
    assert_eq!(a["reviewRoutes"].as_array().unwrap().len(), 1);
    assert_eq!(a["rules"].as_array().unwrap().len(), 1);
    planner(&st, "b");
    activate(&st, "b");
    let b = snapshot("b");
    assert_eq!(b["members"].as_array().unwrap().len(), 1);
    assert_eq!(b["reviewRoutes"], json!([]));
    assert_eq!(b["rules"], json!([]));
}

#[test]
fn activating_two_chats_shares_configuration_and_keeps_mail_work_rules_and_templates_local() {
    let st = Store::new();
    assert!(st
        .cmd(
            json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
            false
        )
        .is_err());
    planner(&st, "a");
    let a = activate(&st, "a");
    let mut worker = st.save("old-worker-id", "native", a["id"].as_str(), None);
    worker["name"] = json!("worker");
    let worker=st.run_command(json!({"action":"member.save","projectId":"p","expectedRevision":1,"scopeSessionId":"a","entity":worker}),false);
    let reviewer = st.save("reviewer", "native", a["id"].as_str(), None);
    let mut root = a.clone();
    root["canBroadcast"] = json!(true);
    root["contacts"] = json!([worker["id"]]);
    st.run_command(json!({"action":"member.save","projectId":"p","expectedRevision":1,"scopeSessionId":"a","entity":root}),false);
    let apply = |s: &str, request: &str| {
        st.run_command(
            json!({"action":"template.apply","projectId":"p","scopeSessionId":s,
        "templateId":"native-executor","templateRevision":1,"requestId":request}),
            false,
        )
    };
    let templated = apply("a", "ta");
    st.run_command(json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"entity":
        {"messageType":"plan.changed","reviewerId":reviewer["id"],"enabled":true}}),false);
    st.run_command(json!({"action":"rule.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"entity":{
        "id":"watch","name":"watch","targetId":worker["id"],"eventType":"message.sent","tag":"help","source":"event"}}),false);
    let send = |s: &str| {
        st.run_command(
            json!({"action":"message.send","projectId":"p","runId":"plan","sessionId":s,
        "subscribers":true,"tags":["help"],"requestId":"question","text":s}),
            true,
        )
    };
    send("a");
    let first_work = project_context(&st, "a")["tasks"][0]["id"].clone();
    planner(&st, "b");
    let b = activate(&st, "b");
    let context = project_context(&st, "b");
    let peers = context["members"].as_array().unwrap();
    assert_eq!(peers.len(), 4);
    assert!(context["tasks"].as_array().unwrap().is_empty());
    let target = peers.iter().find(|m| m["name"] == "worker").unwrap();
    assert_ne!(target["id"], worker["id"]);
    assert!(target.get("sessionId").is_none());
    assert_eq!(target["managerId"], b["id"]);
    assert_eq!(b["contacts"], json!([target["id"]]));
    assert_eq!(activate(&st, "b")["id"], b["id"]);
    let other_template = apply("b", "tb");
    assert_ne!(
        templated["members"][0]["id"],
        other_template["members"][0]["id"]
    );
    assert_eq!(
        apply("b", "tc")["members"][0]["id"],
        other_template["members"][0]["id"]
    );
    let sent = send("b");
    assert!(sent["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .all(|d| d["recipientId"] != "old-worker-id"));
    let conn = Connection::open(&st.c).unwrap();
    for (s, worker) in [
        ("a", "old-worker-id"),
        ("b", target["id"].as_str().unwrap()),
    ] {
        let text:String=conn.query_row("SELECT c.text FROM collab_deliveries d JOIN collab_events e USING(project,seq) JOIN collab_message_contents c ON c.project=e.project AND c.message=e.payload->>'$.messageId' WHERE d.recipient=?",[worker],|r|r.get(0)).unwrap();
        assert_eq!(text, s);
    }
    assert_eq!(
        project_context(&st, "b")["tasks"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        project_context(&st, "a")["tasks"].as_array().unwrap().len(),
        1
    );
    assert!(st.cmd(json!({"action":"task.create","projectId":"p","sessionId":"b","runId":"plan","memberId":target["id"],"requestId":"bad-dep","title":"bad","dependsOn":[first_work]}),true).is_err());
    let name_context=st.run_command(json!({"action":"task.create","projectId":"p","sessionId":"b","runId":"plan","member":"worker","requestId":"good","title":"current"}),true);
    assert_eq!(name_context["memberId"], target["id"]);
    assert!(st.cmd(json!({"action":"member.save","projectId":"p","scopeSessionId":"b","expectedRevision":1,"entity":worker}),false).is_err());
    assert!(st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"b","runId":"plan","to":["old-worker-id"],"requestId":"bad","text":"leak"}),true).is_err());
    let routes: Vec<Value> = json_rows(
        &conn,
        "SELECT data FROM collab_review_routes WHERE project='p'",
        [],
    )
    .unwrap();
    assert_eq!(routes.len(), 2);
    assert_ne!(routes[0]["reviewerId"], routes[1]["reviewerId"]);
    let prior = team_bus::page(&conn, "p", "a", 0, None, 100).unwrap();
    let current = team_bus::page(&conn, "p", "b", 0, None, 100).unwrap();
    for (page, session) in [(&prior, "a"), (&current, "b")] {
        let list = page["events"].as_array().unwrap();
        assert_eq!(list[0]["sequence"], 1);
        assert_eq!(
            list.iter().filter(|e| e["type"] == "message.sent").count(),
            1
        );
        let sent = list.iter().find(|e| e["type"] == "message.sent").unwrap();
        assert_eq!(sent["summary"], session);
        assert_eq!(sent["messageType"], sent["payload"]["type"]);
        assert_eq!(sent["recipientIds"], sent["payload"]["to"]);
        assert_eq!(
            &sent["senderId"],
            if session == "a" { &a["id"] } else { &b["id"] }
        );
        assert!(sent["createdAt"].is_string());
        assert!(list
            .iter()
            .all(|e| !matches!(e["type"].as_str(), Some("run.started" | "member.updated"))));
    }
    let tail = team_bus::page(&conn, "p", "a", 0, Some(i64::MAX), 1).unwrap();
    assert_eq!(tail["hasEarlierEvents"], true);
    assert_eq!(tail["events"][0]["sequence"], prior["throughSequence"]);
}

#[test]
fn bus_terms_match_any_literal_across_scope_fields_before_paging() {
    let st = Store::new();
    planner(&st, "a");
    let owner = activate(&st, "a");
    st.save("writer-agent", "native", opt(&owner, "id"), None);
    st.save("worker", "native", opt(&owner, "id"), None);
    let send = |who: &str, kind: &str, tag: &str, text: &str, request: &str| {
        st.run_command(
            json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan",
            "requestId":request,"to":[who],"type":kind,"tags":[tag],"text":text}),
            true,
        )["messageId"]
            .clone()
    };
    let object = send("writer-agent", "evidence", "plain", "ordinary", "one");
    let tag = send("worker", "evidence", "file.write", "ordinary", "two");
    let ty = send(
        "worker",
        "path.write.intent",
        "file.write",
        "ordinary",
        "three",
    );
    let full = send(
        "worker",
        "evidence",
        "plain",
        &("先".repeat(170) + "ÉTAPE %_"),
        "four",
    );
    let legacy = send("worker", "evidence", "plain", "old preview", "five");
    let title = st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"job","memberId":"worker","title":"工单标题：Independent schedule"}),false);
    transaction(&st.c,&st.s,|db| {
        db.execute("UPDATE collab_events SET payload=json_set(payload,'$.text','Historical Inline') WHERE project='p' AND type='message.sent' AND payload->>'$.messageId'=?1",[legacy.as_str().unwrap()])?;
        db.execute("DELETE FROM collab_message_contents WHERE project='p' AND message=?1",[legacy.as_str().unwrap()])?;
        append(db,"p","file.write.finished",Some("worker"),None,None,&json!({"status":"completed"}))?;
        Ok(())
    }).unwrap();
    let query = |terms: Value, filters: Value| {
        let mut v =
            json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","terms":terms});
        v.as_object_mut()
            .unwrap()
            .extend(filters.as_object().unwrap().clone());
        st.run_command(v, false)
    };
    let events = |v: &Value| v["events"].as_array().unwrap().clone();
    let joined = query(json!(["  WRITE   étape", "missing"]), json!({}));
    assert_eq!(joined["termsApplied"], true);
    let rows = events(&joined);
    let ids: Vec<_> = rows
        .iter()
        .filter_map(|e| e["messageId"].as_str())
        .collect();
    for id in [&object, &tag, &ty, &full] {
        assert_eq!(ids.iter().filter(|v| Some(**v) == id.as_str()).count(), 1);
    }
    assert_eq!(
        rows.iter()
            .filter(|e| e["type"] == "file.write.finished")
            .count(),
        1
    );
    let state = query(json!(["write"]), json!({"category":"state"}));
    assert_eq!(events(&state).len(), 1);
    assert_eq!(state["events"][0]["type"], "file.write.finished");
    let before = state["throughSequence"].as_i64().unwrap();
    let page = query(
        json!(["WRITE", "ÉTAPE"]),
        json!({"beforeSequence":before,"limit":1}),
    );
    assert_eq!(page["events"][0]["messageId"], full);
    assert_eq!(page["hasEarlierEvents"], true);
    let earlier = query(
        json!(["WRITE"]),
        json!({"beforeSequence":page["throughSequence"],"limit":1}),
    );
    assert_eq!(earlier["events"][0]["messageId"], ty);
    assert!(events(&query(json!(["write"]), json!({"tag":"wri"}))).is_empty());
    assert!(events(&query(json!(["write"]), json!({"scopeSessionId":"b"}))).is_empty());
    assert_eq!(
        query(json!(["%_"]), json!({}))["events"][0]["messageId"],
        full
    );
    assert_eq!(
        query(json!(["historical"]), json!({}))["events"][0]["messageId"],
        legacy
    );
    assert!(events(&query(json!(["独立", "SCHEDULE"]), json!({})))
        .iter()
        .any(|e| e["taskId"] == title["id"]));
    let blank = query(json!([" ", "\t"]), json!({}));
    assert!(blank.get("termsApplied").is_none());
    assert_eq!(
        blank,
        st.run_command(
            json!({"action":"bus.query","projectId":"p","scopeSessionId":"a"}),
            false
        )
    );
}

#[test]
fn scoped_snapshot_counts_retained_bus_rows_independently_of_cursor_and_pages() {
    let st = Store::new();
    let snapshot = |scope| {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":scope}),
            false,
        )
    };
    assert_eq!(snapshot("a")["busEventCount"], 0);
    let db = Connection::open(&st.c).unwrap();
    // Pre-existing scoped rows can have gaps and need no per-object index to count.
    db.execute_batch(
        "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<105)
         INSERT INTO collab_session_bus(project,session,seq,audit_seq,type,payload,at)
         SELECT 'p','a',n,n,'legacy.sample','{}','2026-12-01' FROM seq WHERE n NOT IN(2,51);
         INSERT INTO collab_session_bus(project,session,seq,audit_seq,type,payload,at)
         VALUES('p','b',44,106,'legacy.sample','{}','2026-12-01');",
    )
    .unwrap();
    let latest = snapshot("a");
    assert_eq!(latest["events"].as_array().unwrap().len(), 100);
    assert_eq!(latest["hasEarlierEvents"], true);
    assert_eq!(latest["throughSequence"], 105);
    assert_eq!(latest["busEventCount"], 103);
    let before = latest["events"][0]["sequence"].as_i64().unwrap();
    let older = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","beforeSequence":before}),
        false,
    );
    assert_eq!(older["events"].as_array().unwrap().len(), 3);
    let unmatched = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","tag":"missing"}),
        false,
    );
    assert!(unmatched["events"].as_array().unwrap().is_empty());
    assert_eq!(snapshot("a")["busEventCount"], 103);
    assert_eq!(snapshot("b")["busEventCount"], 1);
    db.execute(
        "DELETE FROM collab_session_bus WHERE project='p' AND session='a' AND seq=1",
        [],
    )
    .unwrap();
    let changed = snapshot("a");
    assert_eq!(changed["throughSequence"], latest["throughSequence"]);
    assert_eq!(changed["events"], latest["events"]);
    assert_eq!(changed["busEventCount"], 102);
    assert_ne!(changed["snapshotRevision"], latest["snapshotRevision"]);
}

#[test]
fn concurrent_activation_preserves_explicit_empty_team_and_per_session_source_receipts() {
    let st = Store::new();
    planner(&st, "a");
    let a = activate(&st, "a");
    let mut a = a;
    a["name"] = json!("Coordinator");
    st.run_command(json!({"action":"member.save","projectId":"p","expectedRevision":1,"entity":a,"scopeSessionId":"a"}),false);
    planner(&st, "b");
    std::thread::scope(|scope| {
        let x = scope.spawn(|| activate(&st, "b"));
        let y = scope.spawn(|| activate(&st, "b"));
        assert_eq!(x.join().unwrap()["id"], y.join().unwrap()["id"]);
    });
    let ctx = project_context(&st, "b");
    assert_eq!(ctx["members"].as_array().unwrap().len(), 1);
    assert_eq!(ctx["members"][0]["name"], "Coordinator");
    let inject = |s: &str| {
        st.run_command(json!({"action":"source.ingest","projectId":"p","scopeSessionId":s,"requestId":"shared-request","source":"issues","sourceId":"issue-7","text":s}),false)
    };
    for s in ["a", "b"] {
        let saved = inject(s);
        assert_eq!(saved, inject(s));
    }
    let mut db = Connection::open(&st.c).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    for s in ["a", "b"] {
        let v = team_bus::page(&db, "p", s, 0, None, 10).unwrap();
        assert_eq!(v["events"][0]["summary"], s);
        assert_eq!(v["events"][0]["sequence"], 1);
    }
    let old_head = seq(&db, "p").unwrap();
    let tx = db.transaction().unwrap();
    tx.execute("DELETE FROM session_catalog WHERE session_id='a'", [])
        .unwrap();
    tx.commit().unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM collab_session_bus WHERE session='a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    let b = team_bus::page(&db, "p", "b", 0, None, 10).unwrap();
    assert_eq!(b["events"][0]["summary"], "b");
    assert!(seq(&db, "p").unwrap() >= old_head);
    assert_eq!(db.query_row("SELECT count(*) FROM collab_events WHERE type='source.received' AND json_extract(payload,'$.text')='a'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[test]
fn deleting_owned_team_preserves_long_parent_and_assigned_child_identities() {
    let st = Store::new();
    let db = Connection::open(&st.c).unwrap();
    let journal = Connection::open(&st.s).unwrap();
    let parent = format!("session:{}", "主会话".repeat(45));
    let child = format!("session:{}", "成员会话".repeat(38));
    for session in [&parent, &child] {
        db.execute(
            "INSERT INTO session_catalog VALUES(?, 'Team', 'p','[]',NULL,'1','1')",
            [session],
        )
        .unwrap();
        journal
            .execute("INSERT INTO sessions VALUES(?, 'Team',NULL,'1')", [session])
            .unwrap();
    }
    planner(&st, &parent);
    let owner = activate(&st, &parent);
    st.save("worker", "native", owner["id"].as_str(), None);
    let task = st.run_command(
        json!({"action":"task.create","projectId":"p","scopeSessionId":parent,
        "memberId":"worker","requestId":"dispatch","title":"Child task"}),
        false,
    );
    // A retried claim must honor the Session already proposed for this attempt.
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.proposedSessionId',?1) WHERE project='p' AND task=?2",
        params![child, task["id"].as_str().unwrap()]).unwrap();
    let job = st.run_command(json!({"action":"native.next","capacity":1}), true)["job"].clone();
    assert_eq!(job["proposedSessionId"], child);
    st.run_command(
        json!({"action":"native.bind","projectId":"p","taskId":task["id"],
        "attemptId":job["attemptId"],"sessionId":child,"runId":job["runId"]}),
        true,
    );
    st.run_command(
        json!({"action":"native.fail","projectId":"p","taskId":task["id"],
        "attemptId":job["attemptId"],"result":"test worker finished with an error"}),
        true,
    );
    let children = session_delete::check_session_delete(&db, std::slice::from_ref(&parent), &st.s)
        .expect("an owned terminal assignment should be removable");
    assert_eq!(children, vec![child.clone()]);

    let mut catalog = crate::conversation_catalog::ConversationCatalog::load(&st.c).unwrap();
    catalog
        .finish_session_deletion(&st.c, &[parent.clone(), child.clone()], None)
        .unwrap();
    assert!(catalog.session(&parent).is_none() && catalog.session(&child).is_none());
    assert!(catalog.session("b").is_some());
    assert!(!db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE id=?)",
            [task["id"].as_str().unwrap()],
            |row| row.get::<_, bool>(0)
        )
        .unwrap());
}

#[test]
fn deleting_owned_team_removes_its_native_child_and_preserves_manual_bindings_and_other_chats() {
    let st = Store::new();
    planner(&st, "a");
    let a = activate(&st, "a");
    let db = Connection::open(&st.c).unwrap();
    let journal = Connection::open(&st.s).unwrap();
    let register_session = |s: &str| {
        db.execute(
            "INSERT INTO session_catalog VALUES(?, 'Worker', 'p','[]',NULL,'1','1')",
            [s],
        )
        .unwrap();
        journal
            .execute("INSERT INTO sessions VALUES(?, 'Worker',NULL,'1')", [s])
            .unwrap();
    };
    register_session("manual");
    st.save("manual-worker", "native", a["id"].as_str(), Some("manual"));
    st.save("disposable-worker", "native", a["id"].as_str(), None);
    let dispatch = |s: &str, worker: &str| {
        st.run_command(
            json!({"action":"task.create","projectId":"p","scopeSessionId":s,
        "memberId":worker,"requestId":"dispatch","title":format!("private task for {s}")}),
            false,
        )
    };
    let a_task = dispatch("a", "disposable-worker");
    let a_id = id(&a_task, "id").unwrap();
    assert_eq!(a_task["ownerSessionId"], "a");
    let check = || session_delete::check_session_delete(&db, &["a".to_owned()], &st.s);
    assert!(check().unwrap_err().contains("queued"));
    let job = st.run_command(json!({"action":"native.next","capacity":1}), true)["job"].clone();
    let child = id(&job, "proposedSessionId").unwrap();
    register_session(child);
    st.run_command(json!({"action":"native.bind","projectId":"p","taskId":a_id,"attemptId":job["attemptId"],"sessionId":child,"runId":job["runId"]}),true);
    st.fact(
        child,
        1,
        "run.started",
        id(&job, "runId").unwrap(),
        json!({"inputMessageId":"task-input","runtimeSnapshot":{"projectAssignment":true}}),
    );
    transaction(&st.c, &st.s, |db| {
        let t = work::task(db, "p", a_id)?;
        work::set_status(
            db,
            "p",
            &t,
            work::current_attempt(&t)?.clone(),
            "cancelled",
            &json!({}),
        )
    })
    .unwrap();
    planner(&st, "b");
    activate(&st, "b");
    let b_ctx = project_context(&st, "b");
    let b_worker = b_ctx["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "disposable-worker")
        .unwrap();
    let b_task = dispatch("b", id(b_worker, "id").unwrap());
    let b_id = id(&b_task, "id").unwrap();
    let attempt_id = id(&job, "attemptId").unwrap();
    db.execute(
        "INSERT INTO collab_execution_activity VALUES('p',?,1,?, '2026-12-03')",
        params![attempt_id, json!({"text":"a-private-activity"}).to_string()],
    )
    .unwrap();
    // Legacy revocation and template receipts kept their owner solely in the payload.
    db.execute("INSERT INTO collab_pairings(id,project,member,task,attempt,code_hash,code_expires) VALUES('pair-a','p','disposable-worker',?,?,'fixture-hash',1)",params![a_id,attempt_id]).unwrap();
    db.execute("INSERT INTO collab_events SELECT 'p',max(seq)+1,'pairing.revoked',NULL,NULL,NULL,?, '1' FROM collab_events WHERE project='p'",[json!({"pairingId":"pair-a"}).to_string()]).unwrap();
    db.execute(
        "INSERT INTO collab_receipts VALUES('p','@user','old-template',?,?)",
        params![
            json!({"action":"template.apply"}).to_string(),
            json!({"members":[{"id":"disposable-worker"}]}).to_string()
        ],
    )
    .unwrap();
    let before = team_bus::page(&db, "p", "b", 0, None, 100).unwrap();
    let bus = team_bus::page(&db, "p", "a", 0, None, 100).unwrap();
    let running = bus["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "attempt.running")
        .unwrap();
    assert_eq!(running["fromStatus"], "queued");
    assert_eq!(running["toStatus"], "running");
    assert_eq!(running["memberId"], "disposable-worker");
    assert!(running["createdAt"].is_string());

    // A surviving task referencing private work blocks the entire cleanup.
    db.execute(
        "UPDATE collab_tasks SET data=json_set(data,'$.dependsOn',json_array(?)) WHERE id=?",
        params![a_id, b_id],
    )
    .unwrap();
    let b_worker_id = id(b_worker, "id").unwrap();
    db.execute("UPDATE collab_members SET data=json_set(data,'$.contacts',json_array('disposable-worker')) WHERE id=?", [b_worker_id]).unwrap();
    let blocked = check().unwrap_err();
    assert!(
        blocked.contains(b_id) && blocked.contains(b_worker_id),
        "{blocked}"
    );
    db.execute(
        "UPDATE collab_members SET data=json_set(data,'$.contacts',json_array()) WHERE id=?",
        [b_worker_id],
    )
    .unwrap();
    db.execute(
        "UPDATE collab_tasks SET data=json_remove(data,'$.dependsOn') WHERE id=?",
        [b_id],
    )
    .unwrap();
    // Human inputs on an automatically provisioned child also require separate handling.
    st.fact(
        child,
        2,
        "input.queued",
        "",
        json!({"commandId":"user-command"}),
    );
    assert!(check().unwrap_err().contains(child));
    journal
        .execute(
            "DELETE FROM session_events WHERE session_id=? AND sequence=2",
            [child],
        )
        .unwrap();
    assert_eq!(check().unwrap(), vec![child.to_owned()]);

    let mut catalog = crate::conversation_catalog::ConversationCatalog::load(&st.c).unwrap();
    catalog
        .finish_session_deletion(&st.c, &["a".to_owned(), child.to_owned()], None)
        .unwrap();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM collab_members WHERE json_extract(data,'$.ownerSessionId')='a' OR id IN ('manual-worker','disposable-worker')"),0);
    assert_eq!(
        count("SELECT count(*) FROM collab_tasks WHERE json_extract(data,'$.ownerSessionId')='a'"),
        0
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM collab_receipts WHERE json_extract(body,'$.scopeSessionId')='a'"
        ),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_session_bus WHERE session='a'"),
        0
    );
    assert_eq!(count("SELECT count(*) FROM collab_execution_activity"), 0);
    assert_eq!(
        count("SELECT count(*) FROM collab_events WHERE instr(payload,'pair-a')>0"),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_receipts WHERE request='old-template'"),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_events WHERE instr(payload,'private task for a')>0"),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_team_defaults WHERE project='p'"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM session_catalog WHERE session_id IN ('b','manual')"),
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_tasks WHERE json_extract(data,'$.ownerSessionId')='b'"),
        1
    );
    assert_eq!(team_bus::page(&db, "p", "b", 0, None, 100).unwrap(), before);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM collab_attempts WHERE id=?",
            [id(&job, "attemptId").unwrap()],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(db
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |r| r.get::<_, bool>(0)
        )
        .unwrap());
}

#[test]
fn inheriting_a_temporarily_disabled_reviewer_preserves_the_gate_and_the_rest_of_the_team() {
    let st = Store::new();
    planner(&st, "a");
    let owner = activate(&st, "a");
    let mut reviewer = st.save("reviewer", "native", owner["id"].as_str(), None);
    st.save("recipient", "native", owner["id"].as_str(), None);
    st.run_command(json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,
        "entity":{"messageType":"plan.changed","reviewerId":"reviewer","enabled":true}}),false);
    reviewer["enabled"] = json!(false);
    st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":1,"entity":reviewer}),false);
    planner(&st, "b");
    let root = activate(&st, "b");
    let db = Connection::open(&st.c).unwrap();
    let b_members =
        crate::collaboration::team::members_for_root(&db, "p", id(&root, "id").unwrap()).unwrap();
    let recipient = b_members.iter().find(|m| m["name"] == "recipient").unwrap();
    let response=st.run_command(json!({"action":"message.send","requestId":"gated","projectId":"p","sessionId":"b","runId":"plan",
        "to":[recipient["id"]],"type":"plan.changed","text":"review before publishing"}),true);
    assert_eq!(response["status"], "invalidated");
    assert_eq!(response["deliveries"], json!([]));
    let all_routes = gate::routes(&db, "p").unwrap();
    assert_eq!(all_routes.len(), 2);
    assert!(all_routes.iter().all(|r| r["enabled"] == true));
}

#[test]
fn enabling_collaboration_during_a_normal_turn_prepares_only_future_turns() {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "run.started",
        "normal",
        json!({"runtimeSnapshot":{"collaborationRole":"general"}}),
    );
    st.fact(
        "a",
        2,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    assert_eq!(activate(&st, "a")["ownerSessionId"], "a");
    assert!(st
        .cmd(
            json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"normal"}),
            true
        )
        .is_err());
    st.fact(
        "a",
        3,
        "session.collaboration.updated",
        "",
        json!({"role":"general"}),
    );
    assert!(st
        .cmd(
            json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
            false
        )
        .is_err());
}

#[test]
fn directed_bus_has_one_body_scoped_read_only_detail_and_individual_receipts() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.save("first", "native", root["id"].as_str(), Some("b"));
    st.save("second", "native", root["id"].as_str(), None);
    let text = "长数据🦀".repeat(5000);
    let send = json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan","requestId":"first-send","to":["first","second"],"text":text,"type":"research.note","tags":["review-material"]});
    let one = st.run_command(send.clone(), true);
    assert_eq!(st.run_command(send, true), one);
    let d1 = &one["deliveries"][0]["deliveryId"];
    let list = |s: &str, field: &str, filter: Value| {
        let mut v = json!({"action":"bus.query","projectId":"p","scopeSessionId":s});
        v[field] = filter;
        st.run_command(v, false)
    };
    for (field, arg) in [
        ("objectId", one["messageId"].clone()),
        ("objectId", d1.clone()),
        ("objectId", json!("first")),
        ("messageType", json!("research.note")),
        ("tag", json!("review-material")),
    ] {
        let page = list("a", field, arg);
        assert_eq!(page["events"].as_array().unwrap().len(), 1);
        let event = &page["events"][0];
        assert_eq!(event["category"], "communication");
        assert_eq!(event["scopeSessionId"], "a");
        assert_eq!(event["observedBy"], "@host");
        assert!(event["summary"].as_str().unwrap().chars().count() <= 161);
        assert!(!event.to_string().contains(&text));
    }
    let detail = json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":one["messageId"]});
    let receipt = st.run_command(detail.clone(), false);
    assert_eq!(receipt["payload"]["text"], text);
    assert_eq!(receipt["deliveries"][0]["state"], "pending");
    let mut other = detail.clone();
    other["scopeSessionId"] = json!("b");
    assert!(st.cmd(other, false).is_err());
    st.run_command(
        json!({"action":"message.ack","projectId":"p","sessionId":"b","deliveryId":d1}),
        true,
    );
    let after = st.run_command(detail, false);
    assert_eq!(after["deliveries"][0]["state"], "accepted");
    assert_eq!(after["deliveries"][1]["state"], "pending");
    let db = Connection::open(&st.c).unwrap();
    for sql in [
        "SELECT payload FROM collab_events WHERE type='message.sent'",
        "SELECT payload FROM collab_session_bus WHERE type='message.sent'",
        "SELECT body FROM collab_receipts WHERE request='first-send'",
    ] {
        let value: String = db.query_row(sql, [], |r| r.get(0)).unwrap();
        assert!(!value.contains(&text));
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM collab_message_contents WHERE text=?",
            [&text],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    db.execute("DELETE FROM collab_routes WHERE member='first'", [])
        .unwrap();
    let audit = |id: &str| {
        st.run_command(
            json!({"action":"bus.routes.audit","projectId":"p","scopeSessionId":"a","memberId":id}),
            false,
        )
    };
    assert_eq!(
        audit("first")["routes"][0]["status"],
        "missing_registration"
    );
    assert_eq!(
        audit("unknown")["routes"][0]["status"],
        "source_member_missing"
    );
    assert!(st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan","requestId":"broken","to":["first"],"text":"unroutable"}),true).is_err());
}

#[test]
fn introduced_peer_accepts_only_the_active_task_question_and_its_correlated_reply() {
    let st = Store::new();
    planner(&st, "a");
    let coordinator = activate(&st, "a");
    st.save("worker", "native", opt(&coordinator, "id"), Some("b"));
    st.save("expert", "native", opt(&coordinator, "id"), None);
    let task=st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"work","memberId":"worker","title":"Check data","consult":[{"member":"expert","topic":"units"}]}), false);
    let a1 = task["attempts"][0]["id"].as_str().unwrap();
    let job = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    assert_eq!(job["attemptId"], a1);
    let from_worker = |v| {
        transaction(&st.c, &st.s, |db| {
            mail::external_command(db, "p", "worker", a1, &v)
        })
    };
    let from_expert = |v: &Value| {
        transaction(&st.c, &st.s, |db| {
            mail::command(db, "p", "expert", req(v, "action")?, v)
        })
    };
    let ask = json!({"action":"message.send","requestId":"units","to":["expert"],"type":"question","text":"Which unit?"});
    let sent = from_worker(ask.clone()).unwrap();
    assert_eq!(from_worker(ask).unwrap(), sent);
    let recv = json!({"action":"message.recv"});
    let inbox = from_expert(&recv).unwrap();
    assert_eq!(inbox["deliveries"][0]["messageId"], sent["messageId"]);
    assert_eq!(
        inbox["deliveries"][0]["replyWith"],
        json!({"action":"message.send","to":["worker"],"type":"answer","replyTo":sent["messageId"]})
    );
    let mut reply = json!({"action":"message.send","requestId":"answer","to":["worker"],"type":"answer","text":"kg"});
    assert!(from_expert(&reply).is_err());
    reply = inbox["deliveries"][0]["replyWith"].clone();
    reply["requestId"] = json!("answer");
    reply["text"] = json!("kg");
    let answer = from_expert(&reply).unwrap();
    assert_eq!(
        from_worker(recv.clone()).unwrap()["deliveries"][0]["messageId"],
        answer["messageId"]
    );
    assert!(from_worker(json!({"action":"task.create","requestId":"cross","memberId":"expert","title":"Do another task"})).is_err());
    let detail = json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":answer["messageId"]});
    assert_eq!(
        st.run_command(detail.clone(), false)["deliveries"][0]["state"],
        "pending"
    );
    transaction(&st.c, &st.s, |db| {
        let task = work::task(db, "p", id(&task, "id")?)?;
        work::settle(
            db,
            "p",
            &task,
            work::current_attempt(&task)?.clone(),
            "succeeded",
            "done",
        )
    })
    .unwrap();
    assert_eq!(
        st.run_command(detail, false)["deliveries"][0]["state"],
        "withdrawn"
    );
    assert!(from_expert(&recv).unwrap()["deliveries"]
        .as_array()
        .unwrap()
        .is_empty());
    reply["requestId"] = json!("late");
    assert!(from_expert(&reply).is_err());
}

#[test]
fn simultaneous_sends_keep_one_receipt_per_request_and_replay_in_committed_order() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.save("peer", "native", opt(&root, "id"), Some("b"));
    let start = std::sync::Barrier::new(4);
    let outputs = std::thread::scope(|threads| {
        let runs:Vec<_>=["same","same","left","right"].iter().map(|request|{
            let gate=&start;
            let st=&st;
            threads.spawn(move ||{gate.wait(); st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan","requestId":request,"text":request,"to":["peer"]}),true)})
        }).collect();
        runs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(outputs[0], outputs[1]);
    let page = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","messageType":"message"}),
        false,
    );
    let events = page["events"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    let mut sent: Vec<_> = outputs
        .iter()
        .map(|r| (r["sequence"].as_i64().unwrap(), r["messageId"].clone()))
        .collect();
    sent.sort_by_key(|r| r.0);
    sent.dedup();
    assert_eq!(
        sent,
        events
            .iter()
            .map(|e| (e["sequence"].as_i64().unwrap(), e["messageId"].clone()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        st.run_command(
            json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
            true
        )["deliveries"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn legacy_inline_mail_and_proven_assignment_rebuild_from_the_owned_source() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.save("worker", "native", opt(&root, "id"), Some("b"));
    let body = "legacy-text".repeat(300);
    let sent=st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan","to":["worker"],"text":body,"tags":["legacy"],"requestId":"send"}),true);
    let task=st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"legacy-job","memberId":"worker","title":"legacy work"}),false);
    let aid = id(&task["attempts"][0], "id").unwrap();
    let job = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    assert_eq!(job["attemptId"], aid);
    let result = "very long evidence".repeat(300);
    transaction(&st.c, &st.s, |db| {
        let task = work::task(db, "p", id(&task, "id")?)?;
        work::settle(
            db,
            "p",
            &task,
            work::current_attempt(&task)?.clone(),
            "succeeded",
            &result,
        )
    })
    .unwrap();
    let c = Connection::open(&st.c).unwrap();
    c.execute("UPDATE collab_events SET payload=json_set(payload,'$.text',?) WHERE project='p' AND type='message.sent' AND payload->>'$.messageId'=?",params![body,id(&sent,"messageId").unwrap()]).unwrap();
    c.execute("DELETE FROM collab_message_contents", [])
        .unwrap();
    c.execute("DELETE FROM collab_assignments", []).unwrap();
    c.execute("DELETE FROM collab_bus_keys", []).unwrap();
    c.execute(
        "DELETE FROM collab_migrations WHERE id='conversation-bus-index-v2'",
        [],
    )
    .unwrap();
    drop(c);
    let listed = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","tag":"legacy"}),
        false,
    );
    assert_eq!(listed["events"][0]["messageId"], sent["messageId"]);
    let detail=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":sent["messageId"]}),false);
    assert_eq!(detail["payload"]["text"], body);
    let q = json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","messageType":"task.created","objectId":aid});
    let entry = st.run_command(q.clone(), false)["events"][0].clone();
    let d=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","sequence":entry["sequence"]}),false);
    assert_eq!(d["deliveries"][0]["state"], "accepted");
    assert_eq!(d["deliveries"][0]["boundary"], "taskClaim");
    assert_eq!(st.run_command(q, false)["events"][0], entry);
    let overview = st.run_command(
        json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    assert!(!overview.to_string().contains(&result));
    let state=st.run_command(json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","category":"state","objectId":aid}),false);
    let done = state["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "attempt.succeeded")
        .unwrap();
    let detail=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","sequence":done["sequence"]}),false);
    assert_eq!(detail["result"]["text"], result);
}

#[test]
fn revision_dispatch_and_human_plan_wait_are_scoped_and_keep_the_original_cursors() {
    let st = Store::new();
    planner(&st, "a");
    let center = activate(&st, "a");
    st.save("worker", "native", opt(&center, "id"), Some("b"));
    let create = json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"plan","memberId":"worker","requestId":"first","title":"Measure"});
    let task = st.run_command(create, true);
    let a1 = id(&task["attempts"][0], "id").unwrap();
    assert_eq!(
        st.run_command(json!({"action":"native.next"}), true)["job"]["attemptId"],
        a1
    );
    transaction(&st.c, &st.s, |db| {
        let t = work::task(db, "p", id(&task, "id")?)?;
        work::settle(
            db,
            "p",
            &t,
            work::current_attempt(&t)?.clone(),
            "succeeded",
            "original evidence",
        )
    })
    .unwrap();
    let review=st.run_command(json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"plan","taskId":task["id"],"attemptId":a1}),true)["attempt"]["review"].clone();
    let redo = json!({"action":"task.review","projectId":"p","sessionId":"a","runId":"plan","requestId":"return","taskId":task["id"],"attemptId":a1,"decisionId":review["decisionId"],"decision":"revise","note":"Recheck units"});
    let next = st.run_command(redo.clone(), true);
    let a2 = id(&next["attempts"][1], "id").unwrap();
    let audit = Connection::open(&st.c).unwrap();
    let decoded=read_json(&audit,"SELECT payload FROM collab_events WHERE project='p' AND type='attempt.queued' AND attempt=?",[a2]).unwrap().unwrap();
    assert!(decoded.get("requestId").is_none());
    drop(audit);

    assert_eq!(st.run_command(redo, true), next);
    let lookup = |filter: Value| {
        let mut v = json!({"action":"bus.query","projectId":"p","scopeSessionId":"a"});
        v.as_object_mut()
            .unwrap()
            .extend(filter.as_object().unwrap().clone());
        st.run_command(v, false)["events"].clone()
    };
    assert_eq!(
        lookup(json!({"messageType":"task.created","objectId":"first"}))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let events = lookup(json!({"messageType":"task.reassigned","objectId":a1}));
    assert_eq!(events.as_array().unwrap().len(), 1);
    let e = &events[0];
    assert_eq!(e["senderId"], center["id"]);
    assert_eq!(e["recipientIds"], json!(["worker"]));
    assert_eq!(e["attemptId"], a2);
    assert_eq!(e["payload"]["previousAttemptId"], a1);
    assert_eq!(e["payload"]["decisionId"], review["decisionId"]);
    assert_eq!(e["payload"]["requestId"], "return");
    let open = || {
        st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","eventRef":e["eventRef"]}),false)
    };
    assert_eq!(open()["deliveries"][0]["state"], "pending");
    assert_eq!(
        lookup(json!({"objectId":e["eventRef"]}))[0]["sequence"],
        e["sequence"]
    );
    assert!(st.cmd(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"b","eventRef":e["eventRef"]}),false).is_err());
    assert_eq!(
        st.run_command(json!({"action":"native.next"}), true)["job"]["attemptId"],
        a2
    );
    assert_eq!(open()["deliveries"][0]["state"], "accepted");
    st.fact(
        "a",
        3,
        "plan.published",
        "plan",
        json!({"planId":"P42","revision":2,"title":"Lengthy source contents are private"}),
    );
    st.fact(
        "a",
        4,
        "run.waiting",
        "plan",
        json!({"reason":"plan","detail":"Lengthy source contents are private"}),
    );
    Connection::open(&st.s).unwrap().execute("UPDATE session_events SET occurred_at='1796466954301' WHERE session_id='a' AND sequence=4",[]).unwrap();
    st.run_command(
        json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    let waiting = lookup(json!({"objectId":"P42"}));
    assert_eq!(waiting[0]["createdAt"], "2026-12-05T10:35:54.301Z");
    assert_eq!(waiting[0]["toStatus"], "awaitingUser");
    assert_eq!(waiting[0]["payload"]["sourceSessionId"], "a");
    assert!(!waiting.to_string().contains("Lengthy source"));
    st.fact(
        "a",
        5,
        "plan.confirmed",
        "plan",
        json!({"planId":"P42","revision":2}),
    );
    st.run_command(
        json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    assert_eq!(
        lookup(json!({"objectId":"P42"}))[1]["toStatus"],
        "confirmed"
    );
    // Recreate the previous release's omitted rows while retaining their raw source facts.
    let db = Connection::open(&st.c).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON; DROP TRIGGER collab_drop_bus_audit;")
        .unwrap();
    db.execute("DELETE FROM collab_session_bus WHERE type='attempt.review.inspected' OR (type='attempt.queued' AND attempt=?)",[a2]).unwrap();
    db.execute("DELETE FROM collab_assignments WHERE attempt=?", [a2])
        .unwrap();
    db.execute("UPDATE collab_events SET payload=json_object('previousAttemptId',?,'fromStatus','queued') WHERE type='attempt.queued' AND attempt=?",params![a1,a2]).unwrap();
    db.execute("DELETE FROM collab_migrations WHERE id IN ('conversation-workflow-gaps-v1','conversation-command-links-v2')",[]).unwrap();
    let before: i64 = db
        .query_row(
            "SELECT max(seq) FROM collab_session_bus WHERE session='a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let restored = open();
    assert!(restored["event"]["sequence"].as_i64().unwrap() > before);
    assert_eq!(restored["event"]["eventRef"], e["eventRef"]);
    assert_eq!(restored["event"]["payload"]["backfilled"], true);
    assert_eq!(restored["event"]["payload"]["requestId"], "return");
    assert_eq!(restored["deliveries"][0]["state"], "accepted");
    assert!(lookup(json!({"objectId":review["decisionId"]}))
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["type"] == "attempt.review.inspected"
            && item["payload"]["backfilled"] == true));
}

#[test]
#[ignore = "requires a checkpointed catalog/session pair with historical workflow gaps; opens an isolated copy"]
fn replay_checkpointed_workflow_gap_fixture() {
    use std::env;
    let fixture = std::path::PathBuf::from(env::var("ACHBIT_COLLAB_FIXTURE").unwrap());
    let scope = env::var("ACHBIT_COLLAB_SCOPE").unwrap();
    let copy = tempfile::tempdir().unwrap();
    let c = copy.path().join("catalog.sqlite3");
    let s = copy.path().join("session.sqlite3");
    std::fs::copy(fixture.join("catalog.sqlite3"), &c).unwrap();
    std::fs::copy(fixture.join("session.sqlite3"), &s).unwrap();
    let base = Connection::open(&c).unwrap();
    let p: String = base
        .query_row(
            "SELECT project_id FROM session_catalog WHERE session_id=?",
            [&scope],
            |r| r.get(0),
        )
        .unwrap();
    let ids = |db: &Connection| max_keys(db, &p, &scope);
    let before = ids(&base);
    drop(base);
    let replay = || {
        transaction(&c,&s,|db|{
        let after=ids(db);assert!(after.starts_with(&before));
        let mut receipts=Vec::new();
        for pair in after.iter().skip(before.len()){
            let detail=dispatch(db,&json!({"action":"bus.detail","projectId":p,"scopeSessionId":scope,"sequence":pair[0]}),false)?;
            let event=&detail["event"];
            receipts.push(json!({"sequence":pair[0],"audit":pair[1],"eventRef":event["eventRef"],"type":event["type"],
                "messageType":event["messageType"],"taskId":event["taskId"],"attemptId":event["attemptId"],"previousAttemptId":event["payload"]["previousAttemptId"],
                "requestId":event["payload"]["requestId"],"backfilled":event["payload"]["backfilled"],"deliveries":detail["deliveries"]}));
        }
        Ok(json!({"preserved":before.len(),"firstAssignmentRequest":dispatch(db,&json!({"action":"bus.detail","projectId":p,"scopeSessionId":scope,"sequence":1}),false)?["event"]["payload"]["requestId"],"recovered":receipts}))
    }).unwrap()
    };
    let report = replay();
    assert_eq!(report, replay());
    let records = report["recovered"].as_array().unwrap();
    assert!(records
        .iter()
        .any(|e| e["type"] == "attempt.review.inspected"));
    assert!(records.iter().any(|e| e["messageType"] == "task.reassigned"
        && e["previousAttemptId"].is_string()
        && e["requestId"].is_string()
        && e["deliveries"][0]["state"] == "accepted"));
    eprintln!("workflow_recovery_receipt={report}");
}
fn max_keys(db: &Connection, p: &str, scope: &str) -> Vec<Value> {
    json_rows(db,"SELECT json_array(seq,audit_seq,type) FROM collab_session_bus WHERE project=? AND session=? ORDER BY seq",params![p,scope]).unwrap()
}

#[test]
fn closing_a_worker_keeps_only_its_original_task_outcome_through_review_or_stop() {
    for (gate, stop) in [(false, false), (true, false), (false, true)] {
        let st = Store::new();
        st.fact(
            "a",
            1,
            "session.collaboration.updated",
            "",
            json!({"role":"planner"}),
        );
        st.fact(
            "a",
            2,
            "message.committed",
            "",
            json!({"messageId":"human","role":"user","content":"Check measurements"}),
        );
        st.fact(
            "a",
            3,
            "run.started",
            "plan",
            json!({"inputMessageId":"human","runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        let center = activate(&st, "a");
        st.save("worker", "native", opt(&center, "id"), Some("b"));
        st.save("reviewer", "native", opt(&center, "id"), None);
        let mut req = json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"plan","memberId":"worker","title":"measure","requestId":"job"});
        if gate {
            req["reviewerId"] = json!("reviewer");
        }
        let task = st.run_command(req, true);
        let aid = id(&task["attempts"][0], "id").unwrap();
        if !stop {
            assert_eq!(
                st.run_command(json!({"action":"native.next"}), true)["job"]["attemptId"],
                aid
            );
        }
        let noise=st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"b","to":[center["id"]],"text":"ordinary note","requestId":"note"}),true);
        st.run_command(json!({"action":"member.retire","projectId":"p","scopeSessionId":"a","memberId":"worker","requestId":"retire","policy":if stop{"stop"}else{"afterCurrent"},"expectedRevision":1}),false);
        let settle = |task_id: &str, result: &str| {
            transaction(&st.c, &st.s, |db| {
                let t = work::task(db, "p", task_id)?;
                work::settle(
                    db,
                    "p",
                    &t,
                    work::current_attempt(&t)?.clone(),
                    "succeeded",
                    result,
                )
            })
            .unwrap()
        };
        if !stop {
            settle(id(&task, "id").unwrap(), "owned result");
        }
        assert_eq!(st.run_command(json!({"action":"member.history","projectId":"p","scopeSessionId":"a","memberId":"worker"}),false)["member"]["lifecycle"],"retired");
        let recv = || {
            st.run_command(json!({"action":"message.recv","projectId":"p","sessionId":"a","runId":"plan","replyTo":task["id"]}),true)["deliveries"].clone()
        };
        if gate {
            assert_eq!(recv(), json!([]));
            let reviewer = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
            assert_eq!(reviewer["memberId"], "reviewer");
            assert!(reviewer["title"].as_str().unwrap().contains("owned result"));
            settle(id(&reviewer, "taskId").unwrap(), "review complete");
        }
        if gate {
            let inspection=st.run_command(json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"plan","taskId":task["id"],"attemptId":aid}),true);
            assert_eq!(inspection["attempt"]["review"]["inspectedBy"], center["id"]);
            let decision=st.run_command(json!({"action":"task.review","projectId":"p","sessionId":"a","runId":"plan","taskId":task["id"],"attemptId":aid,"requestId":"accept","decisionId":inspection["attempt"]["review"]["decisionId"],"decision":"accept","note":"checked"}),true);
            assert_eq!(decision["attempts"][0]["review"]["status"], "accepted");
        }
        let msgs = recv();
        assert_eq!(msgs.as_array().unwrap().len(), 1);
        assert_eq!(msgs[0]["resultRef"]["attemptId"], aid);
        assert_eq!(
            msgs[0]["outcome"],
            if stop { "cancelled" } else { "succeeded" }
        );
        let d = &msgs[0]["deliveryId"];
        assert_eq!(st.run_command(json!({"action":"message.ack","projectId":"p","sessionId":"a","runId":"plan","deliveryId":d}),true)["acknowledged"],true);
        assert!(recv().as_array().unwrap().is_empty());
        let note=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":noise["messageId"]}),false);
        assert_eq!(note["deliveries"][0]["state"], "withdrawn");
        assert!(st.cmd(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"plan","memberId":"worker","title":"later","requestId":"later"}),true).is_err());
        let db = Connection::open(&st.c).unwrap();
        assert!(!terminal::retired_return(&db, "p", aid, "worker", "reviewer").unwrap());
    }
}

#[test]
fn scoped_summary_exposes_bounded_public_diagnostics_and_completed_findings() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.save("worker", "native", opt(&root, "id"), Some("b"));
    let create = |key| {
        st.run_command(
            json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":key,"memberId":"worker","title":key}),
            false,
        )
    };
    let failed = create("original-diagnostic");
    let normal = create("normal-delivery");
    let investigation = create("investigation");
    let diagnostic = format!("{}private diagnostic suffix", "诊".repeat(162));
    let conclusion = format!("{}full finding suffix", "证".repeat(165));
    let receipt = transaction(&st.c, &st.s, |db| {
        db.execute("UPDATE collab_tasks SET data=json_set(data,'$.supervises',json(?)) WHERE project=? AND id=?",
            params![json!({"taskId":failed["id"],"attemptId":failed["attempts"][0]["id"],"memberId":"worker"}).to_string(),
                "p",id(&investigation,"id")?])?;
        for (task, status, result) in [
            (&failed, "failed", diagnostic.as_str()),
            (&normal, "succeeded", "regular business delivery"),
            (&investigation, "succeeded", conclusion.as_str()),
        ] {
            db.execute("UPDATE collab_attempts SET status=?1,data=json_set(data,'$.status',?1,'$.result',?2) WHERE project=?3 AND task=?4",
                params![status,result,"p",id(task,"id")?])?;
        }
        scoped_view::snapshot(db, "p", "a")
    })
    .unwrap();
    let by_id = |task: &Value| {
        &receipt["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == task["id"])
            .unwrap()["attempts"][0]
    };
    assert_eq!(by_id(&failed)["outcomePreview"], "诊".repeat(160));
    assert_eq!(by_id(&investigation)["outcomePreview"], "证".repeat(160));
    assert!(by_id(&normal).get("outcomePreview").is_none());
    assert!(by_id(&failed).get("result").is_none());
    assert!(!receipt.to_string().contains("full finding suffix"));
}

#[test]
fn failure_reviewer_templates_respect_user_configuration_and_session_identity() {
    let st = Store::new();
    planner(&st, "a");
    let lead = activate(&st, "a");
    let choose = |scope: &str, req: &str, fields: Value, internal: bool| {
        let mut args = json!({"action":"team.setFailureReviewer","requestId":req,"projectId":"p"});
        if internal {
            args["sessionId"] = json!(scope);
            args["runId"] = json!("plan");
        } else {
            args["scopeSessionId"] = json!(scope);
        }
        args.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        st.cmd(args, internal)
    };
    let role = json!({"templateId":"native-executor","roleId":"executor"});
    assert!(choose("a", "disabled", role.clone(), true).is_err());
    st.run_command(json!({"action":"team.setCustomizationPolicy","projectId":"p","scopeSessionId":"a","requestId":"enable","enabled":true}),false);
    let created = choose("a", "create", role.clone(), true).unwrap();
    assert_eq!(created["source"], "coordinator");
    assert_eq!(choose("a", "reuse", role.clone(), true).unwrap(), created);
    let prior = st.save("user-specialist", "native", lead["id"].as_str(), None);
    let snapshot = || {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
            false,
        )
    };
    assert!(snapshot()["failureReviewerCandidates"]
        .as_array()
        .unwrap()
        .contains(&prior["id"]));
    let user = choose("a", "pin", json!({"reviewerId":prior["id"]}), false).unwrap();
    assert_eq!(choose("a", "request-new", role, true).unwrap(), user);
    assert_eq!(user["source"], "user");
    let events = snapshot()["events"].as_array().unwrap().clone();
    assert_eq!(
        events
            .iter()
            .filter(|e| e["type"] == "team.failureReviewer.updated")
            .count(),
        2
    );
    let custom = json!({"id":"expert-team","name":"Expert team","failureReviewerRoleId":"expert","members":[{"id":"expert","name":"Diagnostician","registrationId":"native"}]});
    st.run_command(
        json!({"action":"template.save","expectedRevision":0,"entity":custom}),
        false,
    );
    st.run_command(json!({"action":"template.apply","projectId":"p","requestId":"use","scopeSessionId":"a","templateRevision":1,"templateId":"expert-team"}),false);
    assert_eq!(
        project_context(&st, "a")["failureReviewer"]["memberId"],
        prior["id"]
    );
    planner(&st, "b");
    let new_lead = activate(&st, "b");
    assert!(new_lead["failureReviewerId"].is_string());
    assert_ne!(new_lead["failureReviewerId"], prior["id"]);
    assert!(choose("b", "wrong-team", json!({"reviewerId":prior["id"]}), false).is_err());
    assert!(
        choose("a", "clear", json!({"reviewerId":null}), false).unwrap()["reviewerId"].is_null()
    );
    let next=st.run_command(json!({"action":"template.apply","requestId":"again","projectId":"p","scopeSessionId":"a","templateRevision":1,"templateId":"expert-team"}),false);
    assert_eq!(
        project_context(&st, "a")["failureReviewer"]["memberId"],
        next["members"][0]["id"]
    );
}

#[test]
fn concurrent_bus_messages_and_receipts_preserve_scope_and_cursors() {
    concurrent_bus_roundtrip(16);
}

#[test]
#[ignore = "manual load test: gated by correctness, not local wall time"]
fn stress_concurrent_bus_messages_and_receipts() {
    concurrent_bus_roundtrip(1000);
}

fn concurrent_bus_roundtrip(n: usize) {
    use std::{
        collections::HashSet,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Barrier,
        },
        thread,
        time::Instant,
    };
    // Exercise the actual Host read route. The generic Store helper intentionally
    // uses an immediate write transaction and would model a different workload.
    fn bus_read(st: &Store, command: Value) -> R<Value> {
        reader_snapshot::Query::user(req(&command, "action")?, false)
            .expect("user-visible bus query")
            .snapshot(&st.c, &st.s, &command)
    }
    let st = Arc::new(Store::new());
    planner(&st, "a");
    let owner = activate(&st, "a");
    planner(&st, "b");
    activate(&st, "b");
    for i in 0..4 {
        let session = format!("worker-session-{i}");
        Connection::open(&st.c)
            .unwrap()
            .execute(
                "INSERT INTO session_catalog VALUES(?1,?1,'p','[]',NULL,'1','1')",
                [&session],
            )
            .unwrap();
        Connection::open(&st.s)
            .unwrap()
            .execute("INSERT INTO sessions VALUES(?1,?1,NULL,'1')", [&session])
            .unwrap();
        st.save(
            &format!("worker-{i}"),
            "native",
            owner["id"].as_str(),
            Some(&session),
        );
    }
    let fetch = |st: &Store, scope: &str, after: i64, limit: i64| {
        bus_read(st, json!({"action":"bus.query","projectId":"p","scopeSessionId":scope,"afterSequence":after,"limit":limit})).unwrap()
    };
    for (key, value) in [
        ("limit", json!(0)),
        ("limit", json!(257)),
        ("afterSequence", json!(-1)),
        ("beforeSequence", json!(0)),
    ] {
        let mut cmd = json!({"action":"bus.query","projectId":"p","scopeSessionId":"a"});
        cmd[key] = value;
        assert!(bus_read(&st, cmd).is_err());
    }
    let first = fetch(&st, "a", 0, 256)["throughSequence"].as_i64().unwrap();
    let other = fetch(&st, "b", 0, 256);
    let gate = Arc::new(Barrier::new(6));
    let done = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let mut writers = vec![];
    for worker in 0..4 {
        let (st, gate) = (st.clone(), gate.clone());
        writers.push(thread::spawn(move || {
            let mut times=vec![]; let mut sent=vec![];
            gate.wait();
            for i in 0..n {
                let id=format!("audit-{worker}-{i}");
                let text=if i%50==0 { "长数据🦀".repeat(5000)+&id } else {id.clone()};
                let who=format!("worker-{worker}");
                let cmd=json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan",
                               "requestId":id,"to":[who],"type":"research.note","tags":["load"],"text":text});
                let t=Instant::now();
                let one=st.run_command(cmd.clone(),true);
                times.push(t.elapsed().as_micros());
                assert_eq!(one["deliveries"].as_array().unwrap().len(),1);
                assert_eq!(one["deliveries"][0]["to"],who);
                if i%4==0 {
                    let id=&one["deliveries"][0]["deliveryId"];
                    let ack=json!({"action":"message.ack","projectId":"p",
                                   "sessionId":format!("worker-session-{worker}"),"deliveryId":id});
                    st.run_command(ack.clone(),true);
                    st.run_command(ack,true);
                    let detail=bus_read(&st, json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":one["messageId"]})).unwrap();
                    assert_eq!(detail["deliveries"][0]["state"],"accepted");
                }
                if i%50==0 {
                    assert_eq!(st.run_command(cmd.clone(),true),one);
                    let mut changed=cmd; changed["text"]=json!("conflicting retry");
                    assert!(st.cmd(changed,true).is_err());
                    let detail=bus_read(&st, json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":one["messageId"]})).unwrap();
                    assert_eq!(detail["payload"]["text"],text);
                }
                sent.push((one["messageId"].as_str().unwrap().to_owned(),who));
            }
            (sent,times)
        }));
    }
    let (reader_st, reader_gate, reader_done) = (st.clone(), gate.clone(), done.clone());
    let reader = thread::spawn(move || {
        let mut cursor = first;
        let mut result = std::collections::HashMap::new();
        let mut pages = vec![];
        let mut acks = 0;
        reader_gate.wait();
        loop {
            let t = Instant::now();
            let page = fetch(&reader_st, "a", cursor, 25);
            pages.push(t.elapsed().as_micros());
            let events = page["events"].as_array().unwrap();
            for event in events {
                let seq = event["sequence"].as_i64().unwrap();
                assert_eq!(seq, cursor + 1);
                cursor = seq;
                if event["type"] == "message.acknowledged" {
                    acks += 1;
                }
                if event["type"] == "message.sent" {
                    let who = event["recipientIds"].as_array().unwrap();
                    assert_eq!(who.len(), 1);
                    assert!(event["payload"].get("text").is_none());
                    assert!(result
                        .insert(
                            event["messageId"].as_str().unwrap().to_owned(),
                            who[0].as_str().unwrap().to_owned()
                        )
                        .is_none());
                }
            }
            if events.is_empty() {
                if reader_done.load(Ordering::Acquire) {
                    let tail = fetch(&reader_st, "a", cursor, 1);
                    if tail["events"].as_array().unwrap().is_empty() {
                        break;
                    }
                }
                thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        (result, cursor, pages, acks)
    });
    gate.wait();
    let mut write_times = vec![];
    let mut sent = std::collections::HashMap::new();
    let joined: Vec<_> = writers.into_iter().map(|w| w.join()).collect();
    done.store(true, Ordering::Release);
    for result in joined {
        let (ids, times) = result.unwrap();
        write_times.extend(times);
        for (id, who) in ids {
            assert!(sent.insert(id, who).is_none());
        }
    }
    let (displayed, last, mut reads, acks) = reader.join().unwrap();
    let live = start.elapsed();
    assert_eq!(sent.len(), n * 4);
    assert_eq!(displayed, sent);
    assert_eq!(acks, n.div_ceil(4) * 4);
    assert_eq!(fetch(&st, "b", 0, 256), other);
    let mut before = last + 1;
    let mut seen = HashSet::new();
    while before > first + 1 {
        let page=bus_read(&st, json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","beforeSequence":before,"afterSequence":first,"limit":256})).unwrap();
        let events = page["events"].as_array().unwrap();
        assert!(!events.is_empty());
        for e in events {
            assert!(seen.insert(e["sequence"].as_i64().unwrap()));
        }
        before = events[0]["sequence"].as_i64().unwrap();
    }
    assert_eq!(seen.len() as i64, last - first);
    let reopened = Connection::open(&st.c).unwrap();
    assert_eq!(
        reopened
            .query_row(
                "SELECT count(*) FROM collab_message_contents WHERE text LIKE '%audit-%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        (n * 4) as i64
    );
    write_times.sort();
    reads.sort();
    let pct = |a: &[u128], p: usize| a[(a.len() - 1) * p / 100];
    println!(
        "AUDIT written={} bus_rows={} receipts={} elapsed_ms={} pages={} write_us[p50/p95/p99/max]={}/{}/{}/{} read_us[p50/p95/p99/max]={}/{}/{}/{}",
        sent.len(), last-first, acks, live.as_millis(), reads.len(),
        pct(&write_times,50), pct(&write_times,95), pct(&write_times,99), write_times.last().unwrap(),
        pct(&reads,50), pct(&reads,95), pct(&reads,99), reads.last().unwrap(),
    );
}

#[test]
fn direct_delivery_mode_survives_forwarding_and_requires_a_recipient() {
    let st = Store::new();
    planner(&st, "a");
    activate(&st, "a");
    st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"init","enabled":true}),false);
    let mut send = json!({"action":"task.create","projectId":"p","scopeSessionId":"a",
        "member":"方案策划者","requestId":"direct","title":"Evaluate","deliveryMode":"text"});
    assert!(st.rejected(send.clone()));
    send["deliverTo"] = json!("执行者");
    let task = st.run_command(send, false);
    assert_eq!(task["deliveryMode"], "text");
    finish_direct(&st, &task, "succeeded", "Use option B");
    transaction(&st.c, &st.s, |db| {
        let recipient = member(db, "p", id(&task, "deliverTo")?)?;
        let inbox = mail::inbox(db, "p", &recipient, &json!({}))?;
        let result = &inbox["deliveries"][0];
        assert_eq!(result["deliveryMode"], "text");
        assert_eq!(result["tags"], json!(["direct-result"]));
        assert_eq!(result["type"], "message");
        assert_eq!(result["reviewStatus"], "pending");
        Ok(())
    })
    .unwrap();
}

#[test]
fn unread_conclusions_keep_the_review_status_of_their_own_attempt() {
    let st = Store::new();
    planner(&st, "a");
    activate(&st, "a");
    st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"init","enabled":true}),false);
    let task = st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a",
        "member":"方案策划者","requestId":"first","title":"Evaluate","deliveryMode":"notify","deliverTo":"执行者"}), false);
    let decide = |completed: &Value, decision: &str| {
        transaction(&st.c, &st.s, |db| {
            let attempt = work::current_attempt(completed)?;
            work::review(
                db,
                "p",
                &json!({"taskId":task["id"],"attemptId":attempt["id"],
                "decisionId":attempt["review"]["decisionId"],"decision":decision}),
                None,
            )
        })
        .unwrap()
    };
    let next = decide(&finish_direct(&st, &task, "succeeded", "First"), "revise");
    decide(&finish_direct(&st, &next, "succeeded", "Second"), "accept");
    transaction(&st.c, &st.s, |db| {
        let recipient = member(db, "p", id(&task, "deliverTo")?)?;
        let inbox = mail::inbox(db, "p", &recipient, &json!({}))?;
        let items = inbox["deliveries"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["text"], "First");
        assert_eq!(items[0]["reviewStatus"], "revisionRequested");
        assert_eq!(items[1]["text"], "Second");
        assert_eq!(mail::model_message(&items[1])["reviewStatus"], "accepted");
        Ok(())
    })
    .unwrap();
}

fn submit_draft_and_finish(st: &Store, task: &Value) -> Value {
    transaction(&st.c, &st.s, |db| {
        let key = json!({"taskId":task["id"],"attemptId":work::current_attempt(task)?["id"]});
        let running = work::task_action(db, "p", "task.claim", &key, None)?;
        let attempt = work::current_attempt(&running)?;
        let sender = member(db, "p", id(task, "memberId")?)?;
        let draft = mail::send(db, "p", &sender,
            &json!({"to":[task["deliverTo"]],"type":"message","tags":["direct-result"],"text":"Draft"}),
            opt(attempt, "id"))?;
        work::settle(db, "p", &running, attempt.clone(), "succeeded", "Final")?;
        Ok(draft)
    }).unwrap()
}

#[test]
fn a_member_tag_does_not_make_an_ordinary_letter_a_reviewed_conclusion() {
    let (st, _) = direct_fixture();
    let task = direct_order(&st);
    submit_draft_and_finish(&st, &task);
    transaction(&st.c, &st.s, |db| {
        let recipient = member(db, "p", id(&task, "deliverTo")?)?;
        let items = &mail::inbox(db, "p", &recipient, &json!({}))?["deliveries"];
        assert_eq!(items[0]["text"], "Draft");
        assert!(items[0].get("reviewStatus").is_none());
        assert_eq!(items[1]["text"], "Final");
        assert_eq!(items[1]["reviewStatus"], "pending");
        Ok(())
    })
    .unwrap();
}

#[test]
fn delayed_draft_approval_cannot_confirm_the_forwarded_conclusion() {
    let (st, roles) = direct_fixture();
    st.run_command(json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,
        "entity":{"messageType":"message","enabled":true,"reviewerId":roles["reviewerId"]}}), false);
    let task = direct_order(&st);
    let draft = submit_draft_and_finish(&st, &task);
    let receipt = || {
        transaction(&st.c, &st.s, |db| {
            direct::receipt(db, "p", &task, work::current_attempt(&task)?)
        })
        .unwrap()
    };
    let pending = receipt();
    assert_eq!(pending["status"], "pendingReview");
    let approve = |job: &Value| {
        opinion_tests::finish(&st, job, r#"{"decision":"pass","reason":"Ready to share"}"#);
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
            false,
        );
    };
    let job = opinion_tests::isolated(&st);
    assert_eq!(job["taskId"], draft["reviewTaskId"]);
    approve(&job);
    assert_eq!(receipt(), pending);
    approve(&opinion_tests::isolated(&st));
    let delivered = receipt();
    assert_eq!(delivered["status"], "delivered");
    assert_eq!(delivered["messageId"], pending["messageId"]);
}

#[test]
fn managed_inbox_receives_the_same_review_as_an_explicit_read() {
    let (st, _) = direct_fixture();
    st.run_command(json!({"action":"team.setClassic","projectId":"p","scopeSessionId":"a","requestId":"external",
        "enabled":true,"bindings":[{"id":"worker","registrationId":"pi","model":"updated"}]}), false);
    let task = direct_order(&st);
    finish_direct(&st, &task, "succeeded", "Final");
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let inbox = transaction(&st.c, &st.s, |db| {
        let recipient = member(db, "p", id(&task, "deliverTo")?)?;
        mail::inbox(db, "p", &recipient, &json!({}))
    })
    .unwrap();
    let offered = external_inbox::offer_external_mail(&st.c, &st.s, &job).unwrap();
    assert_eq!(offered.len(), 1);
    let item = &inbox["deliveries"][0];
    assert_eq!(item["reviewStatus"], "pending");
    assert_eq!(offered[0]["deliveryId"], item["deliveryId"]);
    assert_eq!(mail::model_message(&offered[0]), mail::model_message(item));
}

#[test]
fn recovery_keeps_the_review_seen_at_delivery() {
    let (st, _) = direct_fixture();
    let task = direct_order(&st);
    let finished = finish_direct(&st, &task, "succeeded", "Original");
    let received = transaction(&st.c, &st.s, |db| {
        let who = id(&task, "deliverTo")?;
        let inbox = mail::command(db, "p", who, "message.recv", &json!({}))?;
        let letter = &inbox["deliveries"][0];
        mail::command(db, "p", who, "message.ack", letter)?;
        Ok(mail::model_delivery(letter))
    })
    .unwrap();
    assert_eq!(received["reviewStatus"], "pending");
    st.fact("b", 1, "agent.control.completed", "old",
        json!({"operation":{"action":"projectWait","replyTo":"other"},"result":{"wait":{"afterSequence":1}}}));
    st.fact("b", 2, "agent.message.received", "old", received);
    transaction(&st.c, &st.s, |db| {
        let attempt = work::current_attempt(&finished)?;
        work::review(
            db,
            "p",
            &json!({"taskId":task["id"],"attemptId":attempt["id"],
            "decisionId":attempt["review"]["decisionId"],"decision":"accept"}),
            None,
        )?;
        let recipient = member(db, "p", id(&task, "deliverTo")?)?;
        let pending = mail::unconsumed_recovery_inputs(db, "p", &recipient, "b", "old", "other")?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0]["reviewStatus"], "pending");
        Ok(())
    })
    .unwrap();
}
