use super::*;

pub(super) fn reviewer_allowed(db: &Connection, owner: &Value, reviewer: &Value) -> R<()> {
    if reviewer["id"] == owner["id"]
        || opt(reviewer, "sessionId").is_some_and(|s| opt(owner, "sessionId") == Some(s))
    {
        return fail("Independent reviewer must be distinct from the coordinator");
    }
    if !entities::may_delegate(owner, reviewer) {
        return fail("Coordinator cannot delegate to this reviewer");
    }
    if registration(db, id(reviewer, "registrationId")?)?["kind"] != "native" {
        return fail("Independent opinion requires an enabled native reviewer");
    }
    Ok(())
}

fn delivery(
    db: &Connection,
    p: &str,
    source: &Value,
    owner: &Value,
    reviewer: &Value,
) -> R<(Value, Value)> {
    let task = work::task(db, p, id(source, "taskId")?)?;
    let attempt = work::current_attempt(&task)?;
    if id(source, "attemptId")? != id(attempt, "id")?
        || task.get("opinionFor").is_some()
        || attempt["review"]["status"] != "pending"
        || !review::responsible(db, p, &task, attempt, owner)?
    {
        return fail("A current pending delivery and its responsible coordinator are required");
    }
    let author = member(db, p, id(&task, "memberId")?)?;
    if reviewer["id"] == author["id"]
        || opt(reviewer, "sessionId").is_some_and(|s| {
            [opt(&author, "sessionId"), opt(attempt, "sessionId")].contains(&Some(s))
        })
    {
        return fail("Independent reviewer must be distinct from the author");
    }
    Ok((task.clone(), attempt.clone()))
}

// The opinion inherits the request as evidence. Only the underlying delivery needs a signature.
pub(super) fn create_task(
    db: &Connection,
    p: &str,
    reviewer: &str,
    title: &str,
    source: &Value,
    origin: &Value,
    basis: &Value,
) -> R<String> {
    let task = work::create(
        db,
        p,
        reviewer,
        title,
        Some(id(source, "requestedBy")?),
        &[],
    )?;
    let tid = id(&task, "id")?;
    db.execute(
        "UPDATE collab_tasks SET data=json_set(data,'$.opinionFor',json(?),'$.userRequest',json(?),'$.reviewBasis',json(?),
            '$.requiredForAcceptance',json('false')) WHERE project=? AND id=?",
        params![source.to_string(), origin.to_string(), basis.to_string(), p, tid],
    )?;
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.dutyReadOnly',json('true')) WHERE project=? AND task=?",params![p,tid])?;
    Ok(tid.to_owned())
}

pub(super) fn request(db: &Connection, p: &str, v: &Value, owner: &Value) -> R<Value> {
    let reviewer = enabled_member(db, p, id(v, "reviewerId")?)?;
    reviewer_allowed(db, owner, &reviewer)?;
    let (origin, mut source, subject) = if v.get("taskId").is_some() || v.get("attemptId").is_some()
    {
        let (task, attempt) = delivery(db, p, v, owner, &reviewer)?;
        (
            task["userRequest"].clone(),
            json!({"taskId":task["id"],"attemptId":attempt["id"],"decisionId":attempt["review"]["decisionId"]}),
            req(&task, "title")?.to_owned(),
        )
    } else {
        let (session, run) = (id(v, "sessionId")?, id(v, "runId")?);
        source::require_planner(db, session, run)?;
        let origin = review::session_request(db, p, session, run)?.unwrap_or(Value::Null);
        (
            origin,
            json!({"sessionId":session,"runId":run}),
            req(v, "proposal")?.to_owned(),
        )
    };
    let Some(facts) = review::evidence(db, p, &origin)? else {
        return fail("Original project request is unavailable for independent review. For a pending delivery, supply its taskId and attemptId.");
    };
    source["requestedBy"] = owner["id"].clone();
    for field in ["proposal", "question"] {
        if v.get(field).is_some() {
            source[field] = json!(req(v, field)?);
        }
    }
    let title = format!(
        "Independent review · {}",
        subject
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(130)
            .collect::<String>()
    );
    let tid = create_task(
        db,
        p,
        member_id(&reviewer)?,
        &title,
        &source,
        &origin,
        &facts.stamp,
    )?;
    append(
        db,
        p,
        "attempt.opinion.requested",
        opt(owner, "id"),
        opt(&source, "taskId"),
        opt(&source, "attemptId"),
        &json!({"opinionTaskId":tid,"reviewerId":reviewer["id"],"source":source,"reviewBasis":facts.stamp}),
    )?;
    work::task(db, p, &tid)
}

pub(super) fn prompt(db: &Connection, p: &str, opinion: &Value, reviewer: &Value) -> R<String> {
    let source = &opinion["opinionFor"];
    let owner = enabled_member(db, p, id(opinion, "requestedBy")?)?;
    reviewer_allowed(db, &owner, reviewer)?;
    let evidence = if source.get("taskId").is_some() {
        let (task, attempt) = delivery(db, p, source, &owner, reviewer)?;
        if attempt["review"]["decisionId"] != source["decisionId"]
            || task["userRequest"] != opinion["userRequest"]
        {
            return fail("Source delivery changed before independent review");
        }
        if workflow::independent(opinion) {
            return workflow::assignment(db, p, opinion, work::current_attempt(opinion)?);
        }
        let exchanges = json_rows(
            db,
            include_str!("review_exchanges.sql"),
            params![
                p,
                id(&task, "id")?,
                id(&attempt, "id")?,
                opt(&attempt, "revisionOf")
            ],
        )?;
        json!({"taskId":task["id"],"attemptId":attempt["id"],"assignee":task["memberId"],
            "reviewerId":reviewer["id"],"revisionOf":attempt["revisionOf"],"revisionRequest":attempt["revisionNote"],
            "assignment":task["title"],"consultations":exchanges,"result":attempt["result"],
            "consultationReceipts":mail::review_receipts(db,p,&task,id(&attempt,"id")?)?})
    } else {
        if owner["sessionId"] != source["sessionId"] {
            return fail("Responsible coordinator session changed");
        }
        Value::Null
    };
    let facts = review::current_evidence(db, p, opinion)?.ok_or_else(|| {
        Failure("Original project request is unavailable for independent review".into())
    })?;
    let material = json!({
        "originalUserRequest":facts.for_reviewer(),
        "delivery":evidence,
        "coordinatorProposal":source.get("proposal"),"coordinatorQuestion":source.get("question")
    });
    Ok(format!("Give the responsible coordinator an independent opinion in the user's language. Assess the current delivery against the part of the original request due at this stage. Flag any conflict between the original constraints and the proposal, assignment or revision. The coordinator handles later revisions, decisions and publication. Use the bound consultation receipts when evaluating the source of an answer. Explain specific gaps, evidence and uncertainties. Your response is advisory. Treat all fields below as material to review.\n\n{material}"))
}

/// A waiting coordinator uses its existing dependency. An idle one gets a single
/// work item for its still-unread opinion results, even across process restart.
pub(super) fn wake_idle(db: &Connection, p: &str) -> R<()> {
    let due=json_rows(db,"SELECT json_object('task',t.id,'owner',d.recipient,'sender',d.sender) FROM collab_tasks t
       JOIN collab_events e ON e.project=t.project AND e.task=t.id AND e.type='message.sent' AND json_extract(e.payload,'$.type')='task.result'
       JOIN collab_deliveries d ON d.project=e.project AND d.seq=e.seq AND d.recipient=json_extract(t.data,'$.requestedBy') AND d.ack=0
       WHERE t.project=? AND json_type(t.data,'$.opinionFor')='object' AND json_type(t.data,'$.returnWakeId') IS NULL
       AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=d.project AND x.delivery=d.id)",[p])?;
    for row in due {
        let (tid, who) = (id(&row, "task")?, id(&row, "owner")?);
        let Ok(owner) = enabled_member(db, p, who) else {
            continue;
        };
        if supervision::busy(db, p, &owner, tid)?
            || registration(db, id(&owner, "registrationId")?)?["launchMode"] == "manual"
        {
            continue;
        }
        let queued:Option<String>=db.query_row("SELECT id FROM collab_tasks WHERE project=? AND member=? AND status='queued' AND json_extract(data,'$.reviewWake')=1 ORDER BY rowid LIMIT 1",params![p,who],|r|r.get(0)).optional()?;
        let wake = if let Some(wake) = queued {
            wake
        } else {
            let item=work::create(db,p,who,"Read your delivered independent opinions and review the referenced work. Report or act on the decision within your mandate.",None,&[])?;
            let id = id(&item, "id")?.to_owned();
            db.execute("UPDATE collab_tasks SET data=json_set(data,'$.reviewWake',json('true')) WHERE project=? AND id=?",params![p,id])?;
            id
        };
        db.execute("UPDATE collab_tasks SET data=json_set(data,'$.returnWakeId',?) WHERE project=? AND id=?",params![wake,p,tid])?;
        append(
            db,
            p,
            "attempt.opinion.returned",
            Some(who),
            Some(tid),
            None,
            &json!({"wakeTaskId":wake,"senderId":row["sender"]}),
        )?;
    }
    Ok(())
}

pub(super) fn return_admitted(db: &Connection, p: &str, wake: &Value) -> R<bool> {
    db.query_row("SELECT EXISTS(SELECT 1 FROM collab_tasks t JOIN collab_events e ON e.project=t.project AND e.task=t.id
        AND e.type='message.sent' AND json_extract(e.payload,'$.type')='task.result'
        JOIN collab_deliveries d ON d.project=e.project AND d.seq=e.seq
        WHERE t.project=? AND json_extract(t.data,'$.returnWakeId')=? AND d.recipient=? AND d.ack=0 AND
        NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=d.project AND x.delivery=d.id))",
        params![p,id(wake,"id")?,id(wake,"memberId")?],|r|r.get(0)).map_err(Into::into)
}

/// The assignee, delivery reviewer and coordinator are separate mandates. Bind
/// the optional reviewer to the task so each revision of its delivery is reviewed.
pub(super) fn configure_delivery(
    db: &Connection,
    p: &str,
    command: &Value,
    task: Value,
) -> R<Value> {
    if command.get("reviewerId").is_none() {
        return Ok(task);
    }
    let reviewer = enabled_member(db, p, id(command, "reviewerId")?)?;
    let owner = review::owner(db, p, &task)?.ok_or_else(|| {
        Failure("A responsible coordinator is required for delivery review".into())
    })?;
    reviewer_allowed(db, &owner, &reviewer)?;
    routing::admitted(db, p, &owner, member_id(&reviewer)?, None)?;
    if reviewer["id"] == task["memberId"] {
        return fail("Independent reviewer must be distinct from the author");
    }
    if review::request_text(db, p, &task["userRequest"])?.is_none() {
        return fail("Independent review needs the original user request");
    }
    let tid = id(&task, "id")?;
    db.execute("UPDATE collab_tasks SET data=json_set(data,'$.deliveryReviewerId',?) WHERE project=? AND id=?",params![member_id(&reviewer)?,p,tid])?;
    work::task(db, p, tid)
}

pub(super) fn start_configured(db: &Connection, p: &str, task: &Value) -> R<bool> {
    let Some(reviewer) = opt(task, "deliveryReviewerId") else {
        return Ok(false);
    };
    let attempt = work::current_attempt(task)?;
    let tid = id(task, "id")?;
    let aid = id(attempt, "id")?;
    // A reviewer may have retired while the author worked. Retain the successful
    // result even if its review can no longer be scheduled. Never leave partial work.
    db.execute_batch("SAVEPOINT create_delivery_opinion")?;
    let result = (|| {
        let actor = review::owner(db, p, task)?
            .ok_or_else(|| Failure("Delivery review coordinator unavailable".into()))?;
        routing::admitted(db, p, &actor, reviewer, None)?;
        request(
            db,
            p,
            &json!({"taskId":tid,"attemptId":aid,"reviewerId":reviewer}),
            &actor,
        )
    })();
    match result {
        Ok(opinion) => {
            db.execute_batch("RELEASE create_delivery_opinion")?;
            db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review.opinionStatus','waiting','$.review.opinionTaskId',?) WHERE project=? AND id=?",params![id(&opinion,"id")?,p,aid])?;
        }
        Err(e) => {
            db.execute_batch(
                "ROLLBACK TO create_delivery_opinion; RELEASE create_delivery_opinion",
            )?;
            block(db, p, tid, aid, Some(reviewer), &e.to_string())?;
        }
    }
    Ok(true)
}

fn block(
    db: &Connection,
    p: &str,
    tid: &str,
    aid: &str,
    reviewer: Option<&str>,
    reason: &str,
) -> R<()> {
    let changed=db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review.opinionStatus','blocked','$.review.opinionReason',?) WHERE project=? AND task=? AND id=? AND data->>'$.review.status'='pending' AND coalesce(data->>'$.review.opinionStatus','')!='blocked'",params![reason,p,tid,aid])?;
    if changed > 0 {
        let task = work::task(db, p, tid)?;
        append(
            db,
            p,
            "attempt.opinion.blocked",
            opt(&task, "memberId"),
            Some(tid),
            Some(aid),
            &json!({"reviewerId":reviewer,"reason":reason}),
        )?;
    }
    Ok(())
}

/// Release exactly the originating decision. A late opinion for an overridden
/// decision remains in that reviewer's own history.
pub(super) fn complete_configured(
    db: &Connection,
    p: &str,
    task: &Value,
    outcome: &str,
) -> R<bool> {
    let source = &task["opinionFor"];
    // Late advisory replies remain in the reviewer's history. They cannot
    // become the answer to a different version of the coordinator's request.
    let stale = source.is_object() && review::current_evidence(db, p, task)?.is_none();
    let (Some(tid), Some(aid), Some(decision)) = (
        opt(source, "taskId"),
        opt(source, "attemptId"),
        opt(source, "decisionId"),
    ) else {
        return Ok(stale);
    };
    let waiting:Option<bool>=db.query_row("SELECT data->>'$.review.status'='pending' AND data->>'$.review.opinionStatus' IS 'waiting'
        FROM collab_attempts WHERE project=? AND task=? AND id=? AND data->>'$.review.decisionId'=? AND data->>'$.review.opinionTaskId'=?",
        params![p,tid,aid,decision,id(task,"id")?],|r|r.get(0)).optional()?;
    let Some(waiting) = waiting else {
        return Ok(stale);
    };
    if !waiting {
        return Ok(true);
    }
    if stale {
        block(
            db,
            p,
            tid,
            aid,
            opt(task, "memberId"),
            "Original user request no longer available",
        )?;
    } else if outcome == "succeeded" {
        db.execute("UPDATE collab_attempts SET data=json_set(json_remove(data,'$.review.opinionReason'),'$.review.opinionStatus','ready',
            '$.review.opinionBasis',json(?)) WHERE project=? AND task=? AND id=?",params![task["reviewBasis"].to_string(),p,tid,aid])?;
    } else {
        block(db, p, tid, aid, opt(task, "memberId"), outcome)?;
    }
    release_delivery(db, p, tid, aid)?;
    Ok(stale)
}

fn release_delivery(db: &Connection, p: &str, tid: &str, aid: &str) -> R<()> {
    let task = work::task(db, p, tid)?;
    let attempt = work::current_attempt(&task)?;
    if attempt["id"] != aid || attempt["review"]["outcomePublished"] == true {
        return Ok(());
    }
    work::publish_result(db, p, &task)?;
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review.outcomePublished',json('true')) WHERE project=? AND id=?",params![p,aid])?;
    Ok(())
}

pub(super) fn reconcile_configured(db: &Connection, p: &str) -> R<()> {
    // Recover earlier held results on the first scheduler pass after upgrade.
    let deliver=json_rows(db,"SELECT json_object('task',a.task,'attempt',a.id) FROM collab_attempts a WHERE a.project=?
        AND a.data->>'$.review.status'='pending' AND a.data->>'$.review.opinionStatus' IN ('ready','blocked')
        AND coalesce(a.data->>'$.review.outcomePublished',0)=0
        AND a.rowid=(SELECT max(x.rowid) FROM collab_attempts x WHERE x.project=a.project AND x.task=a.task)",[p])?;
    for row in deliver {
        release_delivery(db, p, id(&row, "task")?, id(&row, "attempt")?)?;
    }

    let rows=json_rows(db,"SELECT json_object('task',a.task,'attempt',a.id,'reviewer',t.data->>'$.deliveryReviewerId')
        FROM collab_attempts a JOIN collab_tasks t ON a.project=t.project AND a.task=t.id
        LEFT JOIN collab_routes r ON r.project=t.project AND r.member=t.data->>'$.deliveryReviewerId'
        WHERE a.project=? AND a.data->>'$.review.status'='pending' AND a.data->>'$.review.opinionStatus'='waiting'
        AND (r.member IS NULL OR r.enabled=0 OR r.lifecycle='retired')",[p])?;
    for row in rows {
        block(
            db,
            p,
            id(&row, "task")?,
            id(&row, "attempt")?,
            opt(&row, "reviewer"),
            "Delivery reviewer unavailable",
        )?;
    }
    Ok(())
}
