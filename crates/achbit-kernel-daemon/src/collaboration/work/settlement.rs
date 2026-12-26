use super::*;

/// Direct and review-gated outcomes use the same result reference and the same exact wait keys.
pub(in crate::collaboration) fn publish_result(
    db: &Connection,
    project_id: &str,
    task: &Value,
) -> R<()> {
    let current = current_attempt(task)?;
    let attempt_id = id(current, "id")?;
    let task_id = id(task, "id")?;
    let member = id(task, "memberId")?;
    let original = opt(task, "requestedBy");
    let retry_by = opt(current, "supervisedRetryBy").filter(|m| Some(*m) != original);
    let reviewer =
        opt(&current["review"], "ownerId").filter(|m| Some(*m) != original && Some(*m) != retry_by);
    for recipient in [original, retry_by, reviewer].into_iter().flatten() {
        let published:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
            WHERE d.project=? AND d.recipient=? AND e.task=? AND e.attempt=? AND e.type='message.sent' AND e.payload->>'$.type'='task.result')",params![project_id,recipient,task_id,attempt_id],|r|r.get(0))?;
        if published {
            continue;
        }
        let authorized = if Some(recipient) == original
            && terminal::retired_return(db, project_id, attempt_id, member, recipient)?
        {
            true
        } else if let (Ok(sender), Ok(target)) = (
            enabled_member(db, project_id, member),
            enabled_member(db, project_id, recipient),
        ) {
            entities::related(&sender, &target)
                && (Some(recipient) == original
                    || supervision::is_owner(db, project_id, task, recipient)?)
        } else {
            false
        };
        if authorized {
            supervision::deliver_result(
                db,
                project_id,
                task,
                attempt_id,
                recipient,
                req(current, "status")?,
                current["result"].as_str().unwrap_or(""),
                false,
            )?;
        }
    }
    Ok(())
}
pub(in crate::collaboration) fn settle(
    db: &Connection,
    project_id: &str,
    task_data: &Value,
    attempt_data: Value,
    outcome: &str,
    result: &str,
) -> R<Value> {
    if !matches!(outcome, "succeeded" | "failed" | "cancelled") {
        return fail("Invalid attempt outcome");
    }
    if attempt_data["status"] == outcome && attempt_data["result"].as_str().unwrap_or("") == result
    {
        return Ok(task_data.clone());
    }
    let cancellable = outcome == "cancelled"
        && matches!(attempt_data["status"].as_str(), Some("queued" | "waiting"));
    if attempt_data["status"] != "running" && !cancellable {
        return fail("Attempt is not running");
    }
    finish(db, project_id, task_data, attempt_data, outcome, result)
}

/// A rejected launch has no running session. Only the Host scheduler can settle it here.
pub(in crate::collaboration) fn reject_launch(
    db: &Connection,
    project_id: &str,
    task: &Value,
    reason: &str,
) -> R<Value> {
    let attempt = current_attempt(task)?;
    // A native lease can precede its Session.
    if !matches!(
        opt(attempt, "status"),
        Some("queued" | "running" | "waiting")
    ) || attempt["registration"]["kind"] != "native"
    {
        return fail("No pending native launch");
    }
    finish(db, project_id, task, attempt.clone(), "failed", reason)
}

/// A managed job that failed preflight was never claimed by an external worker.
pub(super) fn reject_external_launch(
    db: &Connection,
    project_id: &str,
    task: &Value,
    reason: &str,
) -> R<()> {
    let attempt = current_attempt(task)?;
    let registration = &attempt["registration"];
    if task["status"] != "queued"
        || attempt["status"] != "queued"
        || req(registration, "kind")? == "native"
        || opt(registration, "launchMode").unwrap_or("managed") != "managed"
    {
        return fail("No queued managed external launch");
    }
    finish(db, project_id, task, attempt.clone(), "failed", reason).map_err(|error| {
        Failure(format!(
            "Failed to record external launch rejection ({reason}): {error}"
        ))
    })?;
    Ok(())
}

fn finish(
    db: &Connection,
    project_id: &str,
    task_data: &Value,
    mut attempt_data: Value,
    outcome: &str,
    result: &str,
) -> R<Value> {
    if outcome == "succeeded"
        && task_data.get("supervises").is_none()
        && task_data.get("reviewWake").is_none()
        && task_data.get("opinionFor").is_none()
        && task_data.get("inboxWake").is_none()
        && task_data["classic"]["stage"] != "review"
    {
        attempt_data["review"] =
            json!({"decisionId":random_id(db)?,"status":"pending","ownerId":null});
        if let Some(basis) = review::evidence(db, project_id, &task_data["userRequest"])? {
            attempt_data["review"]["reviewBasis"] = basis.stamp;
        }
        if let Some(owner) = review::owner(db, project_id, task_data)? {
            attempt_data["review"]["ownerId"] = owner["id"].clone();
        }
    }
    attempt_data["result"] = json!(result);
    let attempt_id = id(&attempt_data, "id")?.to_owned();
    let finished = set_status(
        db,
        project_id,
        task_data,
        attempt_data,
        outcome,
        &json!({"result":result}),
    )?;
    terminal::freeze(db, project_id, &finished, &attempt_id)?;
    if outcome == "succeeded" && task_data["cancelRequested"] != true {
        direct::deliver(db, project_id, &finished, &attempt_id, result)?;
    }
    let hold = workflow::advance(db, project_id, &finished, outcome)?
        || if outcome == "succeeded" && current_attempt(&finished)?["review"]["status"] == "pending"
        {
            opinion::start_configured(db, project_id, &finished)?
        } else {
            false
        };
    let stale_opinion = opinion::complete_configured(db, project_id, task_data, outcome)?;
    if outcome == "failed" && task_data.get("opinionFor").is_none() {
        supervision::assign(db, project_id, task_data, &attempt_id, result)?;
    } else if !hold && !stale_opinion {
        publish_result(db, project_id, &finished)?;
    }
    gate::settled(db, project_id, task_data, &attempt_id, outcome, result)?;
    file_approval::end_attempt(db, project_id, &attempt_id)?;
    vendor_inputs::end_attempt(db, project_id, &attempt_id)?;
    external_inbox::end_attempt(db, project_id, &attempt_id)?;
    if task_data["inboxWake"] == true && outcome != "failed" {
        // A fast terminal frame can win the race with the next batch. Release only
        // never-offered inputs. A known rejection gets at most one automatic wake.
        db.execute(
            "UPDATE collab_external_inputs SET wake_task=NULL WHERE project=? AND wake_task=?
            AND state='scheduled' AND attempt IS NOT ?",
            params![project_id, id(task_data, "id")?, attempt_id],
        )?;
    }
    retirement::advance(db, project_id, id(task_data, "memberId")?)?;
    if outcome == "failed" || hold {
        task(db, project_id, id(task_data, "id")?)
    } else {
        Ok(finished)
    }
}

pub(in crate::collaboration) fn settle_bound(
    db: &Connection,
    project_id: &str,
    session_id: &str,
    run: &str,
    payload: &Value,
) -> R<()> {
    let mut statement=db.prepare("SELECT task,id FROM collab_attempts WHERE project=? AND session=? AND run=? AND status='running'")?;
    let list = statement
        .query_map(params![project_id, session_id, run], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (task_id, attempt_id) in list {
        let task_data = task(db, project_id, &task_id)?;
        let attempt_data = current_attempt(&task_data)?;
        if opt(attempt_data, "id") != Some(&attempt_id) {
            continue;
        }
        let outcome = match opt(payload, "outcome") {
            Some("completed") => "succeeded",
            Some("cancelled") => "cancelled",
            Some("failed" | "indeterminate") => "failed",
            _ => continue,
        };
        let result = opt(&payload["error"], "message").unwrap_or("");
        let final_text: Option<String> = if result.is_empty() && outcome == "succeeded" {
            db.query_row("SELECT json_extract(payload_json,'$.content') FROM journal.session_events WHERE session_id=?
                AND run_id=? AND event_type='message.committed'
                AND json_extract(payload_json,'$.role')='assistant'
                AND json_extract(payload_json,'$.messageId')=? ORDER BY sequence DESC LIMIT 1",params![session_id,run,opt(payload,"finalMessageId")],|r|r.get(0)).optional()?
        } else {
            None
        };
        if recovery::handoff(db, project_id, &task_data, attempt_data, outcome, result)? {
            continue;
        }
        settle(
            db,
            project_id,
            &task_data,
            attempt_data.clone(),
            outcome,
            final_text.as_deref().unwrap_or(result),
        )?;
    }
    Ok(())
}
