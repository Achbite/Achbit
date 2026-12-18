//! Direct assignments can forward the final answer as ordinary scoped mail.
//! Resolve human names once. A later rename must never redirect a delivery.
use super::*;

pub(super) fn assignee(db: &Connection, p: &str, command: &Value) -> R<Value> {
    let owner = actor(db, p, id(command, "scopeSessionId")?)?;
    if owner["plannerMandate"] != true || command.get("memberId").is_some() {
        return fail("Choose one member in a main conversation");
    }
    routing::address(db, p, &owner, req(command, "member")?, None, |target| {
        target["plannerMandate"] != true
    })
}

fn recipient(db: &Connection, p: &str, sender: &Value, command: &Value) -> R<Value> {
    routing::address(db, p, sender, req(command, "deliverTo")?, None, |target| {
        target["id"] != sender["id"] && entities::may_send(sender, target, "message")
    })
}

pub(super) fn resolve(db: &Connection, p: &str, command: &Value) -> R<Value> {
    let summary =
        |m: &Value| json!({"id":m["id"],"name":m["name"],"registrationId":m["registrationId"]});
    let sender = assignee(db, p, command)?;
    let mut route = json!({"member":summary(&sender)});
    if command.get("deliverTo").is_some() {
        route["recipient"] = summary(&recipient(db, p, &sender, command)?);
    }
    Ok(route)
}

pub(super) fn configure(
    db: &Connection,
    p: &str,
    actor: Option<&Value>,
    sender: &Value,
    command: &Value,
    task: &mut Value,
) -> R<()> {
    if let Some(mode) = mail::delivery_mode(command)? {
        task["deliveryMode"] = json!(mode);
    }
    if actor.is_some_and(|m| m["plannerMandate"] != true)
        || (actor.is_none() && command.get("scopeSessionId").is_none())
        || sender["plannerMandate"] == true
    {
        return fail("Direct forwarding requires a scoped assignment from the user or coordinator");
    }
    if command.get("classicWorkerIds").is_some() || command.get("reviewerId").is_some() {
        return fail("Direct forwarding cannot also start a managed workflow or review");
    }
    let target = recipient(db, p, sender, command)?;
    task["deliverTo"] = target["id"].clone();
    if let Some(appointment) = target.get("appointmentId") {
        task["recipientAppointmentId"] = appointment.clone();
    }
    Ok(())
}

/// Use the original attempt's events. A member can send ordinary letters with
/// the same tags before settling, and a retry can address the same recipient.
pub(super) fn receipt(db: &Connection, p: &str, task: &Value, attempt: &Value) -> R<Value> {
    let target = id(task, "deliverTo")?;
    let row = read_json(db,
        "SELECT json_object(
           'recipientId',?4,'messageId',coalesce(e.payload->>'$.messageId',e.payload->>'$.message.messageId'),
           'deliveryId',d.id,'wakeTaskId',i.wake_task,'reason',coalesce(w.reason,e.payload->>'$.reason'),
           'status',CASE WHEN e.type='task.delivery.failed' THEN 'failed'
                         WHEN e.type='message.review.submitted' THEN 'pendingReview'
                         WHEN w.delivery IS NOT NULL THEN 'withdrawn'
                         WHEN d.ack=1 THEN 'acknowledged' ELSE 'delivered' END)
         FROM collab_events e
         LEFT JOIN collab_deliveries d ON d.project=e.project AND d.seq=e.seq AND d.recipient=?4
         LEFT JOIN collab_withdrawals w ON w.project=d.project AND w.delivery=d.id
         LEFT JOIN collab_external_inputs i ON i.project=d.project AND i.delivery=d.id
         WHERE e.project=?1 AND e.task=?2 AND e.attempt=?3
           AND e.seq > (SELECT seq FROM collab_events WHERE project=?1 AND task=?2 AND attempt=?3
                         AND type='attempt.succeeded' ORDER BY seq DESC LIMIT 1)
           AND ((e.type='message.sent' AND d.sender=?5 AND e.payload->>'$.tags'='[\"direct-result\"]')
             OR (e.type='message.review.submitted' AND e.payload->>'$.message.tags'='[\"direct-result\"]'
                 AND e.payload->>'$.message.to[0]'=?4)
             OR (e.type='task.delivery.failed' AND e.payload->>'$.recipientId'=?4))
         ORDER BY e.seq DESC LIMIT 1",
         params![p,id(task,"id")?,id(attempt,"id")?,target,id(task,"memberId")?])?;
    let mut result = row.unwrap_or_else(|| json!({"status":"notSent","recipientId":target}));
    result
        .as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    Ok(result)
}

pub(super) fn deliver(
    db: &Connection,
    p: &str,
    task: &Value,
    attempt: &str,
    result: &str,
) -> R<()> {
    let Some(target) = opt(task, "deliverTo") else {
        return Ok(());
    };
    let sender = id(task, "memberId")?;
    // Keep successful output and its decision even if a route is withdrawn mid-run.
    // The enclosing settlement transaction still owns both the mail and the receipt.
    db.execute_batch("SAVEPOINT direct_delivery")?;
    let send = || -> R<Value> {
        let from = enabled_member(db, p, sender)?;
        routing::assignable(db, p, sender)?;
        routing::admitted(db, p, &from, target, None)?;
        let to = enabled_member(db, p, target)?;
        if to["appointmentId"] != task["recipientAppointmentId"] {
            return fail("The recipient's appointment changed before delivery");
        }
        if !entities::may_send(&from, &to, "message") {
            return fail("The assignee can no longer message the selected recipient");
        }
        let mut letter =
            json!({"to":[target],"type":"message","tags":["direct-result"],"text":result});
        if let Some(mode) = task.get("deliveryMode") {
            letter["deliveryMode"] = mode.clone();
        }
        mail::send(db, p, &from, &letter, Some(attempt))
    };
    match send() {
        // A gated message can still be pending or invalidated. The gate owns
        // the decision and records a failure against this same source attempt.
        Ok(_) => db.execute_batch("RELEASE direct_delivery")?,
        Err(error) => {
            db.execute_batch("ROLLBACK TO direct_delivery; RELEASE direct_delivery")?;
            append(
                db,
                p,
                "task.delivery.failed",
                Some(sender),
                Some(id(task, "id")?),
                Some(attempt),
                &json!({"recipientId":target,"reason":error.to_string()}),
            )?;
        }
    }
    Ok(())
}
