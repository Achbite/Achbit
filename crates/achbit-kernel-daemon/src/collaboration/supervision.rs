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
    scoped_notice: bool,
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
    if scoped_notice {
        payload["supervisionNotice"] = json!(true);
        payload["inspect"] = json!({"taskId":task_id,"attemptId":attempt});
        if let Some(center) = team::root_for_member(db, p, sender)?.filter(|id| id != recipient) {
            payload["escalateTo"] = json!({"to":[center],"type":"failure.escalated","replyTo":msg});
        }
    }
    if let Some(message) = previous {
        payload["replyMessageId"] = json!(message);
        payload["text"] = json!(
            "Business reply already delivered. See replyMessageId or read the referenced attempt."
        );
    } else {
        payload["text"] = json!(result);
    }
    let route = if scoped_notice || terminal::retired_return(db, p, attempt, sender, recipient)? {
        Ok(())
    } else {
        routing::admitted(db, p, &member(db, p, sender)?, recipient, Some(task_id))
    };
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
    if let Err(reason) = route {
        db.execute(
            "INSERT INTO collab_withdrawals VALUES(?,?,?)",
            params![p, delivery, reason.to_string()],
        )?;
        append(
            db,
            p,
            "message.undeliverable",
            Some(recipient),
            Some(task_id),
            Some(attempt),
            &json!({"deliveryId":delivery,"reason":reason.to_string()}),
        )?;
    }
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
/// A scope-bound coordinator owns the failure decision even when a nested
/// manager dispatched the original work. Legacy teams have no such binding.
fn center(db: &Connection, p: &str, task: &Value) -> R<Option<Value>> {
    let Some(root) = team::root_for_member(db, p, id(task, "memberId")?)? else {
        return Ok(None);
    };
    let Ok(actor) = enabled_member(db, p, &root) else {
        return Ok(None);
    };
    if actor["plannerMandate"] != true
        || actor["canDelegate"] != true
        || opt(task, "ownerSessionId").is_some_and(|s| Some(s) != opt(&actor, "sessionId"))
        || !planner_mandate(db, &actor)?
    {
        return Ok(None);
    }
    Ok(Some(actor))
}

pub(super) fn validate_reviewer(
    db: &Connection,
    p: &str,
    center: &Value,
    reviewer_id: &str,
) -> R<Value> {
    let reviewer = enabled_member(db, p, reviewer_id)?;
    let cid = member_id(center)?;
    if cid == reviewer_id
        || center["canDelegate"] != true
        || opt(&reviewer, "sessionId").is_some_and(|s| Some(s) == opt(center, "sessionId"))
        || team::root_for_member(db, p, reviewer_id)?.as_deref() != Some(cid)
    {
        return fail("Failure reviewer must be a distinct member of this conversation");
    }
    let current = registration(db, id(&reviewer, "registrationId")?)?;
    let reg = reviewer.get("registrationDefaults").unwrap_or(&current);
    if !matches!(opt(reg, "kind"), Some("native" | "pi" | "dsh" | "codex"))
        || reg["launchMode"] == "manual"
    {
        return fail("Failure reviewer requires an automatic executor with attempt inspection");
    }
    routing::admitted(db, p, center, reviewer_id, None)?;
    retirement::admit(&reviewer)?;
    Ok(reviewer)
}

pub(super) fn configure_task(
    db: &Connection,
    p: &str,
    task: &Value,
    reviewer: &str,
    issuer: Option<&str>,
) -> R<()> {
    let actor = center(db, p, task)?
        .ok_or_else(|| Failure("Failure reviewer needs a scoped, authorized coordinator".into()))?;
    if issuer.is_some_and(|issuer| Some(issuer) != opt(&actor, "id")) {
        return fail("The conversation coordinator selects the failure reviewer");
    }
    validate_reviewer(db, p, &actor, reviewer)?;
    if task["memberId"] == reviewer {
        return fail("Failure reviewer must be distinct from the assigned worker");
    }
    Ok(())
}

fn assigned_actor(
    db: &Connection,
    p: &str,
    task: &Value,
    case: &Value,
    chain: &[String],
) -> R<Option<Value>> {
    let candidate = opt(case, "ownerId");
    match opt(case, "ownerRole") {
        Some("specialist" | "coordinator") => {
            let Some(actor) = center(db, p, task)? else {
                return Ok(None);
            };
            if case["coordinatorId"] != actor["id"] {
                return Ok(None);
            }
            if case["ownerRole"] == "coordinator" {
                return Ok((case["ownerId"] == actor["id"]).then_some(actor));
            }
            Ok(candidate.and_then(|key| validate_reviewer(db, p, &actor, key).ok()))
        }
        _ => Ok(owner(db, p, task, chain)?.filter(|m| m["id"] == case["ownerId"])),
    }
}

pub(super) fn may_inspect(
    db: &Connection,
    p: &str,
    task: &Value,
    attempt: &str,
    actor: &Value,
) -> R<bool> {
    let Some(a) = task["attempts"]
        .as_array()
        .and_then(|list| list.iter().find(|a| a["id"] == attempt))
    else {
        return Ok(false);
    };
    let case = &a["supervision"];
    if case["escalationMessageId"].is_string() && case["coordinatorId"] == actor["id"] {
        return Ok(center(db, p, task)?.is_some_and(|m| m["id"] == actor["id"]));
    }
    if case["ownerId"] != actor["id"] || !case["ownerRole"].is_string() {
        return Ok(false);
    }
    Ok(assigned_actor(db, p, task, case, &[])?.is_some())
}

/// A failure notification can cross a reporting level, or address the active
/// center itself. Only this delivery of this attempt has the receipt grant.
pub(super) fn notice_visible(
    db: &Connection,
    p: &str,
    sender: &str,
    recipient: &Value,
    delivery: &str,
) -> R<bool> {
    let row=db.query_row("SELECT a.task,a.id FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        JOIN collab_attempts a ON a.project=e.project AND a.task=e.task AND a.id=e.attempt
        WHERE d.project=?1 AND d.id=?2 AND d.sender=?3 AND d.recipient=?4 AND a.data->>'$.supervision.deliveryId'=d.id
        AND a.data->>'$.supervision.ownerRole' IS NOT NULL",params![p,delivery,sender,member_id(recipient)?],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
    match row {
        Some((tid, aid)) => may_inspect(db, p, &work::task(db, p, &tid)?, &aid, recipient),
        None => Ok(false),
    }
}

/// CLI attempts retain their own official history. Reintroduce bounded prior
/// conclusions from this specialist and the same failed member without copying
/// the underlying history or filling the source task with those conclusions.
pub(super) fn external_experience(db: &Connection, p: &str, task: &Value) -> R<String> {
    let Some(member) = opt(&task["supervises"], "memberId") else {
        return Ok(String::new());
    };
    let Some(scope) = opt(task, "ownerSessionId") else {
        return Ok(String::new());
    };
    let mut query=db.prepare("SELECT t.id,substr(a.data->>'$.result',1,600) FROM collab_tasks t JOIN collab_attempts a ON t.id=a.task AND t.project=a.project
        WHERE t.project=?1 AND t.member=?2 AND t.id!=?3 AND t.data->>'$.ownerSessionId'=?4 AND t.data->>'$.supervises.memberId'=?5
        AND a.status='succeeded' AND length(a.data->>'$.result')>0 ORDER BY a.rowid DESC LIMIT 3")?;
    let history = query
        .query_map(
            params![p, id(task, "memberId")?, id(task, "id")?, scope, member],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?
        .collect::<Result<Vec<_>, _>>()?;
    if history.is_empty() {
        return Ok(String::new());
    }
    Ok(format!("\nPrior investigation conclusions by this member in this conversation (historical evidence): {}",json!(history)))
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
    let previous: Option<String> = db.query_row(
        "SELECT data->>'$.supervision' FROM collab_attempts WHERE project=? AND task=? AND id=?",
        params![p, t, attempt],
        |r| r.get(0),
    )?;
    let old = previous
        .as_deref()
        .map(serde_json::from_str::<Value>)
        .transpose()?
        .unwrap_or(Value::Null);
    if &old == case {
        return Ok(());
    }
    let mut audit = case.clone();
    audit["fromStatus"] = old["status"].clone();
    fn phase(case: &Value) -> Option<&str> {
        let status = opt(case, "status")?;
        if status != "assigned" {
            return Some(status);
        }
        if case["escalationMessageId"].is_string() {
            return Some("escalated");
        }
        if case["inspectedBy"].is_string() {
            return Some("inspected");
        }
        if case["triageTaskId"].is_string() {
            return Some("assigned");
        }
        Some("notified")
    }
    audit["previousPhase"] = json!(phase(&old));
    audit["phase"] = json!(phase(case));
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.supervision',json(?)) WHERE project=? AND task=? AND id=?",params![case.to_string(),p,t,attempt])?;
    append(
        db,
        p,
        "attempt.supervision",
        opt(task, "memberId"),
        Some(t),
        Some(attempt),
        &audit,
    )?;
    Ok(())
}
pub(super) fn assign(db: &Connection, p: &str, task: &Value, attempt: &str, result: &str) -> R<()> {
    let t = id(task, "id")?;
    if let Some(origin) = task.get("supervises") {
        let reported:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts WHERE project=? AND task=? AND id=?
            AND data->>'$.supervision.triageTaskId'=? AND data->>'$.supervision.escalationMessageId' IS NOT NULL)",
            params![p,id(origin,"taskId")?,id(origin,"attemptId")?,t],|r|r.get(0))?;
        if reported {
            return Ok(());
        }
    }
    let mut chain = strings(task, "supervisionChain")?;
    chain.push(id(task, "memberId")?.to_owned());
    let mut case = json!({"status":"human","taskId":t,"attemptId":attempt,"reason":"no_authorized_supervisor"});
    let coordinator = center(db, p, task)?;
    let mut role = None;
    let assigned = if let Some(center) = &coordinator {
        let cid = member_id(center)?;
        let selected = if opt(center, "failureReviewerId").is_some()
            && center["failureReviewerSource"] != "coordinator"
        {
            opt(center, "failureReviewerId")
        } else {
            opt(task, "failureReviewerId").or_else(|| opt(center, "failureReviewerId"))
        };
        let specialist = selected
            .filter(|key| {
                !chain.iter().any(|entry| entry == key) && task.get("supervises").is_none()
            })
            .and_then(|key| validate_reviewer(db, p, center, key).ok());
        if let Some(specialist) = specialist {
            role = Some("specialist");
            Some(specialist)
        } else if task.get("supervises").is_some() && task["memberId"] == cid {
            case["coordinatorId"] = json!(cid);
            case["ownerRole"] = json!("coordinator");
            case["reason"] = json!("coordinator_investigation_failed");
            None
        } else {
            role = Some("coordinator");
            Some(center.clone())
        }
    } else {
        owner(db, p, task, &chain)?
    };
    if let Some(actor) = assigned {
        let recipient = member_id(&actor)?;
        let (msg, delivery) = deliver_result(
            db,
            p,
            task,
            attempt,
            recipient,
            "failed",
            result,
            role.is_some(),
        )?;
        case = json!({"status":"assigned","taskId":t,"attemptId":attempt,"ownerId":recipient,
            "reason":"failure_notified","messageId":msg,"deliveryId":delivery});
        if let Some(role) = role {
            case["ownerRole"] = json!(role);
            case["coordinatorId"] = coordinator.as_ref().unwrap()["id"].clone();
        }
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
    let guide = if case["ownerRole"] == "specialist" {
        format!("Keep the investigation and its conclusion in your own member history. If you need a decision beyond your mandate, use projectSend to {} with type failure.escalated; give the cause or what remains unknown, impact, attempted recovery, required decision, and the source task/attempt in the user's language.",identity_field(case,"coordinatorId")?)
    } else {
        "When a user decision is needed, use the user-question interaction tool in the user's language. Summarize the known cause or uncertainty, impact, and the exact decision requested. Cite the task and attempt as technical evidence.".to_owned()
    };
    let prompt=format!("Investigate failed project task {t}, attempt {attempt}, member {member}. Use projectInspect for the referenced attempt before deciding a bounded remedy within your mandate. Verify uncertain effects before retrying. {guide}");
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
    let case = &work::current_attempt(task)?["supervision"];
    let manager = if case.is_object() {
        assigned_actor(db, p, task, case, &chain)?
    } else {
        owner(db, p, task, &chain)?
    };
    Ok(manager.is_some_and(|member| member["id"] == actor))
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
        let actor = assigned_actor(db, &p, &task, &case, &chain)?;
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
    let case = failed["attempts"]
        .as_array()
        .and_then(|rows| rows.iter().find(|a| a["id"] == origin["attemptId"]))
        .map(|a| &a["supervision"])
        .ok_or_else(|| Failure("Missing original supervision receipt".into()))?;
    Ok(assigned_actor(db, p, &failed, case, &chain)?.is_some_and(|m| m["id"] == task["memberId"]))
}

/// An already active investigator replies to the exact failure notification.
/// An idle investigator has a separately bound investigation task.
pub(super) fn escalation_source(
    db: &Connection,
    p: &str,
    sender: &str,
    recipient: &str,
    task: Option<&str>,
    attempt: Option<&str>,
    reply: Option<&str>,
) -> R<(Value, Value)> {
    let assigned = task.map(|key| work::task(db, p, key)).transpose()?;
    let origin = if let Some(t) = assigned.as_ref().filter(|t| t["supervises"].is_object()) {
        let current = work::current_attempt(t)?;
        if opt(current, "id") != attempt
            || current["status"] != "running"
            || t["memberId"] != sender
            || !triage_admitted(db, p, t)?
        {
            return fail("Failure escalation is outside the current investigation");
        }
        t["supervises"].clone()
    } else {
        let reply=reply.ok_or_else(||Failure("Escalation from an active member requires the failed assignment's messageId in replyTo".into()))?;
        let pair:Option<(String,String)>=db.query_row("SELECT a.task,a.id FROM collab_events e JOIN collab_deliveries d ON e.project=d.project AND e.seq=d.seq
            JOIN collab_attempts a ON a.project=e.project AND a.task=e.task AND a.id=e.attempt WHERE e.project=?1 AND d.recipient=?2 AND e.payload->>'$.messageId'=?3
            AND a.data->>'$.supervision.deliveryId'=d.id AND a.data->>'$.supervision.inspectedBy'=?2 AND a.data->>'$.supervision.triageTaskId' IS NULL",params![p,sender,reply],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let (t, a) = pair.ok_or_else(|| {
            Failure("Escalation requires the inspected, active failure notification".into())
        })?;
        json!({"taskId":t,"attemptId":a})
    };
    let source = work::task(db, p, id(&origin, "taskId")?)?;
    let failed = work::current_attempt(&source)?;
    let case = &failed["supervision"];
    if failed["id"] != origin["attemptId"]
        || case["ownerRole"] != "specialist"
        || case["ownerId"] != sender
        || case["coordinatorId"] != recipient
        || case["status"] != "assigned"
        || case["inspectedBy"] != sender
        || assigned
            .as_ref()
            .filter(|t| t["supervises"].is_object())
            .is_some_and(|t| t["id"] != case["triageTaskId"])
        || assigned_actor(db, p, &source, case, &[])?.is_none()
    {
        return fail("Failure escalation requires the inspected assignment and its coordinator");
    }
    let case = case.clone();
    Ok((source, case))
}
pub(super) fn note_escalation(
    db: &Connection,
    p: &str,
    source: &Value,
    mut case: Value,
    message: &str,
    delivery: &str,
) -> R<()> {
    if case["escalationMessageId"].is_string() {
        return fail("This investigation already has an escalation receipt");
    }
    case["escalationMessageId"] = json!(message);
    case["escalationDeliveryId"] = json!(delivery);
    case["reason"] = json!("specialist_escalated");
    let aid = id(&case, "attemptId")?.to_owned();
    save(db, p, source, &aid, &case)
}
pub(super) fn escalated_mail_visible(
    db: &Connection,
    p: &str,
    from: &str,
    to: &Value,
    delivery: &str,
) -> R<bool> {
    let task:Option<String>=db.query_row("SELECT a.task FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        JOIN collab_attempts a ON a.project=d.project AND a.task=e.payload->>'$.failureSource.taskId' AND a.id=e.payload->>'$.failureSource.attemptId'
        WHERE d.project=?1 AND d.id=?2 AND d.sender=?3 AND d.recipient=?4 AND a.data->>'$.supervision.escalationDeliveryId'=d.id AND a.data->>'$.supervision.coordinatorId'=?4",
        params![p,delivery,from,member_id(to)?],|r|r.get(0)).optional()?;
    match task {
        Some(t) => Ok(center(db, p, &work::task(db, p, &t)?)?.is_some_and(|m| m["id"] == to["id"])),
        None => Ok(false),
    }
}
/// A center may answer the specialist only through that case's escalation.
pub(super) fn reply_recipient(
    db: &Connection,
    p: &str,
    from: &str,
    reply: &str,
) -> R<Option<String>> {
    let row:Option<(String,String)>=db.query_row("SELECT a.task,d.sender FROM collab_events e JOIN collab_deliveries d ON d.project=e.project AND d.seq=e.seq
        JOIN collab_attempts a ON a.project=d.project AND a.task=e.payload->>'$.failureSource.taskId' AND a.id=e.payload->>'$.failureSource.attemptId'
        WHERE e.project=?1 AND e.payload->>'$.type'='failure.escalated' AND e.payload->>'$.messageId'=?2 AND d.recipient=?3
        AND d.id=a.data->>'$.supervision.escalationDeliveryId' AND d.sender=a.data->>'$.supervision.ownerId'",
        params![p,reply,from],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((t, recipient)) = row else {
        return Ok(None);
    };
    let task = work::task(db, p, &t)?;
    if let Some(owner) = center(db, p, &task)?.filter(|m| m["id"] == from) {
        if validate_reviewer(db, p, &owner, &recipient).is_ok() {
            return Ok(Some(recipient));
        }
    }
    Ok(None)
}
