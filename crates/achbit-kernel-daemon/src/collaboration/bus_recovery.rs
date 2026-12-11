//! Append overlooked workflow facts after the old cursor. Original audit IDs,
//! occurrence times and the source attempt identify their position in the workflow.
use super::*;

fn historic_scope(
    db: &Connection,
    p: &str,
    task: Option<&str>,
    session: Option<&str>,
) -> R<Option<String>> {
    // An appointment can move. Only an originating task, an earlier event of that task,
    // or the original coordinator session identifies the historical conversation.
    Ok(db.query_row("SELECT session_id FROM collab_session_identity WHERE project_id=?1 AND session_id=coalesce(
        (SELECT data->>'$.ownerSessionId' FROM collab_tasks WHERE project=?1 AND id=?2),
        (SELECT session FROM collab_session_bus WHERE project=?1 AND task=?2 ORDER BY audit_seq LIMIT 1),
        (SELECT session FROM collab_session_bus WHERE project=?1 AND session=?3 LIMIT 1),
        (SELECT session FROM collab_members WHERE project=?1 AND session=?3 AND data->>'$.plannerMandate'=1))",
        params![p,task,session],|r|r.get(0)).optional()?)
}

fn dispatch(
    db: &Connection,
    p: &str,
    aid: &str,
    worker: &str,
    prev: &str,
    facts: &mut Value,
) -> R<()> {
    let current=read_json(db,"SELECT json_object('revisionOf',data->>'$.revisionOf','userRetryOf',data->>'$.userRetryOf','supervisedRetryOf',data->>'$.supervisedRetryOf','decisionId',data->>'$.revisionDecisionId','supervisor',data->>'$.supervisedRetryBy','status',status) FROM collab_attempts WHERE project=? AND id=?",params![p,aid])?;
    let Some(a) = current else {
        return Ok(());
    };
    let revision = a["revisionOf"] == prev;
    if !revision && a["supervisedRetryOf"] != prev && a["userRetryOf"] != prev {
        return Ok(());
    }
    let decider = if revision {
        db.query_row(
            "SELECT data->>'$.review.decidedBy' FROM collab_attempts WHERE project=? AND id=?",
            params![p, prev],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
    } else {
        None
    };
    let sender = decider
        .as_deref()
        .or_else(|| opt(&a, "supervisor"))
        .unwrap_or(if a["userRetryOf"] == prev {
            "@user"
        } else {
            "@host"
        });
    facts["dispatch"] = json!(if revision { "revision" } else { "retry" });
    facts["senderId"] = json!(sender);
    facts["tags"] = json!(["assignment"]);
    if revision {
        facts["decisionId"] = a["decisionId"].clone();
    }
    let claim=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_events WHERE project=? AND attempt=? AND type='attempt.running')",params![p,aid],|r|r.get::<_,bool>(0))?;
    let state = if claim || a["status"] == "running" {
        Some("accepted")
    } else if a["status"] == "queued" {
        Some("pending")
    } else {
        None
    };
    if let Some(state) = state {
        db.execute("INSERT INTO collab_assignments(project,delivery,attempt,sender,recipient,state) VALUES(?,?,?,?,?,?) ON CONFLICT DO NOTHING",params![p,format!("assignment:{aid}"),aid,sender,worker,state])?;
        let key: String = db.query_row(
            "SELECT delivery FROM collab_assignments WHERE project=? AND attempt=?",
            params![p, aid],
            |r| r.get(0),
        )?;
        facts["deliveryId"] = json!(key);
    }
    Ok(())
}

fn restored_plan_outcome(
    db: &Connection,
    p: &str,
    scope: &str,
    actor: &str,
    task: Option<&str>,
    attempt: Option<&str>,
    wait: &Value,
) -> R<()> {
    if !source::has_journal(db)? {
        return Ok(());
    }
    let Some(plan) = opt(wait, "planId") else {
        return Ok(());
    };
    let row=read_json(db,"SELECT json_object('sourceEventId',event_id,'sourceSequence',sequence,'type',event_type,'occurredAt',occurred_at)
        FROM journal.session_events WHERE session_id=? AND run_id=? AND sequence>? AND event_type IN ('plan.confirmed','plan.revision.requested','plan.cancelled','plan.invalidated','plan.review.requested')
        AND payload_json->>'$.planId'=? AND payload_json->>'$.revision'=? ORDER BY sequence LIMIT 1",
        params![opt(wait,"sourceSessionId"),opt(wait,"runId"),wait["sourceSequence"].as_i64(),plan,wait["revision"].as_i64()])?;
    let Some(row) = row else {
        return Ok(());
    };
    let kind = req(&row, "type")?;
    let mut data = wait.clone();
    data["sourceEventId"] = row["sourceEventId"].clone();
    data["sourceSequence"] = row["sourceSequence"].clone();
    data["occurredAt"] = row["occurredAt"].clone();
    data["closesHumanWait"] = json!(true);
    data.as_object_mut().unwrap().remove("reason");
    let existed:Option<i64>=db.query_row("SELECT seq FROM collab_events WHERE project=? AND type=? AND payload->>'$.sourceEventId'=?",params![p,kind,opt(&row,"sourceEventId")],|r|r.get(0)).optional()?;
    let seq = if let Some(n) = existed {
        n
    } else {
        let n = seq(db, p)? + 1;
        db.execute("INSERT INTO collab_events(project,seq,type,member,task,attempt,payload,at) VALUES(?,?,?,?,?,?,?,?)",params![p,n,kind,actor,task,attempt,data.to_string(),opt(&row,"occurredAt")])?;
        n
    };
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_session_bus WHERE project=? AND audit_seq=?)",
        params![p, seq],
        |r| r.get::<_, bool>(0),
    )? {
        data["sourceAuditSequence"] = json!(seq);
        team_bus::restore(db, p, scope, seq, kind, actor, task, attempt, &data)?;
    }
    Ok(())
}

pub(super) fn upgrade(db: &Connection) -> R<()> {
    const MIGRATION: &str = "conversation-workflow-gaps-v1";
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_migrations WHERE id=?)",
        [MIGRATION],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    if tx.execute(
        "INSERT OR IGNORE INTO collab_migrations(id) VALUES(?)",
        [MIGRATION],
    )? != 0
    {
        let events=json_rows(&tx,"SELECT json_object('project',project,'seq',seq,'type',type,'member',member,'task',task,'attempt',attempt,'facts',json(payload)) FROM collab_events e
             WHERE member IS NOT NULL AND (type='attempt.review.inspected' OR (type='attempt.queued' AND payload->>'$.previousAttemptId' IS NOT NULL) OR (type='run.waiting' AND payload->>'$.reason'='plan'))
             AND NOT EXISTS(SELECT 1 FROM collab_session_bus b WHERE b.project=e.project AND b.audit_seq=e.seq) ORDER BY project,seq",[])?;
        for row in events {
            let p = req(&row, "project")?;
            let kind = req(&row, "type")?;
            let actor = req(&row, "member")?;
            let audit = row["seq"].as_i64().unwrap();
            let mut facts = row["facts"].clone();
            let mut task = opt(&row, "task");
            let mut attempt = opt(&row, "attempt");
            let pair;
            if kind == "run.waiting" {
                let (Some(s), Some(run), Some(n)) = (
                    opt(&row["facts"], "sourceSessionId"),
                    opt(&row["facts"], "runId"),
                    row["facts"]["sourceSequence"].as_i64(),
                ) else {
                    continue;
                };
                source::plan_wait(&tx, s, run, n, &mut facts)?;
                pair = source::run_binding(&tx, p, s, run)?;
                if let Some((t, a)) = pair.as_ref() {
                    task = Some(t);
                    attempt = Some(a);
                }
            }
            let Some(scope) = historic_scope(&tx, p, task, opt(&facts, "sourceSessionId"))? else {
                continue;
            };
            if kind == "attempt.queued" {
                if let (Some(a), Some(prev)) = (attempt, opt(&row["facts"], "previousAttemptId")) {
                    dispatch(&tx, p, a, actor, prev, &mut facts)?;
                }
            }
            facts["sourceAuditSequence"] = json!(audit);
            facts["backfilled"] = json!(true);
            team_bus::restore(&tx, p, &scope, audit, kind, actor, task, attempt, &facts)?;
            if kind == "run.waiting" {
                restored_plan_outcome(&tx, p, &scope, actor, task, attempt, &facts)?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}
