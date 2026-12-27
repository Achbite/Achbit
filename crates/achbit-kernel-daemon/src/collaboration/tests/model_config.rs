use super::*;

fn planner(text: &str) -> Store {
    let st = Store::new();
    let reg =
        json!({"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":true,"model":"first"});
    st.cmd(
        json!({"action":"registry.save","expectedRevision":0,"entity":reg}),
        false,
    )
    .unwrap();
    st.fact(
        "a",
        1,
        "message.committed",
        "",
        json!({"role":"user","messageId":"original","content":text}),
    );
    st.fact(
        "a",
        2,
        "run.started",
        "main",
        json!({"inputMessageId":"original","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.cmd(
        json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"main"}),
        true,
    )
    .unwrap();
    st.cmd(json!({"action":"member.save","projectId":"p","expectedRevision":0,"entity":{
        "id":"pi-review", "name":"Pi 复核员","registrationId":"pi","managerId":"coordinator-a","enabled":true}}),false).unwrap();
    st
}
fn cmd(settings: Value) -> Value {
    let mut result = json!({"action":"member.configureModel","projectId":"p","sessionId":"a","runId":"main","requestId":"model-call","member":"Pi 复核员"});
    result
        .as_object_mut()
        .unwrap()
        .extend(settings.as_object().unwrap().clone());
    result
}
fn change(st: &Store, settings: Value, profiles: &[Value]) -> R<Value> {
    let v = cmd(settings);
    transaction(&st.c, &st.s, |db| configure_model(db, &v, Ok(profiles)))
}
fn assign(st: &Store, request: &str) -> Value {
    st.cmd(json!({"action":"task.create","requestId":request,"projectId":"p","sessionId":"a","runId":"main","member":"Pi 复核员","title":"检查数据"}),true).unwrap()
}
#[test]
fn user_model_instruction_is_audited_and_only_future_assignments_change() {
    let text = "把 Pi 复核员的模型切换为 deepseek-v4-pro，推理强度设为高。";
    let st = planner(text);
    let config = || {
        Connection::open(&st.c)
            .unwrap()
            .query_row(
                "SELECT data FROM collab_team_defaults WHERE project='p'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .unwrap()
    };
    let before = config();
    let first = assign(&st, "first-task");
    let receipt = change(&st, json!({"model":"deepseek-v4-pro","effort":"high"}), &[]).unwrap();
    assert_eq!(
        config(),
        before,
        "Changing future assignments must not overwrite the project team"
    );
    assert_eq!(
        receipt["source"],
        json!({"sessionId":"a","runId":"main","messageId":"original"})
    );
    assert_eq!(receipt["instruction"], text);
    assert_eq!(receipt["actorId"], "coordinator-a");
    assert_eq!(
        receipt["before"],
        json!({"revision":1,"model":null,"effort":null})
    );
    assert_eq!(
        receipt["after"],
        json!({"revision":2,"model":"deepseek-v4-pro","effort":"high"})
    );
    let duplicate = change(
        &st,
        json!({"requestId":"another-transport","model":"deepseek-v4-pro","effort":"high"}),
        &[],
    )
    .unwrap();
    assert_eq!(duplicate, receipt);
    let new = assign(&st, "next-task");
    assert_eq!(
        new["attempts"][0]["registration"]["model"],
        "deepseek-v4-pro"
    );
    assert_eq!(new["attempts"][0]["registration"]["effort"], "high");
    assert_eq!(new["attempts"][0]["memberRevision"], 2);
    let original=st.cmd(json!({"action":"attempt.read","projectId":"p","taskId":first["id"],"attemptId":first["attempts"][0]["id"]}),false).unwrap();
    assert_eq!(original["attempt"]["memberRevision"], 1);
    assert_eq!(original["attempt"]["registration"]["model"], "first");
    st.fact("a",3,"message.committed","main",json!({"messageId":"reset","role":"user","content":"把 Pi 复核员的模型恢复为执行器默认，推理强度恢复为默认"}));
    let reset = change(
        &st,
        json!({"requestId":"reset","model":"inherit","effort":"inherit"}),
        &[],
    )
    .unwrap();
    assert_eq!(reset["before"], receipt["after"]);
    assert_eq!(
        reset["after"],
        json!({"revision":3,"model":null,"effort":null})
    );
    assert_eq!(
        assign(&st, "inherited")["attempts"][0]["registration"]["model"],
        "first"
    );
    let db = Connection::open(&st.c).unwrap();
    let logged:i64=db.query_row("SELECT count(*) FROM collab_events WHERE type='member.model.updated' AND json_extract(payload,'$.source.sessionId')='a'",[],|r|r.get(0)).unwrap();
    assert_eq!(logged, 2);
}

#[test]
fn model_override_requires_specific_human_authorization_and_rejects_stale_or_foreign_callers() {
    for instruction in [
        "不要把 Pi 复核员的模型切换为 new-model",
        "Pi 复核员是否可用 new-model？",
        "把其他成员的模型改为 new-model",
        "把 Pi 复核员的模型改为 different",
    ] {
        let st = planner(instruction);
        assert!(change(&st, json!({"model":"new-model"}), &[]).is_err());
        assert_eq!(
            assign(&st, "new")["attempts"][0]["registration"]["model"],
            "first"
        );
    }
    let ambiguous = planner("Set Pi 复核员 model to new-model");
    ambiguous.cmd(json!({"action":"member.save","projectId":"p","expectedRevision":0,"entity":{"id":"second","name":"Pi 复核员","registrationId":"pi","managerId":"coordinator-a","enabled":true}}),false).unwrap();
    assert!(change(
        &ambiguous,
        json!({"model":"new-model","member":"pi-review"}),
        &[]
    )
    .is_err());
    let queued = planner("Set Pi 复核员 model to new-model");
    queued.fact(
        "a",
        3,
        "input.queued",
        "main",
        json!({"messageId":"steer","text":"暂停调整"}),
    );
    assert!(change(&queued, json!({"model":"new-model"}), &[]).is_err());
    let st = planner("Set Pi 复核员 model to new-model");
    assert!(change(
        &st,
        json!({"model":"new-model","executable":"elsewhere"}),
        &[]
    )
    .is_err());
    st.save("worker", "native", Some("coordinator-a"), Some("b"));
    st.fact("b",1,"message.committed","",json!({"role":"user","messageId":"child-request","content":"Set Pi 复核员 model to new-model"}));
    st.fact(
        "b",
        2,
        "run.started",
        "worker-run",
        json!({"inputMessageId":"child-request","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    assert!(change(
        &st,
        json!({"model":"new-model","sessionId":"b","runId":"worker-run"}),
        &[]
    )
    .is_err());
    st.fact("a", 3, "run.settled", "main", json!({}));
    assert!(change(&st, json!({"model":"new-model"}), &[]).is_err());
    st.fact("a",4,"run.started","resumed",json!({"inputMessageId":"original","continuation":{},"runtimeSnapshot":{"collaborationRole":"planner"}}));
    assert!(change(&st, json!({"model":"new-model","runId":"resumed"}), &[]).is_err());
    st.fact("a",5,"run.started","wake",json!({"inputMessageId":"original","runtimeSnapshot":{"collaborationRole":"planner","projectAssignment":true}}));
    assert!(change(&st, json!({"model":"new-model","runId":"wake"}), &[]).is_err());
}

#[test]
fn reassessing_a_planner_run_requires_a_new_human_instruction_to_change_member_defaults() {
    let st = planner("Set Pi 复核员 model to new-model");
    st.fact(
        "a",
        3,
        "run.settled",
        "main",
        json!({"outcome":"cancelled","reassess":true}),
    );
    st.fact(
        "a",
        4,
        "run.started",
        "recheck",
        json!({"inputMessageId":"original",
        "reassessedRunId":"main","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    assert!(change(&st, json!({"model":"new-model","runId":"recheck"}), &[]).is_err());

    let instruction = "Set Pi 复核员 model to next-model";
    st.fact(
        "a",
        5,
        "message.committed",
        "recheck",
        json!({"role":"user","messageId":"fresh","content":instruction}),
    );
    let receipt = change(
        &st,
        json!({"requestId":"new-input","model":"next-model","runId":"recheck"}),
        &[],
    )
    .unwrap();
    assert_eq!(
        receipt["source"],
        json!({"sessionId":"a","runId":"recheck","messageId":"fresh"})
    );
    assert_eq!(receipt["instruction"], instruction);
    assert_eq!(receipt["before"]["revision"], 1);
    assert_eq!(receipt["after"]["model"], "next-model");
}

#[test]
fn native_member_configuration_resolves_available_profile_and_validates_reasoning() {
    let st = planner("Set Native model to Flash and effort to high");
    st.save("Native", "native", Some("coordinator-a"), Some("b"));
    let request = json!({"member":"Native","model":"native-flash","effort":"high"});
    let mut profiles = vec![
        json!({"profileId":"native-flash","name":"Flash","model":"api-flash","reasoningEfforts":["low"]}),
    ];
    assert!(change(&st, request.clone(), &profiles).is_err());
    profiles[0]["reasoningEfforts"] = json!(["low", "high"]);
    profiles.push(
        json!({"profileId":"other","name":"Flash","model":"other","reasoningEfforts":["high"]}),
    );
    assert!(change(&st, request.clone(), &profiles).is_err());
    profiles.pop();
    let receipt = change(&st, request, &profiles).unwrap();
    assert_eq!(receipt["after"]["model"], "native-flash");
}
