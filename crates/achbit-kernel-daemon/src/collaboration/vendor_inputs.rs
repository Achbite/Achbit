//! The attempt owns public question content. The conversation bus indexes each transition.
use super::*;

pub(crate) fn open(
    c: &FsPath,
    s: &FsPath,
    job: &ExternalJob,
    session: &str,
    turn: &str,
    wire: &Value,
    questions: &[Value],
) -> Result<Vec<String>, String> {
    transaction(c,s,|db| {
        let scope = job.owner_session.as_deref().ok_or_else(||Failure("Vendor input has no conversation".into()))?;
        let active: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON t.id=a.task AND t.project=a.project
            WHERE a.project=? AND a.task=? AND a.id=? AND t.member=? AND a.status='running' AND coalesce(t.data->>'$.cancelRequested',0)=0
            AND a.data->>'$.historySource.sessionId'=? AND t.data->>'$.ownerSessionId'=?)",
            params![job.project_id,job.task_id,job.attempt_id,job.member_id,session,scope],|r|r.get(0))?;
        if !active { return fail("Vendor input is outside the active member session"); }
        let duplicate: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM collab_vendor_inputs WHERE project=? AND attempt=?
            AND data->>'$.vendorSessionId'=? AND data->>'$.vendorTurnId'=? AND data->'$.vendorRequestId'=?)",
            params![job.project_id,job.attempt_id,session,turn,wire.to_string()],|r|r.get(0))?;
        if duplicate { return fail("Duplicate vendor request in this turn"); }
        let mut ids = Vec::new();
        for question in questions {
            let id = random_id(db)?;
            let mut card = question.clone();
            card["interactionId"] = json!(id);
            card["memberId"] = json!(job.member_id); card["taskId"] = json!(job.task_id);
            card["attemptId"] = json!(job.attempt_id); card["scopeSessionId"] = json!(scope);
            card["vendorSessionId"] = json!(session); card["vendorTurnId"] = json!(turn);
            card["vendorRequestId"] = wire.clone();
            card["runId"] = json!(turn); card["callId"] = json!(id);
            card["status"] = json!("pending");
            let sequence = event(db,&job.project_id,&card,"vendor.input.requested",card["prompt"].as_str().unwrap_or_default())?;
            let local:i64=db.query_row("SELECT seq FROM collab_session_bus WHERE project=? AND session=? AND audit_seq=?",params![job.project_id,scope,sequence],|r|r.get(0))?;
            card["sequence"] = json!(local);
            card["eventRef"]=json!(format!("event:{sequence}"));
            card["createdAt"] = json!(db.query_row("SELECT at FROM collab_events WHERE project=? AND seq=?",params![job.project_id,sequence],|r|r.get::<_,String>(0))?);
            db.execute("INSERT INTO collab_vendor_inputs VALUES(?,?,?,'pending',?)",params![job.project_id,job.attempt_id,id,card.to_string()])?;
            ids.push(id);
        }
        Ok(ids)
    }).map_err(|e|e.to_string())
}

fn event(db: &Connection, p: &str, card: &Value, kind: &str, text: &str) -> R<i64> {
    append(
        db,
        p,
        kind,
        opt(card, "memberId"),
        opt(card, "taskId"),
        opt(card, "attemptId"),
        &json!({"interactionId":card["interactionId"],"text":text}),
    )
}

pub(super) fn respond(db: &Connection, v: &Value) -> R<Value> {
    let p = id(v, "projectId")?;
    let key = id(v, "interactionId")?;
    let mut card=read_json(db,"SELECT i.data FROM collab_vendor_inputs i JOIN collab_attempts a ON a.project=i.project AND a.id=i.attempt
        JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        WHERE i.project=? AND i.id=? AND i.state='pending' AND a.status='running' AND coalesce(t.data->>'$.cancelRequested',0)=0",
        params![p,key])?.ok_or_else(||Failure("This vendor question has closed".into()))?;
    for field in [
        "scopeSessionId",
        "memberId",
        "taskId",
        "attemptId",
        "vendorSessionId",
        "vendorTurnId",
        "vendorRequestId",
    ] {
        if v.get(field).is_none() || v[field] != card[field] {
            return fail("Vendor question belongs to another session, turn or request");
        }
    }
    if let Some(deadline) = card["expiresAtMs"].as_i64() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| Failure(e.to_string()))?
            .as_millis();
        if now >= deadline as u128 {
            return fail("This vendor question has expired");
        }
    }
    let answer = req(v, "response")?;
    if answer.len() > 32768
        || (card["allowFreeform"] != true
            && !card["options"]
                .as_array()
                .is_some_and(|options| options.iter().any(|o| o["id"] == answer)))
    {
        return fail("Choose an offered response to the vendor question");
    }
    card["response"] = json!(answer);
    card["status"] = json!("answered");
    db.execute("UPDATE collab_vendor_inputs SET state='answered',data=? WHERE project=? AND id=? AND state='pending'",params![card.to_string(),p,key])?;
    event(db, p, &card, "vendor.input.answered", answer)?;
    Ok(card)
}

pub(crate) fn answers(
    c: &FsPath,
    p: &str,
    attempt: &str,
    ids: &[String],
) -> Result<Option<Vec<String>>, String> {
    let run = || -> R<Option<Vec<String>>> {
        let db = Connection::open_with_flags(c, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(5))?;
        // A cancellation may arrive after the UI answer but before the vendor write.
        let mut answered = db.prepare(
            "SELECT i.data->>'$.response' FROM collab_vendor_inputs i
             JOIN collab_attempts a ON a.project=i.project AND a.id=i.attempt
             JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
             WHERE i.project=? AND i.attempt=? AND i.id=? AND i.state='answered'
               AND a.status='running' AND t.status='running'
               AND coalesce(t.data->>'$.cancelRequested',0)=0",
        )?;
        let mut answers = Vec::new();
        for id in ids {
            let value: Option<String> = answered
                .query_row(params![p, attempt, id], |r| r.get(0))
                .optional()?;
            let Some(value) = value else { return Ok(None) };
            answers.push(value);
        }
        Ok(Some(answers))
    };
    run().map_err(|e| e.to_string())
}

pub(crate) fn finish(
    c: &FsPath,
    s: &FsPath,
    job: &ExternalJob,
    ids: &[String],
    returned: bool,
) -> Result<(), String> {
    transaction(c,s,|db| {
        for id in ids {
            let Some(mut card)=read_json(db,"SELECT data FROM collab_vendor_inputs WHERE project=? AND attempt=? AND id=? AND state IN ('pending','answered')",
                params![job.project_id,job.attempt_id,id])? else {continue};
            let state=if returned {"returned"} else {"closed"};
            if !returned {card["status"]=json!("closed");}
            db.execute("UPDATE collab_vendor_inputs SET state=?,data=? WHERE project=? AND id=?",params![state,card.to_string(),job.project_id,id])?;
            event(db,&job.project_id,&card,if returned {"vendor.input.returned"}else{"vendor.input.closed"},"")?;
        }
        Ok(())
    }).map_err(|e|e.to_string())
}
pub(super) fn end_attempt(db: &Connection, p: &str, attempt: &str) -> R<()> {
    let rows = json_rows(
        db,
        "SELECT data FROM collab_vendor_inputs WHERE project=? AND attempt=? AND state IN ('pending','answered')",
        params![p, attempt],
    )?;
    for row in rows {
        event(db, p, &row, "vendor.input.closed", "")?;
    }
    db.execute(
        "UPDATE collab_vendor_inputs SET state='closed',data=json_set(data,'$.status','closed')
        WHERE project=? AND attempt=? AND state IN ('pending','answered')",
        params![p, attempt],
    )?;
    Ok(())
}
pub(super) fn pending(db: &Connection, p: &str, scope: &str) -> R<Vec<Value>> {
    json_rows(
        db,
        "SELECT i.data FROM collab_vendor_inputs i JOIN collab_attempts a ON a.project=i.project AND a.id=i.attempt JOIN collab_tasks t ON t.project=a.project AND t.id=a.task WHERE i.project=? AND i.data->>'$.scopeSessionId'=? AND i.state='pending' AND a.status='running' AND coalesce(t.data->>'$.cancelRequested',0)=0 ORDER BY i.rowid",
        params![p, scope],
    )
}
/// An inspector can see the progress of this attempt's cards. The answers stay on the vendor wire.
pub(super) fn status_counts(db: &Connection, p: &str, attempt: &str) -> R<Value> {
    Ok(db.query_row(
        "SELECT count(*) FILTER (WHERE state='pending'), count(*) FILTER (WHERE state='answered'),
                count(*) FILTER (WHERE state='returned'), count(*) FILTER (WHERE state='closed')
         FROM collab_vendor_inputs WHERE project=? AND attempt=?",
        params![p, attempt],
        |row| {
            Ok(
                json!({"pending":row.get::<_,i64>(0)?, "answered":row.get::<_,i64>(1)?,
            "returned":row.get::<_,i64>(2)?, "closed":row.get::<_,i64>(3)?}),
            )
        },
    )?)
}

/// Public request coordinates for the most recently opened cards confirmed on the vendor wire.
pub(super) fn recent_returned(db: &Connection, p: &str, attempt: &str) -> R<Vec<Value>> {
    json_rows(
        db,
        "SELECT json_object('interactionId',id, 'requestSequence',data->>'$.sequence',
            'vendorSessionId',data->>'$.vendorSessionId', 'vendorTurnId',data->>'$.vendorTurnId',
            'vendorRequestId',data->'$.vendorRequestId')
         FROM collab_vendor_inputs WHERE project=? AND attempt=? AND state='returned'
         ORDER BY rowid DESC LIMIT 16",
        params![p, attempt],
    )
}

/// A fresh vendor session for this member receives previously confirmed choices for
/// this order. Never stand in for a live protocol response or replay another member's wire.
pub(super) fn confirmed_choices(
    db: &Connection,
    project: &str,
    task: &Value,
    registration: &Value,
) -> R<Vec<Value>> {
    let Some(origin) = task.get("userRequest") else {
        return Ok(Vec::new());
    };
    json_rows(db,"SELECT choice FROM (
        SELECT i.rowid AS seq,json_object('question',i.data->>'$.prompt','answer',o.value->>'$.label') AS choice
        FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project AND a.task=t.id
        JOIN collab_vendor_inputs i ON i.project=a.project AND i.attempt=a.id
        JOIN json_each(i.data,'$.options') o ON o.value->>'$.id'=i.data->>'$.response'
        WHERE t.project=?1 AND t.member=?2 AND t.data->>'$.userRequest.sessionId'=?3
        AND t.data->>'$.userRequest.messageId' IS ?4 AND t.data->>'$.userRequest.taskId' IS ?5
        AND a.data->>'$.registration.id'=?6 AND i.state='returned'
        AND json_type(i.data,'$.prompt')='text' AND json_type(o.value,'$.label')='text'
        ORDER BY i.rowid DESC LIMIT 8) ORDER BY seq",
        params![project,id(task,"memberId")?,opt(origin,"sessionId"),opt(origin,"messageId"),
            opt(origin,"taskId"),id(registration,"id")?])
}

pub(super) fn history(db: &Connection, p: &str, attempt: &str) -> R<Vec<Value>> {
    json_rows(
        db,
        "SELECT data FROM collab_vendor_inputs WHERE project=? AND attempt=? ORDER BY rowid",
        params![p, attempt],
    )
}
