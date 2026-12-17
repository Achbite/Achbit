//! A project task may continue in a fresh run only at a proven projectWait boundary.
//! Session verifies its reducer has no outstanding calls and that its old Host binding is gone.
use super::*;

pub(super) fn park(db: &Connection, v: &Value) -> R<Value> {
    let session = id(v, "sessionId")?;
    let run = id(v, "runId")?;
    let reply = id(v, "replyTo")?;
    let checkpoint = req(v, "checkpoint")?;
    let binding = db
        .query_row(
            "SELECT a.project,a.task,a.id,t.member,a.data FROM collab_attempts a
         JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         WHERE a.session=? AND a.run=? AND json_extract(a.data,'$.registration.kind')='native'",
            params![session, run],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let (p, t, aid, m, a) = match binding {
        Some((p, t, aid, m, raw)) => (p, t, aid, m, serde_json::from_str(&raw)?),
        None => {
            let Some(bound) = track_planner(db, session, run)? else {
                return Ok(json!({"parked":false}));
            };
            bound
        }
    };
    let marker = json!({"checkpoint":checkpoint,"replyTo":reply});
    let receipt = json!({"parked":true,"projectId":p,"taskId":t,"attemptId":aid});
    if let Some(saved) = a.get("recoveryPark") {
        return if saved == &marker {
            Ok(receipt)
        } else {
            fail("Recovery checkpoint conflicts with the recorded intent")
        };
    }
    let task = work::task(db, &p, &t)?;
    let member = enabled_member(db, &p, &m)?;
    if task["cancelRequested"] == true
        || a["status"] != "running"
        || work::current_attempt(&task)?["id"] != aid
        || member["sessionId"] != session
        || member["registrationId"] != a["registration"]["id"]
        || !source::has_journal(db)?
    {
        return fail("Native recovery has no current bound project attempt");
    }
    let valid:bool=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM journal.session_events wait
         JOIN collab_events fact ON fact.project=?1 AND fact.member=?2 AND fact.type='member.waiting'
          AND json_extract(fact.payload,'$.runId')=?4 AND json_extract(fact.payload,'$.replyTo')=?5
          AND json_extract(fact.payload,'$.requestId')=CASE WHEN wait.payload_json->>'$.result.managedDependency'=1
            THEN wait.call_id||':dependency' ELSE wait.call_id END
         WHERE wait.session_id=?3 AND wait.run_id=?4 AND wait.event_type='agent.control.completed'
          AND ((wait.payload_json->>'$.operation.action'='projectWait' AND wait.payload_json->>'$.operation.replyTo'=?5)
            OR (wait.payload_json->>'$.operation.action'='projectSend' AND wait.payload_json->>'$.operation.type'='question'
             AND wait.payload_json->>'$.result.managedDependency'=1 AND wait.payload_json->>'$.result.messageId'=?5))
          AND json_extract(wait.payload_json,'$.result.replyTo')=?5
          AND json_extract(wait.payload_json,'$.result.ready') IS 0
          AND json_type(wait.payload_json,'$.result.wait')='object'
          AND NOT EXISTS(SELECT 1 FROM journal.session_events later
           WHERE later.session_id=wait.session_id AND later.run_id=wait.run_id AND later.sequence>wait.sequence
           AND later.event_type IN ('provider.attempt.updated','tool.started','agent.control.completed','run.finishing','run.settled')))",
        params![p,m,session,run,reply],|r|r.get(0))?;
    if !valid {
        return fail("No durable matching project wait at the current recovery boundary");
    }
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.recoveryPark',json(?)) WHERE project=? AND id=?",
        params![marker.to_string(),p,aid])?;
    append(
        db,
        &p,
        "attempt.recovery.requested",
        Some(&m),
        Some(&t),
        Some(&aid),
        &json!({"runId":run,"replyTo":reply}),
    )?;
    Ok(receipt)
}

/// Attach the original user-initiated planning turn to the project journal without dispatching it.
fn track_planner(
    db: &Connection,
    session: &str,
    run: &str,
) -> R<Option<(String, String, String, String, Value)>> {
    if !source::has_journal(db)? {
        return Ok(None);
    }
    let context=db.query_row(
        "SELECT m.project,m.id,coalesce((SELECT substr(json_extract(input.payload_json,'$.text'),1,256)
            FROM journal.session_events input WHERE input.session_id=?1 AND input.event_type='input.accepted'
            AND json_extract(input.payload_json,'$.messageId')=json_extract(started.payload_json,'$.inputMessageId')), c.title)
         FROM collab_members m JOIN collab_session_identity c ON c.session_id=m.session AND c.project_id=m.project
         JOIN journal.session_events started ON started.session_id=m.session AND started.run_id=?2 AND started.event_type='run.started'
         WHERE m.session=?1 AND json_extract(m.data,'$.plannerMandate') IS 1
            AND json_extract(started.payload_json,'$.runtimeSnapshot.collaborationRole')='planner'
            AND NOT EXISTS(SELECT 1 FROM journal.session_events end WHERE end.session_id=?1 AND end.run_id=?2 AND end.event_type='run.settled')",
        params![session,run],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?))
    ).optional()?;
    let Some((p, m, title)) = context else {
        return Ok(None);
    };
    let member = enabled_member(db, &p, &m)?;
    let tid = random_id(db)?;
    let task = json!({"id":tid,"memberId":m,"title":title,"status":"running","dependsOn":[],
         "plannerSource":{"sessionId":session,"runId":run}});
    db.execute(
        "INSERT INTO collab_tasks VALUES(?,?,?,'running',?)",
        params![p, tid, m, task.to_string()],
    )?;
    let mut attempt = work::new_attempt(db, &p, &tid, &member)?;
    attempt["sessionId"] = json!(session);
    attempt["runId"] = json!(run);
    attempt["recoveryPlanner"] = json!(true);
    let result = work::set_status(
        db,
        &p,
        &task,
        attempt,
        "running",
        &json!({"source":"existing_planner_turn","runId":run}),
    )?;
    let a = work::current_attempt(&result)?.clone();
    let aid = id(&a, "id")?.to_string();
    Ok(Some((p, tid, aid, m, a)))
}

fn planner_available(db: &Connection, a: &Value) -> R<bool> {
    if a["recoveryPlanner"] != true {
        return Ok(true);
    }
    let session = id(a, "recoverySessionId")?;
    let current:Option<String>=db.query_row(
        "SELECT json_extract(payload_json,'$.role') FROM journal.session_events WHERE session_id=?
         AND event_type='session.collaboration.updated' ORDER BY sequence DESC LIMIT 1",[session],|r|r.get(0)).optional()?;
    Ok(current.as_deref().is_none_or(|role| role == "planner"))
}

/// A later change of role requires an explicit human decision before resuming this planning turn.
pub(super) fn needs_human(db: &Connection, p: &str, t: &Value, a: &Value) -> R<bool> {
    if a["supervision"]["status"] == "human" {
        return Ok(true);
    }
    if planner_available(db, a)? {
        return Ok(false);
    }
    let mut paused = a.clone();
    let case = json!({"status":"human","reason":"planner_role_changed","taskId":t["id"],"attemptId":a["id"]});
    paused["supervision"] = case.clone();
    work::set_status(
        db,
        p,
        t,
        paused,
        "waiting",
        &json!({"reason":"planner_role_changed","replyTo":a["replyTo"]}),
    )?;
    append(
        db,
        p,
        "attempt.supervision",
        opt(t, "memberId"),
        opt(t, "id"),
        opt(a, "id"),
        &case,
    )?;
    Ok(true)
}

/// The old attempt keeps its actual cancellation. A new waiting attempt owns the continuation.
/// Do not send task.result while the logical task is still waiting for its answer.
pub(super) fn handoff(
    db: &Connection,
    p: &str,
    t: &Value,
    a: &Value,
    outcome: &str,
    result: &str,
) -> R<bool> {
    let Some(park) = a.get("recoveryPark") else {
        return Ok(false);
    };
    if outcome != "cancelled" || t["cancelRequested"] == true {
        return Ok(false);
    }
    let session = id(a, "sessionId")?;
    let run = id(a, "runId")?;
    let aid = id(a, "id")?;
    let worker_cancel = format!("recover-wait-{aid}");
    let confirmed:bool=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM journal.session_events WHERE session_id=?1 AND run_id=?2
           AND event_type='run.runtime.released' AND json_extract(payload_json,'$.recoveredAfterRestart') IS 1)
         AND EXISTS(SELECT 1 FROM journal.session_commands WHERE session_id=?1 AND command_id=?3
           AND json_extract(command_json,'$.runId')=?2 AND json_extract(command_json,'$.type')='run.cancel'
           AND json_extract(reply_json,'$.status')='accepted')
         AND NOT EXISTS(SELECT 1 FROM journal.session_commands WHERE session_id=?1 AND command_id!=?3
           AND json_extract(command_json,'$.runId')=?2 AND json_extract(command_json,'$.type')='run.cancel'
           AND json_extract(reply_json,'$.status')='accepted')",
        params![session,run,worker_cancel],|r|r.get(0))?;
    if !confirmed {
        return Ok(false);
    }
    let member = id(t, "memberId")?;
    let tid = id(t, "id")?;
    let successor = random_id(db)?;
    let mut old = a.clone();
    old["result"] = json!(result);
    work::set_status(
        db,
        p,
        t,
        old,
        "cancelled",
        &json!({"result":result,"recoveryAttemptId":successor}),
    )?;
    let mut next = json!({"id":successor,"status":"waiting","previousAttemptId":aid,"previousRunId":run,
        "recoverySessionId":session,"replyTo":park["replyTo"],"checkpoint":park["checkpoint"]});
    for field in [
        "registration",
        "registrationRevision",
        "recoveryPlanner",
        "sources",
        "roleDescription",
        "supervisedRetryOf",
        "supervisedRetryBy",
        "retryTicket",
        "dutyReadOnly",
        "memberRevision",
    ] {
        if let Some(value) = a.get(field) {
            next[field] = value.clone();
        }
    }
    db.execute(
        "INSERT INTO collab_attempts(project,task,id,status,data) VALUES(?,?,?,'waiting',?)",
        params![p, tid, successor, next.to_string()],
    )?;
    work::set_status(
        db,
        p,
        t,
        next,
        "waiting",
        &json!({"previousAttemptId":aid,"previousRunId":run,"replyTo":park["replyTo"],"memberId":member}),
    )?;
    Ok(true)
}

pub(super) fn continuation(
    db: &Connection,
    p: &str,
    a: &Value,
    member: &Value,
) -> R<Option<Value>> {
    let session = id(a, "recoverySessionId")?;
    if member["sessionId"] != session
        || !planner_available(db, a)?
        || a["supervision"]["status"] == "human"
    {
        return Ok(None);
    }
    let reply = id(a, "replyTo")?;
    let pinned = opt(a, "recoveryDeliveryId");
    let mut continuation = json!({"previousRunId":a["previousRunId"],"previousAttemptId":a["previousAttemptId"],
        "replyTo":reply,"checkpoint":a["checkpoint"],"planner":a["recoveryPlanner"]==true});
    if let Some(delivery) = mail::matching_reply(db, p, member, reply, pinned)? {
        continuation["delivery"] = delivery;
        return Ok(Some(continuation));
    }
    let inputs =
        mail::unconsumed_recovery_inputs(db, p, member, session, id(a, "previousRunId")?, reply)?;
    let Some(first) = inputs
        .iter()
        .find(|item| pinned.is_none() || opt(item, "deliveryId") == pinned)
    else {
        return Ok(None);
    };
    continuation["delivery"] = first.clone();
    continuation["pendingInputs"] = json!(inputs);
    Ok(Some(continuation))
}

/// ProjectWorker submits the checkpoint and exact delivery under the new attempt's command ID.
/// Until this input is durable, the original delivery is still owned by the project mailbox.
pub(super) fn accept_delivery(db: &Connection, p: &str, session: &str, run: &str) -> R<()> {
    let matched=db.query_row(
        "SELECT t.member,d.id,d.sender FROM collab_attempts a
         JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         JOIN collab_deliveries d ON d.project=a.project AND d.recipient=t.member AND d.ack=0
              AND d.id=json_extract(a.data,'$.recoveryDeliveryId')
         JOIN journal.session_commands c ON c.session_id=a.session AND c.command_id=a.id
         WHERE a.project=? AND a.session=? AND a.run=? AND json_extract(c.command_json,'$.type')='message.submit'
           AND json_extract(c.reply_json,'$.status')='accepted'
           AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=d.project AND x.delivery=d.id)",
        params![p,session,run],|row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?))
    ).optional()?;
    if let Some((recipient, delivery, sender)) = matched {
        db.execute(
            "UPDATE collab_deliveries SET ack=1 WHERE project=? AND id=?",
            params![p, delivery],
        )?;
        append(
            db,
            p,
            "message.acknowledged",
            Some(&recipient),
            None,
            None,
            &json!({"deliveryId":delivery,"runId":run,"source":"recovery_input","from":sender}),
        )?;
    }
    Ok(())
}
