use super::*;

/// Scheduling reserves a wake once, even when starting the vendor program subsequently fails.
pub(super) fn schedule_idle(db: &Connection) -> R<()> {
    // Correlated replies are reserved first. Readiness stays in the inbox for the next work turn.
    let rows = json_rows(db, "SELECT json_object('project',d.project,'member',d.recipient,'sender',d.sender,
        'delivery',d.id,'message',e.payload->>'$.messageId','kind',json_extract(e.payload,'$.type'),'native',json_extract(r.data,'$.kind')='native',
        'userRequest',json(coalesce(src.data->'$.userRequest',e.payload->'$.userRequest'))) FROM collab_deliveries d
        JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        LEFT JOIN collab_tasks src ON src.project=e.project AND src.id=e.task
        JOIN collab_members m ON m.project=d.project AND m.id=d.recipient
        JOIN collab_registry r ON r.id=json_extract(m.data,'$.registrationId')
        WHERE d.ack=0 AND d.sender!=d.recipient AND json_extract(e.payload,'$.type') NOT IN ('task.result','ready')
        AND e.payload->>'$.deliveryMode' IS NOT 'notify'
        AND json_extract(r.data,'$.kind') IN ('native','pi','dsh','codex') AND json_extract(r.data,'$.enabled')=1
        AND coalesce(json_extract(m.data,'$.registrationDefaults.launchMode'),json_extract(r.data,'$.launchMode'),'managed')='managed'
        AND json_extract(m.data,'$.enabled')=1 AND coalesce(m.data->>'$.lifecycle','active')='active'
        AND (m.session IS NULL OR EXISTS(SELECT 1 FROM collab_session_identity s WHERE s.project_id=d.project AND s.session_id=m.session))
        AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=d.project AND w.delivery=d.id)
        AND NOT EXISTS(SELECT 1 FROM collab_external_inputs i WHERE i.project=d.project AND i.delivery=d.id
            AND (i.state!='scheduled' OR i.wake_task IS NOT NULL))
        AND NOT EXISTS(SELECT 1 FROM collab_tasks t WHERE t.project=d.project AND t.member=d.recipient
            AND (t.status='running' OR (t.status='queued' AND coalesce(json_extract(t.data,'$.inboxWake'),0)!=1)
                OR (t.status='waiting' AND NOT coalesce((
                    SELECT a.status='waiting' AND json_type(a.data,'$.checkpoint')='text'
                        AND a.data->>'$.externalProcessRelease'='released'
                    FROM collab_attempts a WHERE a.project=t.project AND a.task=t.id ORDER BY a.rowid DESC LIMIT 1
                ),0))))
        ORDER BY d.project,d.seq", [])?;
    for row in rows {
        let (p, m) = (id(&row, "project")?, id(&row, "member")?);
        let member = enabled_member(db, p, m)?;
        if row["native"] == 1
            && (!supervision::planner_mandate(db, &member)?
                || supervision::busy(db, p, &member, "")?)
        {
            continue;
        }
        if !mail::visible(
            db,
            p,
            id(&row, "sender")?,
            &member,
            req(&row, "kind")?,
            id(&row, "delivery")?,
        )? {
            // Reconstruct a missing notification for an already queued pre-upgrade letter.
            if row["kind"] == "handoff" && member["firstWork"] == "assignment" {
                mail::notify_missing_assignment(
                    db,
                    p,
                    &member,
                    id(&row, "delivery")?,
                    id(&row, "message")?,
                )?;
            }
            continue;
        }
        // A coordinator woken by a peer continues the originating human order.
        // Coalesce letters only within that order; a later user's task stays independent.
        let origin = &row["userRequest"];
        let existing: Option<String> = db
            .query_row(
                "SELECT id FROM collab_tasks WHERE project=? AND member=?
            AND json_extract(data,'$.inboxWake')=1 AND status='queued'
            AND data->>'$.userRequest.sessionId' IS ?3 AND data->>'$.userRequest.messageId' IS ?4
            AND data->>'$.userRequest.taskId' IS ?5 ORDER BY rowid LIMIT 1",
                params![
                    p,
                    m,
                    opt(origin, "sessionId"),
                    opt(origin, "messageId"),
                    opt(origin, "taskId")
                ],
                |r| r.get(0),
            )
            .optional()?;
        let wake = match existing {
            Some(wake) => wake,
            None => {
                let task = work::create(db,p,m,"Read your directed project messages. Reply through the project mailbox when a response is requested.",None,&[])?;
                let wake = id(&task, "id")?.to_owned();
                db.execute("UPDATE collab_tasks SET data=json_set(data,'$.inboxWake',json('true')) WHERE project=? AND id=?",params![p,wake])?;
                if origin.is_object() {
                    db.execute("UPDATE collab_tasks SET data=json_set(data,'$.userRequest',json(?)) WHERE project=? AND id=?",
                        params![origin.to_string(),p,wake])?;
                }
                wake
            }
        };
        db.execute("INSERT INTO collab_external_inputs(project,delivery,wake_task,state) VALUES(?,?,?,'scheduled')
            ON CONFLICT(project,delivery) DO UPDATE SET wake_task=excluded.wake_task WHERE collab_external_inputs.state='scheduled' AND collab_external_inputs.wake_task IS NULL",
            params![p,id(&row,"delivery")?,wake])?;
    }
    Ok(())
}

/// Revalidate a queued activation after receipt, revocation or a planner mode change.
pub(super) fn admitted(db: &Connection, p: &str, task: &Value, member: &Value) -> R<bool> {
    if task["inboxWake"] != true {
        return Ok(true);
    }
    if !supervision::planner_mandate(db, member)? {
        return Ok(false);
    }
    let mut select=db.prepare("SELECT d.sender,json_extract(e.payload,'$.type'),d.id FROM collab_external_inputs i
        JOIN collab_deliveries d ON d.project=i.project AND d.id=i.delivery
        JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        WHERE i.project=? AND i.wake_task=? AND i.state='scheduled' AND d.ack=0 AND d.recipient=?
        AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=d.project AND w.delivery=d.id)")?;
    let mut rows = select.query(params![p, id(task, "id")?, member_id(member)?])?;
    while let Some(row) = rows.next()? {
        if mail::visible(
            db,
            p,
            &row.get::<_, String>(0)?,
            member,
            &row.get::<_, String>(1)?,
            &row.get::<_, String>(2)?,
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}
pub(crate) fn offer_external_mail(
    c: &FsPath,
    s: &FsPath,
    job: &work::ExternalJob,
) -> Result<Vec<Value>, String> {
    transaction(c, s, |db| offer(db, job))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "External checkpoint is waiting for a visible reply".to_owned())
}

/// A checkpoint owns its reply as soon as the scheduler queues its continuation.
/// Rechecking at startup also handles already-queued jobs written by older versions.
pub(super) fn reserve_checkpoint(
    db: &Connection,
    p: &str,
    task: &str,
    attempt: &str,
    messages: &[Value],
) -> R<bool> {
    let mut reserved = false;
    for message in messages {
        let rows = db.execute(
            "INSERT INTO collab_external_inputs(project,delivery,wake_task,attempt,state)
             VALUES(?1,?2,?3,?4,'scheduled')
             ON CONFLICT(project,delivery) DO UPDATE SET wake_task=?3,attempt=?4
             WHERE state='scheduled' AND (wake_task=?3 OR NOT EXISTS(
                 SELECT 1 FROM collab_attempts a WHERE a.project=?1 AND a.id=collab_external_inputs.attempt
                 AND a.task=collab_external_inputs.wake_task AND a.status IN ('queued','running','waiting')
                 AND json_type(a.data,'$.checkpoint')='text'))",
            params![p, id(message,"deliveryId")?,task,attempt],
        )?;
        reserved |= rows != 0;
    }
    Ok(reserved)
}
fn offer(db: &Connection, job: &work::ExternalJob) -> R<Option<Vec<Value>>> {
    let (p, m, aid) = (&job.project_id, &job.member_id, &job.attempt_id);
    let active:bool = db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        WHERE a.project=? AND a.id=? AND a.status='running' AND t.member=? AND t.status='running' AND coalesce(json_extract(t.data,'$.cancelRequested'),0)=0)",
        params![p,aid,m],|r|r.get(0))?;
    if !active {
        return fail("external_agent_cancelled");
    }
    let member = enabled_member(db, p, m)?;
    if member["registrationId"] != job.registration_id {
        return fail("external_agent_cancelled");
    }
    let task = work::task(db, p, &job.task_id)?;
    let attempt = work::current_attempt(&task)?;
    if attempt["id"] != job.attempt_id {
        return fail("external_agent_cancelled");
    }
    if task["classic"]["stage"] == "review" {
        return Ok(Some(Vec::new()));
    }
    if let Some(delivery) = opt(attempt, "acceptedReplyDeliveryId") {
        if mail::accepted_answer(db, p, &task, id(attempt, "replyTo")?, Some(delivery))?.is_none() {
            work::set_status(
                db,
                p,
                &task,
                attempt.clone(),
                "waiting",
                &json!({"reason":"Previous answer withdrawn before dispatch"}),
            )?;
            return Ok(None);
        }
    } else if attempt.get("checkpoint").is_some() {
        let resumed:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_external_inputs WHERE project=? AND wake_task=? AND attempt=? AND state!='scheduled')",
            params![p,job.task_id,aid],|r|r.get(0))?;
        if !resumed {
            let matched = mail::resume_deliveries(db, p, &member, attempt)?;
            if !reserve_checkpoint(db, p, &job.task_id, aid, &matched)? {
                work::set_status(
                    db,
                    p,
                    &task,
                    attempt.clone(),
                    "waiting",
                    &json!({"replyTo":attempt["replyTo"],"reason":"Matching reply unavailable at dispatch"}),
                )?;
                return Ok(None);
            }
        }
    }
    // Match the same immutable order as schedule_idle, including mail arriving
    // while this attempt is running. A reserved answer belongs to its checkpoint.
    // An independent investigation has no human order. Its failure notice is
    // bound in both directions by supervises and the failed attempt's receipt.
    let investigation = &task["supervises"];
    let mut select = db.prepare(concat!("WITH checkpoint(delivery) AS (
            SELECT i.delivery FROM collab_external_inputs i JOIN collab_attempts a ON a.project=i.project AND a.id=i.attempt
            WHERE i.project=?1 AND i.attempt=?3 AND i.wake_task=a.task AND json_type(a.data,'$.checkpoint')='text')
        SELECT json_set(e.payload,'$.deliveryId',d.id,'$.sequence',d.seq,'$.to',d.recipient,
            '$.fromName',json_extract(sender.data,'$.name')),d.id IN checkpoint,d.seq,
            coalesce(src.data->'$.userRequest',e.payload->'$.userRequest'),
            CASE WHEN e.payload->>'$.supervisionNotice'=1 AND
                (?4 OR failed.data->>'$.supervision.triageTaskId' IS NOT NULL)
            THEN coalesce(?4 AND e.task=?5 AND e.attempt=?6 AND d.sender=?7 AND failed.status='failed'
                AND e.payload->>'$.type'='task.result' AND e.payload->>'$.outcome'='failed'
                AND failed.data->>'$.supervision.triageTaskId'=?8
                AND failed.data->>'$.supervision.deliveryId'=d.id,0)
            END, (", include_str!("direct_result.sql"), ") AS review_status
        FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        LEFT JOIN collab_tasks src ON src.project=e.project AND src.id=e.task
        LEFT JOIN collab_attempts failed ON e.payload->>'$.supervisionNotice'=1
            AND failed.project=e.project AND failed.task=e.task AND failed.id=e.attempt
        JOIN collab_members sender ON sender.project=d.project AND sender.id=d.sender
        LEFT JOIN collab_external_inputs i ON i.project=d.project AND i.delivery=d.id
        WHERE d.project=?1 AND d.recipient=?2 AND d.ack=0 AND d.sender!=d.recipient
        AND (json_extract(e.payload,'$.type')!='task.result' OR e.payload->>'$.supervisionNotice'=1 OR d.id IN checkpoint)
        AND (i.state IS NULL OR (i.state='scheduled' AND (d.id IN checkpoint OR (i.attempt IS NOT ?3
            AND NOT EXISTS(SELECT 1 FROM collab_tasks prev WHERE prev.project=i.project AND prev.id=i.wake_task
                AND coalesce(json_extract(prev.data,'$.inboxWake'),0)=0)
            AND NOT EXISTS(SELECT 1 FROM collab_attempts owner WHERE owner.project=i.project
                AND owner.id=i.attempt AND owner.task=i.wake_task AND owner.status IN ('queued','running','waiting')
                AND json_type(owner.data,'$.checkpoint')='text')))))
        AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=d.project AND w.delivery=d.id)
        ORDER BY d.id IN checkpoint DESC,d.seq"))?;
    let mut records = select.query(params![
        p,
        m,
        aid,
        investigation.is_object(),
        opt(investigation, "taskId"),
        opt(investigation, "attemptId"),
        opt(investigation, "memberId"),
        job.task_id
    ])?;
    let mut batch = Vec::new();
    let mut size = 0;
    while let Some(row) = records.next()? {
        let checkpoint: bool = row.get(1)?;
        if !checkpoint {
            if let Some(bound) = row.get::<_, Option<bool>>(4)? {
                if !bound {
                    continue;
                }
            } else if let Some(raw) = row.get::<_, Option<String>>(3)? {
                let source: Value = serde_json::from_str(&raw)?;
                if source.is_object()
                    && ["sessionId", "messageId", "taskId"]
                        .iter()
                        .any(|k| opt(&source, k) != opt(&task["userRequest"], k))
                {
                    continue;
                }
            }
        }
        let mut data: Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
        bus_reader::hydrate_message(db, p, &mut data)?;
        data["sequence"] = json!(team_bus::delivery_seq(db, p, row.get(2)?)?);
        if !mail::visible(
            db,
            p,
            id(&data, "from")?,
            &member,
            req(&data, "type")?,
            id(&data, "deliveryId")?,
        )? {
            continue;
        }
        mail::attach_review(row, &mut data)?;
        mail::add_reply_address(db, p, &mut data)?;
        size += data.to_string().len();
        if !checkpoint && !batch.is_empty() && (size > 192 * 1024 || batch.len() >= 16) {
            break;
        }
        db.execute("INSERT INTO collab_external_inputs(project,delivery,attempt,state) VALUES(?,?,?,'offered')
            ON CONFLICT(project,delivery) DO UPDATE SET attempt=excluded.attempt,state='offered' WHERE collab_external_inputs.state='scheduled'",
            params![p,id(&data,"deliveryId")?,aid])?;
        append(
            db,
            p,
            "message.external.offered",
            Some(m),
            Some(&job.task_id),
            Some(aid),
            &json!({"deliveryId":data["deliveryId"],"runner":job.kind}),
        )?;
        data.as_object_mut().unwrap().remove("consultAttempts");
        batch.push(data);
    }
    Ok(Some(batch))
}

#[derive(Clone, Copy)]
pub(crate) enum ExternalMailReceipt {
    Accepted,
    Rejected,
    Uncertain,
}
pub(crate) fn resolve_external_mail(
    c: &FsPath,
    s: &FsPath,
    job: &work::ExternalJob,
    ids: &[String],
    receipt: ExternalMailReceipt,
) -> Result<(), String> {
    transaction(c,s,|db| {
        for delivery in ids {
            let (state,event)=match receipt {
                ExternalMailReceipt::Accepted=>("accepted","message.external.accepted"),
                ExternalMailReceipt::Rejected=>("scheduled","message.external.deferred"),
                ExternalMailReceipt::Uncertain=>("uncertain","message.external.uncertain"),
            };
            if db.execute("UPDATE collab_external_inputs SET state=? WHERE project=? AND delivery=? AND attempt=? AND state='offered'",
                params![state,job.project_id,delivery,job.attempt_id])?==0 {continue;}
            if matches!(receipt, ExternalMailReceipt::Accepted) {
                db.execute("UPDATE collab_deliveries SET ack=1 WHERE project=? AND id=? AND recipient=?",params![job.project_id,delivery,job.member_id])?;
            }
            append(db,&job.project_id,event,Some(&job.member_id),
                Some(&job.task_id),Some(&job.attempt_id),&json!({"deliveryId":delivery,"runner":job.kind}))?;
        }
        Ok(())
    }).map_err(|e|e.to_string())
}

pub(super) fn end_attempt(db: &Connection, p: &str, aid: &str) -> R<()> {
    let ids=json_rows(db,"SELECT json_object('deliveryId',i.delivery,'recipient',d.recipient,'task',a.task) FROM collab_external_inputs i
        JOIN collab_deliveries d ON d.project=i.project AND d.id=i.delivery JOIN collab_attempts a ON a.project=i.project AND a.id=i.attempt
        WHERE i.project=? AND i.attempt=? AND i.state='offered'",params![p,aid])?;
    for entry in ids {
        append(
            db,
            p,
            "message.external.uncertain",
            opt(&entry, "recipient"),
            opt(&entry, "task"),
            Some(aid),
            &json!({"deliveryId":entry["deliveryId"]}),
        )?;
    }
    db.execute("UPDATE collab_external_inputs SET state='uncertain' WHERE project=? AND attempt=? AND state='offered'",params![p,aid])?;
    Ok(())
}
