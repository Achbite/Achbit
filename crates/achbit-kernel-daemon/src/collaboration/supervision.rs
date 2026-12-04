//! Result delivery and failure ownership share the same committed attempt.
use super::*;

/// Notify task-ID waiters even when the business reply was already delivered.
/// Only a reply to a message from the actual requester in this attempt lineage
/// is evidence; ordinary progress messages and unrelated attempts do not count.
pub(super) fn deliver_result(
    db: &Connection,
    p: &str,
    task: &Value,
    attempt: &str,
    recipient: &str,
    outcome: &str,
    result: &str,
) -> R<(String, String)> {
    let task_id = id(task, "id")?;
    let sender = id(task, "memberId")?;
    let previous: Option<String> = if outcome == "succeeded" {
        db.query_row("WITH RECURSIVE lineage(id) AS (
            SELECT ?3 UNION SELECT json_extract(a.data,'$.previousAttemptId')
            FROM collab_attempts a JOIN lineage l ON a.id=l.id WHERE a.project=?1 AND a.task=?2
            AND json_type(a.data,'$.previousAttemptId')='text')
            SELECT json_extract(e.payload,'$.messageId') FROM collab_events e
            JOIN collab_deliveries d ON d.project=e.project AND d.seq=e.seq
            WHERE e.project=?1 AND e.task=?2 AND e.attempt IN lineage AND d.recipient=?4
            AND e.member=?5 AND e.type='message.sent' AND json_extract(e.payload,'$.type')!='task.result'
            AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=e.project AND w.delivery=d.id)
            AND EXISTS(SELECT 1 FROM collab_events q JOIN collab_deliveries r ON r.project=q.project AND r.seq=q.seq
              WHERE q.project=e.project AND q.type='message.sent' AND r.sender=?4 AND r.recipient=?5
              AND json_extract(q.payload,'$.messageId')=json_extract(e.payload,'$.replyTo'))
            ORDER BY e.seq DESC LIMIT 1",params![p,task_id,attempt,recipient,sender],|r|r.get(0)).optional()?
    } else {
        None
    };
    let msg = random_id(db)?;
    let delivery = random_id(db)?;
    let correlation = opt(work::current_attempt(task)?, "retryTicket").unwrap_or(task_id);
    let mut payload = json!({"messageId":msg,"replyTo":correlation,"from":sender,"to":[recipient],"type":"task.result","tags":[],
        "outcome":outcome,"resultRef":{"taskId":task_id,"attemptId":attempt}});
    if let Some(message) = previous {
        payload["replyMessageId"] = json!(message);
        payload["text"] = json!(
            "Business reply already delivered. See replyMessageId or read the referenced attempt."
        );
    } else {
        payload["text"] = json!(result);
    }
    let seq = append(
        db,
        p,
        "message.sent",
        Some(sender),
        Some(task_id),
        Some(attempt),
        &payload,
    )?;
    db.execute(
        "INSERT INTO collab_deliveries(project,id,seq,sender,recipient) VALUES(?,?,?,?,?)",
        params![p, delivery, seq, sender, recipient],
    )?;
    Ok((msg, delivery))
}

pub(super) fn planner_mandate(db: &Connection, actor: &Value) -> R<bool> {
    if actor["plannerMandate"] != true {
        return Ok(true);
    }
    let Some(s) = opt(actor, "sessionId") else {
        return Ok(false);
    };
    if !source::has_journal(db)? {
        return Ok(false);
    }
    let active:Option<String>=db.query_row("SELECT a.run_id FROM journal.session_events a WHERE a.session_id=? AND a.event_type='run.started'
        AND NOT EXISTS(SELECT 1 FROM journal.session_events z WHERE z.session_id=a.session_id AND z.run_id=a.run_id AND z.event_type='run.settled')
        ORDER BY a.sequence DESC LIMIT 1",[s],|r|r.get(0)).optional()?;
    if let Some(run) = active {
        return Ok(source::require_planner(db, s, &run).is_ok());
    }
    configured_planner(db, s)
}

// The settings surface prepares a team for future turns. An in-flight turn
// retains the runtimeSnapshot it started with in planner_mandate/require_planner.
pub(super) fn configured_planner(db: &Connection, s: &str) -> R<bool> {
    if !source::has_journal(db)? {
        return Ok(false);
    }
    let role:Option<String>=db.query_row("SELECT json_extract(payload_json,'$.role') FROM journal.session_events
        WHERE session_id=? AND event_type='session.collaboration.updated' ORDER BY sequence DESC LIMIT 1",[s],|r|r.get(0)).optional()?;
    Ok(role.as_deref() == Some("planner"))
}

pub(super) fn owner(db: &Connection, p: &str, task: &Value, chain: &[String]) -> R<Option<Value>> {
    let Ok(subordinate) = enabled_member(db, p, id(task, "memberId")?) else {
        return Ok(None);
    };
    // A project's centre is eligible through its current assignment. A former
    // coordinator or a member that merely knows this task ID has no grant.
    for candidate in [opt(task, "requestedBy"), opt(&subordinate, "managerId")]
        .into_iter()
        .flatten()
    {
        if chain.iter().any(|id| id == candidate) {
            continue;
        }
        let Ok(actor) = enabled_member(db, p, candidate) else {
            continue;
        };
        if registration(db, id(&actor, "registrationId")?)?["kind"] == "custom" {
            // A plain stdin/stdout program has no member mailbox or inspection tool.
            continue;
        }
        if entities::may_delegate(&actor, &subordinate) && planner_mandate(db, &actor)? {
            return Ok(Some(actor));
        }
    }
    Ok(None)
}
pub(super) fn busy(db: &Connection, p: &str, actor: &Value, failed_task: &str) -> R<bool> {
    let member = member_id(actor)?;
    let owned:bool=db.query_row("WITH delivered AS (SELECT id,json_extract(data,'$.retryTicket') AS ticket FROM collab_attempts
        WHERE project=?1 AND task=?3 ORDER BY rowid DESC LIMIT 1)
        SELECT EXISTS(SELECT 1 FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project AND a.task=t.id
        WHERE t.project=?1 AND t.member=?2 AND a.rowid=(SELECT MAX(x.rowid) FROM collab_attempts x WHERE x.project=t.project AND x.task=t.id)
        AND (a.status='running' OR (a.status IN ('queued','waiting') AND json_extract(a.data,'$.replyTo')
          IN (SELECT ?3 UNION SELECT id FROM delivered UNION SELECT ticket FROM delivered))))",params![p,member,failed_task],|r|r.get(0))?;
    if owned {
        return Ok(true);
    }
    let Some(s) = opt(actor, "sessionId") else {
        return Ok(false);
    };
    if !source::has_journal(db)? {
        return Ok(false);
    }
    db.query_row("SELECT EXISTS(SELECT 1 FROM journal.session_events a WHERE a.session_id=? AND a.event_type='run.started'
        AND NOT EXISTS(SELECT 1 FROM journal.session_events z WHERE z.session_id=a.session_id AND z.run_id=a.run_id AND z.event_type='run.settled'))",[s],|r|r.get(0)).map_err(Into::into)
}
fn save(db: &Connection, p: &str, task: &Value, attempt: &str, case: &Value) -> R<()> {
    let t = id(task, "id")?;
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.supervision',json(?)) WHERE project=? AND task=? AND id=?",params![case.to_string(),p,t,attempt])?;
    append(
        db,
        p,
        "attempt.supervision",
        opt(task, "memberId"),
        Some(t),
        Some(attempt),
        case,
    )?;
    Ok(())
}
pub(super) fn assign(db: &Connection, p: &str, task: &Value, attempt: &str, result: &str) -> R<()> {
    let t = id(task, "id")?;
    let mut chain = strings(task, "supervisionChain")?;
    chain.push(id(task, "memberId")?.to_owned());
    let mut case = json!({"status":"human","taskId":t,"attemptId":attempt,"reason":"no_authorized_supervisor"});
    if let Some(actor) = owner(db, p, task, &chain)? {
        let recipient = member_id(&actor)?;
        let (msg, delivery) = deliver_result(db, p, task, attempt, recipient, "failed", result)?;
        case = json!({"status":"assigned","taskId":t,"attemptId":attempt,"ownerId":recipient,
            "reason":"failure_notified","messageId":msg,"deliveryId":delivery});
        if work::current_attempt(task)?["supervisedRetryOf"].is_string() {
            case["status"] = json!("human");
            case["reason"] = json!("supervised_retry_exhausted");
        } else if !busy(db, p, &actor, t)? {
            activate(db, p, &actor, task, attempt, &chain, &mut case)?;
        }
    }
    save(db, p, task, attempt, &case)
}
fn activate(
    db: &Connection,
    p: &str,
    actor: &Value,
    task: &Value,
    attempt: &str,
    chain: &[String],
    case: &mut Value,
) -> R<()> {
    let owner = member_id(actor)?;
    let reg = registration(db, id(actor, "registrationId")?)?;
    if reg["launchMode"] == "manual" {
        case["status"] = json!("human");
        case["reason"] = json!("supervisor_requires_manual_pairing");
        return Ok(());
    }
    let t = id(task, "id")?;
    let member = id(task, "memberId")?;
    let prompt=format!("Investigate failed project task {t}, attempt {attempt}, member {member}. Read the attempt and inspect its evidence. Decide a bounded remedy within your current mandate or request human review. Do not repeat an operation with unknown effects without evidence.");
    let triage = work::create(db, p, owner, &prompt, None, &[])?;
    let assigned = member_id(&triage)?;
    let origin = json!({"taskId":t,"attemptId":attempt,"memberId":member});
    db.execute("UPDATE collab_tasks SET data=json_set(data,'$.supervises',json(?),'$.supervisionChain',json(?)) WHERE project=? AND id=?",
        params![origin.to_string(),serde_json::to_string(chain)?,p,assigned])?;
    case["triageTaskId"] = json!(assigned);
    case["reason"] = json!("triage_queued");
    Ok(())
}

pub(super) fn is_owner(db: &Connection, p: &str, task: &Value, actor: &str) -> R<bool> {
    let mut chain = strings(task, "supervisionChain")?;
    chain.push(id(task, "memberId")?.into());
    Ok(owner(db, p, task, &chain)?.is_some_and(|member| member["id"] == actor))
}

/// A durable receipt for an inspection by the assigned manager. Transport ACKs
/// only mark message delivery and cannot suppress a pending investigation.
pub(super) fn inspected(
    db: &Connection,
    p: &str,
    task: &Value,
    attempt: &Value,
    actor: &str,
) -> R<bool> {
    let mut case = attempt["supervision"].clone();
    if case["ownerId"] != actor || case["status"] != "assigned" || case["inspectedBy"] == actor {
        return Ok(false);
    }
    if !is_owner(db, p, task, actor)? {
        return Ok(false);
    }
    case["inspectedBy"] = json!(actor);
    save(db, p, task, id(attempt, "id")?, &case)?;
    Ok(true)
}
/// Re-evaluate on committed changes. A supervisor that already inspected the
/// attempt does not need a new investigation when its active run settles.
pub(super) fn dispatch_idle(db: &Connection) -> R<()> {
    let mut st = db.prepare(
        "SELECT a.project,a.task,a.id,json_extract(a.data,'$.supervision') FROM collab_attempts a
        LEFT JOIN collab_tasks triage ON triage.project=a.project AND triage.id=json_extract(a.data,'$.supervision.triageTaskId')
        WHERE a.status='failed' AND json_extract(a.data,'$.supervision.status')='assigned'
        AND (triage.id IS NULL OR triage.status IN ('queued','running','waiting'))
        AND (triage.id IS NOT NULL OR a.rowid=(SELECT MAX(x.rowid) FROM collab_attempts x WHERE x.project=a.project AND x.task=a.task))",
    )?;
    let rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (p, t, a, data) in rows {
        let mut case: Value = serde_json::from_str(&data)?;
        let task = work::task(db, &p, &t)?;
        let triage = opt(&case, "triageTaskId")
            .map(|id| work::task(db, &p, id))
            .transpose()?;
        if triage
            .as_ref()
            .is_some_and(|t| matches!(opt(t, "status"), Some("failed" | "cancelled" | "succeeded")))
        {
            continue;
        }
        let current = work::current_attempt(&task)?["id"] == a;
        let mut chain = strings(&task, "supervisionChain")?;
        chain.push(id(&task, "memberId")?.into());
        let actor = owner(db, &p, &task, &chain)?.filter(|actor| actor["id"] == case["ownerId"]);
        if !current || actor.is_none() {
            if let Some(triage) = triage.filter(|triage| {
                actor.is_none()
                    || (triage["status"] == "queued"
                        && !work::current_attempt(triage)
                            .is_ok_and(|a| a["previousAttemptId"].is_string()))
                    || case["inspectedBy"] != case["ownerId"]
            }) {
                work::task_action(db, &p, "task.cancel", &json!({"taskId":triage["id"]}), None)?;
            }
            if current {
                case["status"] = json!("human");
                case["reason"] = json!("supervisor_mandate_revoked");
                save(db, &p, &task, &a, &case)?;
            }
            continue;
        }
        if triage.is_some() || case["inspectedBy"] == case["ownerId"] {
            continue;
        }
        let actor = actor.unwrap();
        if !busy(db, &p, &actor, &t)? {
            activate(db, &p, &actor, &task, &a, &chain, &mut case)?;
            save(db, &p, &task, &a, &case)?;
        }
    }
    Ok(())
}

/// A queued investigation may outlive the original assignment or its retry.
pub(super) fn triage_admitted(db: &Connection, p: &str, task: &Value) -> R<bool> {
    let Some(origin) = task.get("supervises") else {
        return Ok(true);
    };
    let failed = work::task(db, p, id(origin, "taskId")?)?;
    let current = work::current_attempt(&failed)?;
    if current["id"] != origin["attemptId"] || current["status"] != "failed" {
        // A supervisor can park on its own retry. Only a continuation of a
        // previously admitted investigation may finish after that retry.
        if !work::current_attempt(task)?["previousAttemptId"].is_string()
            || !failed["attempts"].as_array().is_some_and(|list| {
                list.iter().any(|a| {
                    a["supervisedRetryOf"] == origin["attemptId"]
                        && a["supervisedRetryBy"] == task["memberId"]
                })
            })
        {
            return Ok(false);
        }
    }
    let chain = strings(task, "supervisionChain")?;
    Ok(owner(db, p, &failed, &chain)?.is_some_and(|m| m["id"] == task["memberId"]))
}
