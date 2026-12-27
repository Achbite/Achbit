use super::*;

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
    Ok(request_text(db, project, &origin)?.map(|_| origin))
}

// Follow only recorded resumptions of this input. Each step uses the Session/run index.
const INPUT_RUNS: &str = "starts AS NOT MATERIALIZED (
    SELECT run_id,sequence,payload_json->>'$.inputMessageId' input,
      coalesce(payload_json->>'$.continuation.runId',payload_json->>'$.reassessedRunId') previous,
      payload_json->>'$.runtimeSnapshot.collaborationRole' role
    FROM journal.session_events WHERE session_id=?1 AND event_type='run.started'
), input_runs AS (
    SELECT * FROM starts WHERE run_id=(SELECT run FROM selected)
    UNION ALL
    SELECT source.* FROM input_runs r JOIN starts source ON source.run_id=r.previous
      AND source.input=r.input AND source.sequence<r.sequence
)";

// A bus wake can acquire a new human request while the resident coordinator is running.
// Only the latest agent composition describes what its next tool call could have seen.
fn session_input(
    db: &Connection,
    project: &str,
    session: &str,
    run: &str,
) -> R<Option<(String, Option<String>, bool)>> {
    let sql = format!("{}, selected(run) AS (VALUES(?2)), {INPUT_RUNS}, current_request AS (
        SELECT e.session_id,e.sequence,e.payload_json FROM journal.session_events e
        JOIN input_runs active ON active.run_id=e.run_id AND active.role='planner'
        JOIN collab_members owner ON owner.session=e.session_id AND owner.project=?3
          AND owner.data->>'$.plannerMandate'=1 AND owner.data->>'$.ownerSessionId'=owner.session
          AND owner.data->>'$.teamRootId'=owner.id
        JOIN collab_session_identity binding ON binding.session_id=owner.session AND binding.project_id=owner.project
        WHERE e.session_id=?1 AND e.run_id=?2 AND e.event_type='context.composed' AND e.payload_json->>'$.purpose'='agent'
        ORDER BY e.sequence DESC LIMIT 1
    ), steering AS (
    SELECT h.run,h.message
    FROM current_request c
    -- Restrict provenance checks to these runs before expanding the composed messages.
    CROSS JOIN input_runs start ON start.role='planner'
    CROSS JOIN human h ON h.run=start.run_id AND h.kind='message.committed' AND h.seq<c.sequence
      AND start.input IS NOT h.message AND start.sequence<h.seq
    CROSS JOIN json_each(CASE WHEN json_type(c.payload_json,'$.messages')='object'
            THEN achbit_context(c.payload_json,c.sequence,(SELECT b.payload_json FROM journal.session_events b
              WHERE b.session_id=c.session_id AND b.sequence=json_extract(c.payload_json,'$.messages.baseV1') AND b.event_type='context.composed'))
            ELSE c.payload_json END,'$.messages') m
      ON m.value->>'$.contributionId'='message:'||h.message
      AND m.value->>'$.role'='user' AND m.value->>'$.contributionKind'='journalMessages'
    WHERE EXISTS(SELECT 1 FROM journal.session_events accepted WHERE accepted.session_id=?1
      AND accepted.event_type='input.accepted' AND (accepted.run_id IS NULL OR accepted.run_id=h.run)
      AND accepted.payload_json->>'$.messageId'=h.message AND accepted.sequence>start.sequence AND accepted.sequence<h.seq)
    ORDER BY h.seq DESC LIMIT 1)
    SELECT run,message,1 AS steered FROM steering
    UNION ALL SELECT run_id,input,0 FROM input_runs WHERE previous IS NULL
    ORDER BY steered DESC LIMIT 1", network::HUMAN_INPUTS);
    Ok(db
        .query_row(&sql, params![session, run, project], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?)
}

fn recorded_request(db: &Connection, project: &str, session: &str, run: &str) -> R<Option<Value>> {
    let has_journal = source::has_journal(db)?;
    let (source_run, message, steered) = if has_journal {
        session_input(db, project, session, run)?
    } else {
        None
    }
    .unwrap_or_else(|| (run.to_owned(), None, false));
    // A wake binds its attempt to the first run. Resuming creates no new assignment.
    let direct =
        message.map(|message| json!({"sessionId":session,"runId":source_run,"messageId":message}));
    if steered {
        return Ok(direct);
    }
    if let Some(origin) = read_json(db, "SELECT json_extract(t.data,'$.userRequest') FROM collab_attempts a
        JOIN collab_tasks t ON t.project=a.project AND t.id=a.task WHERE a.project=? AND a.session=? AND a.run=?
        AND json_type(t.data,'$.userRequest')='object'",params![project,session,source_run])? {
        return Ok(Some(origin));
    }
    let inbox = json_rows(db,"SELECT DISTINCT coalesce(src.data->'$.userRequest',e.payload->'$.userRequest','null')
        FROM collab_attempts a JOIN collab_tasks w ON w.project=a.project AND w.id=a.task AND w.data->>'$.inboxWake'=1
        JOIN collab_external_inputs i ON i.project=w.project AND i.wake_task=w.id
        JOIN collab_deliveries d ON d.project=i.project AND d.id=i.delivery
        JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        LEFT JOIN collab_tasks src ON src.project=e.project AND src.id=e.task
        WHERE a.project=? AND a.session=? AND a.run=?",params![project,session,source_run])?;
    if !inbox.is_empty() {
        return shared_request(db, has_journal, inbox);
    }
    // A coalesced wake can cover several deliveries and returned opinions. Only inherit
    // an origin when every item points to the same initiating user request.
    let reviews = json_rows(db, "WITH wake AS (
        SELECT t.project,t.id,t.member FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        WHERE a.project=? AND a.session=? AND a.run=? AND json_extract(t.data,'$.reviewWake')=1
      ), sources(data) AS (
        SELECT t.data FROM wake w CROSS JOIN collab_attempts d ON d.project=w.project AND json_extract(d.data,'$.review.wakeTaskId')=w.id
        JOIN collab_tasks t ON t.project=d.project AND t.id=d.task
        -- A new notification may have moved the live pointer since this wake ended.
        UNION ALL SELECT t.data FROM wake w CROSS JOIN collab_events e ON e.project=w.project
          AND e.seq>(SELECT min(seq) FROM collab_events WHERE project=w.project AND task=w.id AND type='task.created')
          AND e.type='attempt.review.assigned' AND e.member=w.member AND e.payload->>'$.wakeTaskId'=w.id
        LEFT JOIN collab_attempts d ON d.project=e.project AND d.task=e.task AND d.id=e.attempt
        LEFT JOIN collab_tasks t ON t.project=d.project AND t.id=d.task WHERE ?4
        UNION ALL SELECT t.data FROM wake w JOIN collab_tasks t ON t.project=w.project AND json_extract(t.data,'$.returnWakeId')=w.id
      ) SELECT DISTINCT coalesce(data->'$.userRequest','null') FROM sources", params![project,session,source_run,source_run!=run])?;
    if !reviews.is_empty() {
        return shared_request(db, has_journal, reviews);
    }
    // request_text checks project binding, author and synthetic assignments for every source.
    Ok(direct)
}

fn same_order(a: &Value, b: &Value) -> bool {
    ["sessionId", "messageId", "taskId"]
        .iter()
        .all(|key| a[*key] == b[*key])
}

// Older receipts can name the resumed run. Only combine these when the latest
// recorded run leads back through every cited run to the same original input.
fn shared_request(db: &Connection, has_journal: bool, mut origins: Vec<Value>) -> R<Option<Value>> {
    if origins.len() <= 1 {
        return Ok(origins.pop().filter(Value::is_object));
    }
    let first = &origins[0];
    let (Some(session), Some(message)) = (opt(first, "sessionId"), opt(first, "messageId")) else {
        return Ok(None);
    };
    if !has_journal
        || first.get("taskId").is_some()
        || !origins.iter().all(|o| same_order(o, first))
    {
        return Ok(None);
    }
    let sql = format!("WITH RECURSIVE candidates(run) AS (
        SELECT value->>'$.runId' FROM json_each(?2)
    ), selected(run) AS (
        SELECT c.run FROM candidates c CROSS JOIN starts s ON s.run_id=c.run ORDER BY s.sequence DESC LIMIT 1
    ), {INPUT_RUNS}
    SELECT json_object('sessionId',?1,'runId',run_id,'messageId',input)
    FROM input_runs WHERE previous IS NULL AND input=?3
      AND NOT EXISTS(SELECT run FROM candidates EXCEPT SELECT run_id FROM input_runs)");
    read_json(
        db,
        &sql,
        params![session, serde_json::to_string(&origins)?, message],
    )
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
    },
}

// Only the latest successful, signed attempt can discharge its formal obligation.
// Opinions inherit the order for context, but have no delivery to sign.
fn order_acceptance(db: &Connection, p: &str, origin: &Value) -> R<OrderAcceptance> {
    if let Some(receipt) = acceptance_record(db, p, origin)? {
        return Ok(OrderAcceptance::Published(receipt));
    }
    let mut query = db.prepare(
        "SELECT t.id,a.status,a.data->>'$.review.status',t.data->>'$.classic.orderId' FROM collab_tasks t
         LEFT JOIN collab_attempts a ON a.rowid=(SELECT max(last.rowid) FROM collab_attempts last
             WHERE last.project=t.project AND last.task=t.id)
         WHERE t.project=?1 AND t.data->>'$.ownerSessionId'=?2 AND t.data->>'$.userRequest.sessionId'=?2
         AND t.data->>'$.userRequest.messageId' IS ?3 AND t.data->>'$.userRequest.taskId' IS ?4
         AND json_type(t.data,'$.opinionFor') IS NOT 'object'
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
        if status.as_deref() != Some("succeeded") || review.as_deref() != Some("accepted") {
            pending.push(json!({"taskId":row.get::<_,String>(0)?,"status":status,"review":review}));
        }
    }
    Ok(if count == 0 {
        OrderAcceptance::NoDeliveries
    } else if pending.is_empty() {
        OrderAcceptance::Ready { count, orders }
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
    // Older receipts may point to a resumed run. Match the same order key as acceptance_record.
    let Some(current) = session_request(db, p, session, run)? else {
        return Ok(None);
    };
    if !same_order(&current, origin) {
        return Ok(None);
    }
    Ok(Some(match order_acceptance(db, p, origin)? {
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
    let (count, orders) = match order_acceptance(db, p, &origin)? {
        OrderAcceptance::Published(receipt) => return Ok(receipt),
        OrderAcceptance::NoDeliveries => {
            return Ok(
                json!({"accepted":false,"requiredCount":0,"pending":[],"reason":"no_required_deliveries"}),
            );
        }
        OrderAcceptance::Pending { count, pending } => {
            return Ok(json!({"accepted":false,"requiredCount":count,"pending":pending}));
        }
        OrderAcceptance::Ready { count, orders } => (count, orders),
    };
    let seq = append(
        db,
        p,
        "project.accepted",
        Some(member_id(owner)?),
        None,
        None,
        &json!({"scopeSessionId":session,"userRequest":origin,"requiredCount":count,"orderIds":orders}),
    )?;
    Ok(
        json!({"accepted":true,"requiredCount":count,"acceptanceSequence":team_bus::delivery_seq(db,p,seq)?}),
    )
}

pub(super) fn request_text(db: &Connection, p: &str, origin: &Value) -> R<Option<String>> {
    if let Some(task) = opt(origin, "taskId") {
        return Ok(db
            .query_row(
                "SELECT json_extract(data,'$.title') FROM collab_tasks WHERE project=? AND id=?",
                params![p, task],
                |row| row.get(0),
            )
            .optional()?);
    }
    if let (Some(session), Some(message)) = (opt(origin, "sessionId"), opt(origin, "messageId")) {
        if source::has_journal(db)? {
            return Ok(db.query_row("SELECT json_extract(i.payload_json,'$.content') FROM journal.session_events i
                JOIN collab_session_identity c ON c.session_id=i.session_id AND c.project_id=?
                WHERE i.session_id=? AND i.event_type='message.committed' AND json_extract(i.payload_json,'$.role')='user'
                AND json_extract(i.payload_json,'$.messageId')=? AND NOT EXISTS (
                    SELECT 1 FROM journal.session_events owner WHERE owner.session_id=i.session_id
                    AND owner.event_type='run.started' AND json_extract(owner.payload_json,'$.runtimeSnapshot.projectAssignment')=1
                    AND json_extract(owner.payload_json,'$.inputMessageId')=json_extract(i.payload_json,'$.messageId'))",
                params![p,session,message],|r|r.get(0)).optional()?);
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
) -> R<bool> {
    let review = &attempt["review"];
    if review["status"] != "pending"
        || review["inspectedBy"] == actor["id"]
        || work::current_attempt(task)?["id"] != attempt["id"]
        || !responsible(db, p, task, attempt, actor)?
    {
        return Ok(false);
    }
    let (tid, aid, who) = (id(task, "id")?, id(attempt, "id")?, member_id(actor)?);
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review.ownerId',?1,'$.review.inspectedBy',?1) WHERE project=?2 AND task=?3 AND id=?4",
        params![who,p,tid,aid])?;
    append(
        db,
        p,
        "attempt.review.inspected",
        Some(who),
        Some(tid),
        Some(aid),
        &json!({"decisionId":review["decisionId"]}),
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
