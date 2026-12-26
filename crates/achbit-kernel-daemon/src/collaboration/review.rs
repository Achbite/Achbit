use super::*;
mod basis;
pub(super) use basis::{current_evidence, evidence, recorded_basis, Evidence};

/// Carry a link to the initiating input through delegated work, including nested assignments.
/// The Session input is authoritative; the caller cannot supply a replacement user request.
pub(super) fn session_request(
    db: &Connection,
    project: &str,
    session: &str,
    run: &str,
) -> R<Option<Value>> {
    let Some(origin) = recorded_request(db, project, session, run)? else {
        return Ok(None);
    };
    // Older stores can already contain a pointer to a project-generated user row.
    Ok(resolve_request(db, project, &origin)?.map(|(source, _)| source))
}

// A bus wake can acquire a new human request while the resident coordinator is running.
// Only the latest agent composition describes what its next tool call could have seen.
fn composed_steering(
    db: &Connection,
    project: &str,
    session: &str,
    run: &str,
    failed_request: Option<&str>,
) -> R<Option<Value>> {
    let sql = format!("{} , current_request AS (
        SELECT e.session_id,e.sequence,e.payload_json FROM journal.session_events e
        JOIN collab_members owner ON owner.session=e.session_id AND owner.project=?3
          AND owner.data->>'$.plannerMandate'=1 AND owner.data->>'$.ownerSessionId'=owner.session
          AND owner.data->>'$.teamRootId'=owner.id
        JOIN collab_session_identity binding ON binding.session_id=owner.session AND binding.project_id=owner.project
        WHERE e.session_id=?1 AND e.run_id=?2 AND e.event_type='context.composed' AND e.payload_json->>'$.purpose'='agent'
          AND (?4 IS NULL OR (e.payload_json->>'$.providerRequestId'=?4 AND e.sequence<(
            SELECT f.sequence FROM journal.session_events f WHERE f.session_id=?1 AND f.run_id=?2
              AND f.event_type='run.failure.recorded')))
        ORDER BY e.sequence DESC LIMIT 1
    )
    SELECT json_object('sessionId',?1,'runId',?2,'messageId',h.message)
    FROM current_request c, json_each(CASE WHEN json_type(c.payload_json,'$.messages')='object'
            THEN achbit_context(c.payload_json,c.sequence,(SELECT b.payload_json FROM journal.session_events b
              WHERE b.session_id=c.session_id AND b.sequence=json_extract(c.payload_json,'$.messages.baseV1') AND b.event_type='context.composed'))
            ELSE c.payload_json END,'$.messages') m
    JOIN human h ON h.run=?2 AND h.kind='message.committed' AND h.seq<c.sequence
      AND m.value->>'$.contributionId'='message:'||h.message
      AND m.value->>'$.role'='user' AND m.value->>'$.contributionKind'='journalMessages'
    JOIN journal.session_events start ON start.session_id=?1 AND start.run_id=?2 AND start.event_type='run.started'
      AND start.payload_json->>'$.runtimeSnapshot.collaborationRole'='planner'
      AND start.payload_json->>'$.inputMessageId' IS NOT h.message AND start.sequence<h.seq
    WHERE EXISTS(SELECT 1 FROM journal.session_events accepted WHERE accepted.session_id=?1
      AND accepted.event_type='input.accepted' AND (accepted.run_id IS NULL OR accepted.run_id=?2)
      AND accepted.payload_json->>'$.messageId'=h.message AND accepted.sequence>start.sequence AND accepted.sequence<h.seq
      AND NOT EXISTS(SELECT 1 FROM journal.session_events reply WHERE reply.session_id=?1 AND reply.run_id=?2
          AND reply.event_type IN ('interaction.resolved','plan.revision.requested')
          AND reply.payload_json->>'$.commandId'=accepted.payload_json->>'$.commandId'))
    ORDER BY h.seq DESC LIMIT 1", network::HUMAN_INPUTS);
    read_json(db, &sql, params![session, run, project, failed_request])
}

fn recorded_request(db: &Connection, project: &str, session: &str, run: &str) -> R<Option<Value>> {
    let has_journal = source::has_journal(db)?;
    if has_journal {
        if let Some(origin) = composed_steering(db, project, session, run, None)? {
            return Ok(Some(origin));
        }
    }
    if let Some(origin) = read_json(db, "SELECT json_extract(t.data,'$.userRequest') FROM collab_attempts a
        JOIN collab_tasks t ON t.project=a.project AND t.id=a.task WHERE a.project=? AND a.session=? AND a.run=?
        AND json_type(t.data,'$.userRequest')='object'",params![project,session,run])? {
        return Ok(Some(origin));
    }
    if let Some(origin) = read_json(db,"SELECT min(coalesce(src.data->'$.userRequest',e.payload->'$.userRequest'))
        FROM collab_attempts a JOIN collab_tasks w ON w.project=a.project AND w.id=a.task AND w.data->>'$.inboxWake'=1
        JOIN collab_external_inputs i ON i.project=w.project AND i.wake_task=w.id
        JOIN collab_deliveries d ON d.project=i.project AND d.id=i.delivery
        JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        LEFT JOIN collab_tasks src ON src.project=e.project AND src.id=e.task
        WHERE a.project=? AND a.session=? AND a.run=?
        HAVING count(*)=count(coalesce(src.data->'$.userRequest',e.payload->'$.userRequest'))
        AND count(DISTINCT coalesce(src.data->'$.userRequest',e.payload->'$.userRequest'))=1",params![project,session,run])? {
        return Ok(Some(origin));
    }
    // A coalesced wake can cover several deliveries and returned opinions. Only inherit
    // an origin when every item points to the same initiating user request.
    if let Some(origin) = read_json(db, "WITH wake AS (
        SELECT t.project,t.id FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        WHERE a.project=? AND a.session=? AND a.run=? AND json_extract(t.data,'$.reviewWake')=1
      ), sources(data) AS (
        SELECT t.data FROM wake w JOIN collab_attempts d ON d.project=w.project AND json_extract(d.data,'$.review.wakeTaskId')=w.id
        JOIN collab_tasks t ON t.project=d.project AND t.id=d.task
        UNION ALL SELECT t.data FROM wake w JOIN collab_tasks t ON t.project=w.project AND json_extract(t.data,'$.returnWakeId')=w.id
      ) SELECT min(json_extract(data,'$.userRequest')) FROM sources
      HAVING count(*)=count(CASE WHEN json_type(data,'$.userRequest')='object' THEN 1 END)
        AND count(DISTINCT json_extract(data,'$.userRequest'))=1", params![project,session,run])? {
        return Ok(Some(origin));
    }
    if !has_journal {
        return Ok(None);
    }
    // A system wake can carry a later human instruction through a failed
    // provider request. The wake itself can never pass the user text check.
    let start: Option<(String, i64, bool)> = db.query_row(
        "SELECT i.payload_json->>'$.messageId', i.sequence, json_type(s.payload_json,'$.continuation') IS NOT NULL
        FROM journal.session_events s JOIN collab_session_identity c ON c.session_id=s.session_id AND c.project_id=?
        JOIN journal.session_events i ON i.session_id=s.session_id AND i.event_type='message.committed'
          AND json_extract(i.payload_json,'$.messageId')=json_extract(s.payload_json,'$.inputMessageId')
        WHERE s.session_id=? AND s.run_id=? AND s.event_type='run.started'
          AND ((i.payload_json->>'$.role'='user' AND coalesce(s.payload_json->>'$.runtimeSnapshot.projectAssignment',0)=0)
            OR (i.payload_json->>'$.role'='system' AND s.payload_json->>'$.runtimeSnapshot.projectAssignment'=1
                AND json_type(s.payload_json,'$.continuation')='object'))",
        params![project,session,run], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional()?;
    let Some((message, committed, continued)) = start else {
        return Ok(None);
    };
    if continued {
        return continued_request(db, project, session, run, &message, committed);
    }
    Ok(Some(
        json!({"sessionId":session,"runId":run,"messageId":message}),
    ))
}

pub(super) fn link_request(
    db: &Connection,
    p: &str,
    mut task: Value,
    origin: Option<Value>,
) -> R<Value> {
    if let Some(origin) = origin {
        if task["requiredForAcceptance"] != false && acceptance_record(db, p, &origin)?.is_some() {
            return fail("This request has already been accepted");
        }
        db.execute("UPDATE collab_tasks SET data=json_set(data,'$.userRequest',json(?)) WHERE project=? AND id=?",
            params![origin.to_string(),p,id(&task,"id")?])?;
        task["userRequest"] = origin;
    }
    Ok(task)
}

fn acceptance_record(db: &Connection, p: &str, origin: &Value) -> R<Option<Value>> {
    let record: Option<(i64, i64)> = db.query_row(
        "SELECT seq,payload->>'$.requiredCount' FROM collab_events WHERE project=?1 AND type='project.accepted'
         AND payload->>'$.userRequest.sessionId' IS ?2 AND payload->>'$.userRequest.messageId' IS ?3
         AND payload->>'$.userRequest.taskId' IS ?4 ORDER BY seq LIMIT 1",
        params![p,opt(origin,"sessionId"),opt(origin,"messageId"),opt(origin,"taskId")],
        |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?;
    record
        .map(|(seq, count)| {
            Ok(json!({"accepted":true,"requiredCount":count,
        "acceptanceSequence":team_bus::delivery_seq(db,p,seq)?}))
        })
        .transpose()
}

fn coordinates(owner: &Value, session: &str) -> bool {
    owner["plannerMandate"] == true
        && owner["ownerSessionId"] == session
        && owner["teamRootId"] == owner["id"]
}

enum OrderAcceptance {
    Published(Value),
    NoDeliveries,
    Pending {
        count: usize,
        pending: Vec<Value>,
    },
    Ready {
        count: usize,
        orders: std::collections::BTreeSet<String>,
        basis: Value,
    },
}

// Only the latest successful, signed attempt can discharge its formal obligation.
fn order_acceptance(db: &Connection, p: &str, origin: &Value) -> R<OrderAcceptance> {
    if let Some(receipt) = acceptance_record(db, p, origin)? {
        return Ok(OrderAcceptance::Published(receipt));
    }
    let basis = evidence(db, p, origin)?.map(|v| v.stamp);
    let mut query = db.prepare(
        "SELECT t.id,a.status,a.data->>'$.review.status',t.data->>'$.classic.orderId',
                a.data->'$.review.reviewBasis' FROM collab_tasks t
         LEFT JOIN collab_attempts a ON a.rowid=(SELECT max(last.rowid) FROM collab_attempts last
             WHERE last.project=t.project AND last.task=t.id)
         WHERE t.project=?1 AND t.data->>'$.ownerSessionId'=?2 AND t.data->>'$.userRequest.sessionId'=?2
         AND t.data->>'$.userRequest.messageId' IS ?3 AND t.data->>'$.userRequest.taskId' IS ?4
         -- Older opinions have a request and a sender but no explicit acceptance flag.
         AND json_type(t.data,'$.opinionFor') IS NULL
         AND COALESCE(t.data->>'$.requiredForAcceptance',1)=1
         AND (t.data->>'$.requestedBy' IS NOT NULL OR t.id=?4)
         ORDER BY t.rowid")?;
    let mut rows = query.query(params![
        p,
        id(origin, "sessionId")?,
        opt(origin, "messageId"),
        opt(origin, "taskId")
    ])?;
    let mut count = 0;
    let mut orders = std::collections::BTreeSet::<String>::new();
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        count += 1;
        if let Some(order) = row.get(3)? {
            orders.insert(order);
        }
        let status: Option<String> = row.get(1)?;
        let review: Option<String> = row.get(2)?;
        let signed: Option<Value> = row
            .get::<_, Option<String>>(4)?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        if status.as_deref() != Some("succeeded") || review.as_deref() != Some("accepted") {
            pending.push(json!({"taskId":row.get::<_,String>(0)?,"status":status,"review":review}));
        } else if basis.is_none() || signed != basis {
            pending.push(json!({"taskId":row.get::<_,String>(0)?,"status":status,"review":review,"reason":"request_version_unverified"}));
        }
    }
    Ok(if count == 0 {
        OrderAcceptance::NoDeliveries
    } else if pending.is_empty() {
        OrderAcceptance::Ready {
            count,
            orders,
            basis: basis.ok_or_else(|| Failure("Cannot verify the original request".into()))?,
        }
    } else {
        OrderAcceptance::Pending { count, pending }
    })
}

/// A review can cover a different order from the one this turn can publish.
pub(super) fn order_status(
    db: &Connection,
    p: &str,
    command: &Value,
    owner: &Value,
    task: &Value,
) -> R<Option<Value>> {
    let (Some(session), Some(run)) = (opt(command, "sessionId"), opt(command, "runId")) else {
        return Ok(None);
    };
    let origin = &task["userRequest"];
    if !coordinates(owner, session) || origin["sessionId"] != session {
        return Ok(None);
    }
    let Some(current) = session_request(db, p, session, run)? else {
        return Ok(None);
    };
    if current != *origin
        && (current["messageId"] != origin["messageId"]
            || !resolve_request(db, p, origin)?.is_some_and(|(source, _)| source == current))
    {
        return Ok(None);
    }
    Ok(Some(match order_acceptance(db, p, &current)? {
        OrderAcceptance::NoDeliveries => return Ok(None),
        OrderAcceptance::Pending { count, pending } => json!({
            "status":"pending", "requiredCount":count, "pendingCount":pending.len()
        }),
        OrderAcceptance::Ready { count, .. } => json!({
            "status":"ready", "requiredCount":count, "pendingCount":0
        }),
        OrderAcceptance::Published(receipt) => json!({
            "status":"accepted", "requiredCount":receipt["requiredCount"],
            "acceptanceSequence":receipt["acceptanceSequence"]
        }),
    }))
}

// Recheck eligibility in the same storage transaction that records closure.
pub(super) fn accept_request(db: &Connection, p: &str, command: &Value, owner: &Value) -> R<Value> {
    let session = id(command, "sessionId")?;
    if !coordinates(owner, session) {
        return fail("Only the conversation coordinator can accept its order");
    }
    let origin = session_request(db, p, session, id(command, "runId")?)?
        .filter(|request| request["sessionId"] == session)
        .ok_or_else(|| Failure("No single originating order for this coordinator turn".into()))?;
    let (count, orders, basis) = match order_acceptance(db, p, &origin)? {
        OrderAcceptance::Published(receipt) => return Ok(receipt),
        OrderAcceptance::NoDeliveries => {
            return Ok(
                json!({"accepted":false,"requiredCount":0,"pending":[],"reason":"no_required_deliveries"}),
            );
        }
        OrderAcceptance::Pending { count, pending } => {
            return Ok(json!({"accepted":false,"requiredCount":count,"pending":pending}));
        }
        OrderAcceptance::Ready {
            count,
            orders,
            basis,
        } => (count, orders, basis),
    };
    let seq = append(
        db,
        p,
        "project.accepted",
        Some(member_id(owner)?),
        None,
        None,
        &json!({"scopeSessionId":session,"userRequest":origin,"reviewBasis":basis,"requiredCount":count,"orderIds":orders}),
    )?;
    Ok(
        json!({"accepted":true,"requiredCount":count,"acceptanceSequence":team_bus::delivery_seq(db,p,seq)?}),
    )
}

pub(super) fn request_text(db: &Connection, p: &str, origin: &Value) -> R<Option<String>> {
    Ok(resolve_request(db, p, origin)?.map(|(_, text)| text))
}

// provider.continue reuses the initiating message without submitting it again.
// Each link must resume the preceding failed run in this same Session. Walking
// strictly backwards also prevents a malformed cycle from creating an origin.
fn continued_request(
    db: &Connection,
    project: &str,
    session: &str,
    run: &str,
    message: &str,
    committed: i64,
) -> R<Option<Value>> {
    let mut stmt = db.prepare(
        "WITH RECURSIVE chain(run_id,seq,link,request) AS (
            SELECT run_id,sequence,payload_json->'$.continuation',NULL
            FROM journal.session_events start
            WHERE session_id=?1 AND run_id=?2 AND event_type='run.started'
                AND NOT EXISTS(SELECT 1 FROM journal.session_events other WHERE other.session_id=?1
                    AND other.run_id=?2 AND other.event_type='run.started' AND other.sequence!=start.sequence)
            UNION ALL
            SELECT p.run_id,p.sequence,p.payload_json->'$.continuation',c.link->>'$.providerRequestId'
            FROM chain c JOIN journal.session_events p ON p.session_id=?1 AND p.event_type='run.started'
                AND p.run_id=c.link->>'$.runId' AND p.payload_json->>'$.inputMessageId'=?3
            JOIN journal.session_events f ON f.session_id=p.session_id AND f.run_id=p.run_id
                AND f.event_type='run.settled' AND f.payload_json->>'$.outcome'='failed'
            JOIN journal.session_events failure ON failure.session_id=p.session_id AND failure.run_id=p.run_id
                AND failure.event_type='run.failure.recorded'
                AND failure.payload_json->>'$.providerRequestId'=c.link->>'$.providerRequestId'
            WHERE json_type(c.link,'$.runId')='text' AND p.run_id!=''
                AND json_type(c.link,'$.providerRequestId')='text' AND trim(c.link->>'$.providerRequestId')!=''
                AND ?4<p.sequence AND p.sequence<failure.sequence AND failure.sequence<f.sequence AND f.sequence<c.seq
                AND NOT EXISTS(SELECT 1 FROM journal.session_events other WHERE other.session_id=?1
                    AND other.run_id=p.run_id AND other.event_type='run.failure.recorded' AND other.sequence!=failure.sequence)
                AND NOT EXISTS(SELECT 1 FROM journal.session_events other WHERE other.session_id=?1
                    AND other.run_id=p.run_id AND other.event_type='run.started' AND other.sequence!=p.sequence)
                AND NOT EXISTS(SELECT 1 FROM journal.session_events other WHERE other.session_id=?1
                    AND other.event_type='run.started' AND other.sequence>p.sequence AND other.sequence<c.seq)
        ) SELECT run_id,request FROM chain WHERE request IS NOT NULL
            AND EXISTS(SELECT 1 FROM chain WHERE link IS NULL) ORDER BY seq DESC",
    )?;
    let mut rows = stmt.query(params![session, run, message, committed])?;
    let mut first = None;
    while let Some(row) = rows.next()? {
        let prior: String = row.get(0)?;
        let request: String = row.get(1)?;
        if let Some(steering) = composed_steering(db, project, session, &prior, Some(&request))? {
            return Ok(Some(steering));
        }
        first = Some(prior);
    }
    Ok(first.map(|run| json!({"sessionId":session,"runId":run,"messageId":message})))
}

// Resolve both newly delegated work and existing references without rewriting
// saved tasks or published decisions.
fn resolve_request(db: &Connection, p: &str, origin: &Value) -> R<Option<(Value, String)>> {
    if let Some(task) = opt(origin, "taskId") {
        // A manual order points to itself. A member's assignment, even in the
        // same project, cannot become a substitute for the initiating request.
        return Ok(db
            .query_row(
                "SELECT data->>'$.title' FROM collab_tasks WHERE project=?1 AND id=?2
                 AND data->>'$.requestedBy' IS NULL AND data->>'$.userRequest.taskId'=id
                 AND data->>'$.userRequest.sessionId' IS ?3
                 AND (?3 IS NULL OR EXISTS(SELECT 1 FROM collab_session_identity
                       WHERE session_id=?3 AND project_id=?1))",
                params![p, task, opt(origin, "sessionId")],
                |row| row.get(0),
            )
            .optional()?
            .map(|text| (origin.clone(), text)));
    }
    if let (Some(session), Some(message), Some(run)) = (
        opt(origin, "sessionId"),
        opt(origin, "messageId"),
        opt(origin, "runId"),
    ) {
        if source::has_journal(db)? {
            // A resident planner can receive a real human input during a bus wake.
            // Legacy direct runs may predate input.accepted, but a conflicting
            // acceptance or a second start for the same run is never authoritative.
            let input: Option<(String, i64, bool)> = db.query_row(
                "SELECT i.payload_json->>'$.content',i.sequence,
                    s.payload_json->>'$.inputMessageId' IS ?3 AND json_type(s.payload_json,'$.continuation') IS NOT NULL
                FROM journal.session_events i
                JOIN collab_session_identity c ON c.session_id=i.session_id AND c.project_id=?1
                JOIN journal.session_events s ON s.session_id=i.session_id AND s.run_id=?4 AND s.event_type='run.started'
                WHERE i.session_id=?2 AND i.event_type='message.committed' AND i.payload_json->>'$.role'='user'
                AND i.payload_json->>'$.messageId'=?3 AND json_type(i.payload_json,'$.content')='text'
                AND ((s.payload_json->>'$.inputMessageId'=?3 AND i.sequence<s.sequence)
                     OR (i.run_id=?4 AND i.sequence>s.sequence))
                AND json_type(i.payload_json,'$.assignmentTaskId') IS NULL AND json_type(i.payload_json,'$.branchOrigin') IS NULL
                AND coalesce((SELECT a.payload_json->>'$.messageId' IS ?3 AND a.payload_json->>'$.text' IS i.payload_json->>'$.content'
                    FROM journal.session_events a WHERE a.session_id=i.session_id AND a.event_type='input.accepted'
                    AND a.sequence<i.sequence ORDER BY a.sequence DESC LIMIT 1),
                    s.payload_json->>'$.runtimeSnapshot.projectAssignment' IS NULL)
                AND NOT EXISTS(SELECT 1 FROM journal.session_events other WHERE other.session_id=s.session_id
                    AND other.run_id=s.run_id AND other.event_type='run.started' AND other.sequence!=s.sequence)
                AND NOT EXISTS(SELECT 1 FROM journal.session_events child WHERE child.session_id=i.session_id
                    AND child.sequence=1 AND child.event_type='session.created' AND json_type(child.payload_json,'$.agentContext')='object')
                AND NOT EXISTS(SELECT 1 FROM journal.session_events edit WHERE edit.session_id=i.session_id
                    AND edit.event_type='conversation.revised' AND edit.sequence>i.sequence
                    AND i.sequence BETWEEN edit.payload_json->>'$.fromSequence' AND edit.payload_json->>'$.throughSequence')
                AND NOT EXISTS (
                    SELECT 1 FROM journal.session_events owner WHERE owner.session_id=i.session_id
                    AND owner.event_type='run.started' AND json_extract(owner.payload_json,'$.runtimeSnapshot.projectAssignment') IS NOT NULL
                    AND json_extract(owner.payload_json,'$.inputMessageId')=json_extract(i.payload_json,'$.messageId'))",
                params![p,session,message,run], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
            let Some((text, committed, continued)) = input else {
                return Ok(None);
            };
            if continued {
                // A saved task must never be relabelled with another message.
                return Ok(continued_request(db, p, session, run, message, committed)?
                    .filter(|source| source["messageId"] == message)
                    .map(|source| (source, text)));
            }
            return Ok(Some((origin.clone(), text)));
        }
    }
    Ok(None)
}

pub(super) fn owner(db: &Connection, p: &str, task: &Value) -> R<Option<Value>> {
    if task.get("supervises").is_some()
        || task.get("ruleId").is_some()
        || task.get("reviewWake").is_some()
        || task.get("opinionFor").is_some()
    {
        return Ok(None);
    }
    let worker = id(task, "memberId")?;
    if let Some(owner) = supervision::owner(db, p, task, &[worker.to_owned()])? {
        return Ok(Some(owner));
    }
    let Some(recipient) = opt(task, "requestedBy") else {
        return Ok(None);
    };
    let frozen:Option<String>=db.query_row("SELECT id FROM collab_attempts WHERE project=? AND task=? AND data->>'$.review.ownerId'=? AND data->>'$.review.status'='pending' AND rowid=(SELECT max(rowid) FROM collab_attempts WHERE project=? AND task=?)",params![p,id(task,"id")?,recipient,p,id(task,"id")?],|r|r.get(0)).optional()?;
    if let Some(a) = frozen {
        if terminal::retired_return(db, p, &a, worker, recipient)? {
            let owner = enabled_member(db, p, recipient)?;
            if supervision::planner_mandate(db, &owner)? {
                return Ok(Some(owner));
            }
        }
    }
    Ok(None)
}

pub(super) fn responsible(
    db: &Connection,
    p: &str,
    task: &Value,
    attempt: &Value,
    actor: &Value,
) -> R<bool> {
    Ok(
        (attempt["review"]["ownerId"] == actor["id"] || attempt["review"].get("ownerId").is_none())
            && owner(db, p, task)?.is_some_and(|m| m["id"] == actor["id"]),
    )
}

pub(super) fn inspected(
    db: &Connection,
    p: &str,
    task: &Value,
    attempt: &Value,
    actor: &Value,
    basis: Option<&Value>,
) -> R<bool> {
    let review = &attempt["review"];
    if review["status"] != "pending"
        || task["userRequest"].is_object() && basis.is_none()
        || (review["inspectedBy"] == actor["id"]
            && &review["inspectionBasis"] == basis.unwrap_or(&Value::Null))
        || work::current_attempt(task)?["id"] != attempt["id"]
        || !responsible(db, p, task, attempt, actor)?
    {
        return Ok(false);
    }
    let (tid, aid, who) = (id(task, "id")?, id(attempt, "id")?, member_id(actor)?);
    let mut inspected = review.clone();
    inspected["ownerId"] = json!(who);
    inspected["inspectedBy"] = json!(who);
    if let Some(basis) = basis {
        // Another window of the same coordinator can still hold the previous
        // decision. Never retarget a command or an independent review in flight.
        if review["reviewBasis"] != *basis
            && review["opinionStatus"].is_null()
            && task["classic"].is_null()
        {
            inspected["decisionId"] = json!(random_id(db)?);
            inspected["reviewBasis"] = basis.clone();
        }
        inspected["inspectionBasis"] = basis.clone();
    }
    db.execute(
        "UPDATE collab_attempts SET data=json_set(data,'$.review',json(?)) WHERE project=? AND task=? AND id=?",
        params![inspected.to_string(),p,tid,aid],
    )?;
    append(
        db,
        p,
        "attempt.review.inspected",
        Some(who),
        Some(tid),
        Some(aid),
        &json!({"decisionId":inspected["decisionId"],"reviewBasis":basis}),
    )?;
    Ok(true)
}

/// Re-arm a failed review notification once during Session Service recovery. The actual
/// delivery, decision identity, previous error, and any supervision remain in the ledger.
pub(super) fn recover_wakes(db: &Connection) -> R<()> {
    let rows=json_rows(db,"SELECT json_object('project',a.project,'task',a.task,'attempt',a.id,
            'owner',json_extract(a.data,'$.review.ownerId'),'failedWakeTaskId',w.id,'failedWakeAttemptId',wa.id,
            'reason',json_extract(wa.data,'$.result'))
        FROM collab_attempts a JOIN collab_tasks w ON w.project=a.project AND w.id=json_extract(a.data,'$.review.wakeTaskId')
        JOIN collab_attempts wa ON wa.rowid=(SELECT max(x.rowid) FROM collab_attempts x WHERE x.project=w.project AND x.task=w.id)
        WHERE a.status='succeeded' AND json_extract(a.data,'$.review.status')='pending' AND json_extract(w.data,'$.reviewWake')=1
        AND json_type(a.data,'$.review.recovery') IS NULL AND w.status='failed' AND wa.status='failed'
        AND NOT (coalesce(wa.data->>'$.supervision.ownerRole','') IN ('specialist','coordinator')
            AND coalesce(wa.data->>'$.supervision.status','')='assigned'
            AND (wa.data->>'$.supervision.triageTaskId' IS NULL OR EXISTS(
                SELECT 1 FROM collab_tasks triage WHERE triage.project=wa.project AND triage.id=wa.data->>'$.supervision.triageTaskId'
                AND triage.status IN ('queued','running','waiting'))))
        AND a.rowid=(SELECT max(x.rowid) FROM collab_attempts x WHERE x.project=a.project AND x.task=a.task)
        ORDER BY a.project,a.rowid",[])?;
    let mut projects = std::collections::BTreeSet::new();
    for item in rows {
        let (p, t, a) = (
            id(&item, "project")?,
            id(&item, "task")?,
            id(&item, "attempt")?,
        );
        let recovery = json!({"failedWakeTaskId":item["failedWakeTaskId"],"failedWakeAttemptId":item["failedWakeAttemptId"],"reason":item["reason"]});
        db.execute("UPDATE collab_attempts SET data=json_set(json_remove(data,'$.review.wakeTaskId'),'$.review.recovery',json(?))
            WHERE project=? AND task=? AND id=?",params![recovery.to_string(),p,t,a])?;
        append(
            db,
            p,
            "attempt.review.recovered",
            opt(&item, "owner"),
            Some(t),
            Some(a),
            &recovery,
        )?;
        projects.insert(p.to_owned());
    }
    for p in projects {
        wake_idle(db, &p)?;
    }
    Ok(())
}

/// Coalesce pending deliveries before waking an idle coordinator. A running coordinator
/// receives the ordinary task.result through its mailbox and needs no parallel run.
pub(super) fn wake_idle(db: &Connection, p: &str) -> R<()> {
    opinion::reconcile_configured(db, p)?;
    let rows = json_rows(db, "SELECT json_object('task',a.task,'attempt',a.id,'owner',json_extract(a.data,'$.review.ownerId'))
        FROM collab_attempts a WHERE a.project=? AND a.status='succeeded'
        AND json_extract(a.data,'$.review.status')='pending' AND json_type(a.data,'$.review.ownerId')='text'
        AND coalesce(a.data->>'$.review.classicWaiting',0)=0
        AND coalesce(a.data->>'$.review.opinionStatus','ready')='ready' AND json_type(a.data,'$.review.wakeTaskId') IS NULL
        AND a.rowid=(SELECT MAX(x.rowid) FROM collab_attempts x WHERE x.project=a.project AND x.task=a.task)
        ORDER BY a.rowid",[p])?;
    for item in rows {
        let (tid, aid, who) = (
            id(&item, "task")?,
            id(&item, "attempt")?,
            id(&item, "owner")?,
        );
        let original = work::task(db, p, tid)?;
        let Some(actor) = owner(db, p, &original)?.filter(|m| m["id"] == who) else {
            continue;
        };
        let registration = registration(db, id(&actor, "registrationId")?)?;
        if registration["launchMode"] == "manual" {
            continue;
        }
        // A reviewer may return A1, then wait for A2 inside the same coordinator
        // duty. After restart the parked duty must own A2 before native.next
        // can admit it. Reuse its exact reply key instead of allocating a second Loop.
        let parked:Option<String>=db.query_row("SELECT w.id FROM collab_tasks w JOIN collab_attempts a
            ON a.project=w.project AND a.task=w.id WHERE w.project=?1 AND w.member=?2 AND w.data->>'$.reviewWake'=1
            AND a.rowid=(SELECT max(x.rowid) FROM collab_attempts x WHERE x.project=w.project AND x.task=w.id)
            AND ((a.status IN ('waiting','queued') AND a.data->>'$.recoverySessionId'=?5 AND a.data->>'$.replyTo' IN (?3,?4))
             OR (a.status='running' AND EXISTS(SELECT 1 FROM collab_waits wait WHERE wait.project=a.project AND wait.session=a.session
                 AND wait.run=a.run AND wait.reply_to IN (?3,?4)))) ORDER BY w.rowid LIMIT 1",
            params![p,who,tid,aid,opt(&actor, "sessionId")],|row|row.get(0)).optional()?;
        if parked.is_none() && supervision::busy(db, p, &actor, tid)? {
            continue;
        }
        let queued: Option<String> = if parked.is_some() {
            parked
        } else {
            db.query_row(
                "SELECT id FROM collab_tasks WHERE project=? AND member=? AND status='queued'
            AND json_extract(data,'$.reviewWake') IS 1 ORDER BY rowid LIMIT 1",
                params![p, who],
                |r| r.get(0),
            )
            .optional()?
        };
        let wake = match queued {
            Some(id) => id,
            None => {
                let prompt = format!("Review delivered project work. Start with task {tid}, attempt {aid}. Use projectInspect for each pending attempt assigned to you and compare its evidence with the original request. Record each decision with projectReview. Ask the user about decisions outside your mandate.");
                let work = work::create(db, p, who, &prompt, None, &[])?;
                let id = id(&work, "id")?.to_owned();
                db.execute("UPDATE collab_tasks SET data=json_set(data,'$.reviewWake',json('true')) WHERE project=? AND id=?",params![p,id])?;
                id
            }
        };
        db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review.wakeTaskId',?) WHERE project=? AND task=? AND id=?",params![wake,p,tid,aid])?;
        append(
            db,
            p,
            "attempt.review.assigned",
            Some(who),
            Some(tid),
            Some(aid),
            &json!({"wakeTaskId":wake}),
        )?;
    }
    let queued = json_rows(db, "SELECT data FROM collab_tasks WHERE project=? AND status='queued' AND json_extract(data,'$.reviewWake') IS 1",[p])?;
    for wake in queued {
        if !admitted(db, p, &wake)? {
            work::task_action(db, p, "task.cancel", &json!({"taskId":wake["id"]}), None)?;
        }
    }
    Ok(())
}

pub(super) fn admitted(db: &Connection, p: &str, wake: &Value) -> R<bool> {
    if wake["reviewWake"] != true {
        return Ok(true);
    }
    if opinion::return_admitted(db, p, wake)? {
        return Ok(true);
    }
    let rows = json_rows(db,"SELECT t.data FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project AND a.task=t.id
        WHERE a.project=? AND json_extract(a.data,'$.review.wakeTaskId')=? AND json_extract(a.data,'$.review.status')='pending'
        AND a.rowid=(SELECT MAX(x.rowid) FROM collab_attempts x WHERE x.project=a.project AND x.task=a.task)",
        params![p,id(wake,"id")?])?;
    for original in rows {
        if owner(db, p, &original)?.is_some_and(|m| m["id"] == wake["memberId"]) {
            return Ok(true);
        }
    }
    Ok(false)
}
