//! Communication and collaboration state belong on the conversation bus. Tool output and runtime
//! activity stay with the originating Session/attempt.
use super::*;

fn descriptor(
    db: &Connection,
    p: &str,
    kind: &str,
    actor: &str,
    payload: &Value,
) -> R<Option<Value>> {
    let message = |sender: &str, to: Value, ty: &str| json!({"senderId":sender,"recipientIds":to,"messageType":ty});
    let state = |subject: &str, from: Value, to: &str| json!({"stateSubject":subject,"fromStatus":from,"toStatus":to});
    let entry = match kind {
        "team.failureReviewer.updated" => message(
            req(payload, "actorId")?,
            json!([opt(payload, "reviewerId").unwrap_or(actor)]),
            kind,
        ),
        "vendor.input.requested" => message(actor, json!(["@user"]), kind),
        "vendor.input.answered" => message("@user", json!([actor]), kind),
        "vendor.input.returned" => state("vendor.input", json!("answered"), "returned"),
        "vendor.input.closed" => state("vendor.input", Value::Null, "closed"),
        "message.sent" => message(actor, payload["to"].clone(), req(payload, "type")?),
        "task.delivery.failed" => state("delivery", json!("pending"), "failed"),
        "message.acknowledged"
        | "message.undeliverable"
        | "message.external.offered"
        | "message.external.accepted"
        | "message.external.deferred"
        | "message.external.uncertain" => {
            let sender: Option<String> = db
                .query_row(
                    "SELECT sender FROM collab_deliveries WHERE project=? AND id=?",
                    params![p, opt(payload, "deliveryId")],
                    |r| r.get(0),
                )
                .optional()?;
            message(
                if kind == "message.acknowledged" {
                    actor
                } else {
                    "@host"
                },
                json!(sender.into_iter().collect::<Vec<_>>()),
                kind,
            )
        }
        "message.review.submitted" => {
            let m = &payload["message"];
            let reviewer:String=db.query_row("SELECT json_extract(data,'$.reviewerId') FROM collab_message_reviews WHERE project=? AND id=?",params![p,id(m,"messageId")?],|r|r.get(0))?;
            message(actor, json!([reviewer]), kind)
        }
        "message.review.decided" => message(actor, json!([id(payload, "senderId")?]), kind),
        "task.created" => message(
            opt(payload, "senderId").unwrap_or("@host"),
            json!([actor]),
            kind,
        ),
        "task.cancel.requested" => message(
            opt(payload, "senderId").unwrap_or("@host"),
            json!([actor]),
            kind,
        ),
        "attempt.queued" if payload["dispatch"].is_string() => {
            message(req(payload, "senderId")?, json!([actor]), "task.reassigned")
        }
        "attempt.supervision" => {
            let before = payload
                .get("previousPhase")
                .unwrap_or(&payload["fromStatus"]);
            let after = opt(payload, "phase")
                .or_else(|| opt(payload, "status"))
                .unwrap_or("assigned");
            if before.as_str() == Some(after) {
                return Ok(None);
            }
            state("supervision", before.clone(), after)
        }
        "attempt.review.inspected" => state("review", json!("pending"), "inspected"),
        "run.waiting" if payload["reason"] == "plan" => state("plan", Value::Null, "awaitingUser"),
        "plan.confirmed"
        | "plan.revision.requested"
        | "plan.cancelled"
        | "plan.invalidated"
        | "plan.review.requested"
            if payload["closesHumanWait"] == true =>
        {
            state(
                "plan",
                json!("awaitingUser"),
                match kind {
                    "plan.confirmed" => "confirmed",
                    "plan.revision.requested" => "revisionRequested",
                    "plan.cancelled" => "cancelled",
                    "plan.invalidated" => "invalidated",
                    _ => "reviewing",
                },
            )
        }
        "attempt.opinion.blocked" => state("review", Value::Null, "blocked"),
        "attempt.opinion.requested" => message(actor, json!([id(payload, "reviewerId")?]), kind),
        "attempt.opinion.returned" => message(id(payload, "senderId")?, json!([actor]), kind),
        "attempt.review.assigned" => message("@host", json!([actor]), kind),
        "member.assignment.required" => message("@host", json!([actor]), kind),
        "team.classic.updated" => state(
            "team.classic",
            Value::Null,
            if payload["enabled"] == true {
                "enabled"
            } else {
                "disabled"
            },
        ),
        // task.created owns the actual assignment. This edge only names its inputs.
        "classic.material" => state("classic", Value::Null, "attached"),
        "classic.assigned" => state("classic", Value::Null, req(payload, "stage")?),
        "classic.reviewed" => message(actor, json!([identity_field(payload, "ownerId")?]), kind),
        "classic.reported" => state("classic", json!("review"), "reported"),
        "classic.escalated" => state("classic", Value::Null, "escalated"),
        "project.accepted" => message(actor, json!(["@user"]), kind),
        "attempt.reviewed" => message(
            opt(payload, "decidedBy").unwrap_or("@host"),
            json!([actor]),
            kind,
        ),
        "file.write.requested" | "file.write.deferred" => message(
            actor,
            json!([match opt(payload, "status") {
                Some("model" | "reviewing") => "@approval-reviewer",
                Some("human") => "@user",
                _ => "@host",
            }]),
            kind,
        ),
        "file.write.reviewed" | "file.write.decided" => message(
            if kind == "file.write.reviewed" {
                "@approval-reviewer"
            } else {
                "@user"
            },
            json!([actor]),
            kind,
        ),
        "file.write.review.started" => state("file.write", json!("model"), "reviewing"),
        "file.write.finished" => state("file.write", Value::Null, req(payload, "status")?),
        "evidence.requested" => message(
            actor,
            json!([match opt(payload, "status") {
                Some("human") => "@user",
                Some("model" | "reviewing") => "@approval-reviewer",
                _ => "@host",
            }]),
            "evidence.read",
        ),
        "evidence.reviewed" | "evidence.user.decided" => message(
            if kind == "evidence.reviewed" {
                "@approval-reviewer"
            } else {
                "@user"
            },
            json!([actor]),
            kind,
        ),
        "source.received" => message("@source", json!([actor]), req(payload, "source")?),
        "attempt.running" | "attempt.waiting" | "attempt.queued" | "attempt.succeeded"
        | "attempt.failed" | "attempt.cancelled" => {
            let next = kind.strip_prefix("attempt.").unwrap();
            if payload["fromStatus"] == next
                && kind == "attempt.queued"
                && payload["previousAttemptId"].is_string()
            {
                return Ok(Some(state("attempt", Value::Null, "queued")));
            }
            if payload["fromStatus"] == next {
                return Ok(None);
            }
            state("attempt", payload["fromStatus"].clone(), next)
        }
        "member.draining" | "member.stopping" | "member.retired" => state(
            "member",
            payload["fromStatus"].clone(),
            kind.strip_prefix("member.").unwrap(),
        ),
        "member.waiting" => state("dependency", Value::Null, "waiting"),
        "member.resumed" => state("dependency", json!("waiting"), "resolved"),
        _ => return Ok(None),
    };
    Ok(Some(entry))
}

pub(super) fn record(
    db: &Connection,
    p: &str,
    audit_seq: i64,
    kind: &str,
    member_id: Option<&str>,
    task: Option<&str>,
    attempt: Option<&str>,
    payload: &Value,
) -> R<()> {
    let Some(actor) = member_id else {
        return Ok(());
    };
    let Some(entry) = descriptor(db, p, kind, actor, payload)? else {
        return Ok(());
    };
    let Some(root) = team::root_for_member(db, p, actor)? else {
        return Ok(());
    };
    let session: Option<String> = db
        .query_row(
            "SELECT session FROM collab_members WHERE project=? AND id=?",
            params![p, root],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(session) = session else {
        return Ok(());
    };
    write(
        db, p, &session, audit_seq, kind, member_id, task, attempt, payload, entry,
    )
}

pub(super) fn restore(
    db: &Connection,
    p: &str,
    session: &str,
    audit: i64,
    kind: &str,
    actor: &str,
    task: Option<&str>,
    attempt: Option<&str>,
    payload: &Value,
) -> R<()> {
    let Some(entry) = descriptor(db, p, kind, actor, payload)? else {
        return Ok(());
    };
    write(
        db,
        p,
        session,
        audit,
        kind,
        Some(actor),
        task,
        attempt,
        payload,
        entry,
    )
}

fn write(
    db: &Connection,
    p: &str,
    session: &str,
    audit_seq: i64,
    kind: &str,
    member_id: Option<&str>,
    task: Option<&str>,
    attempt: Option<&str>,
    payload: &Value,
    entry: Value,
) -> R<()> {
    let mut entry = bus_reader::projection(entry, kind, payload);
    bus_reader::attach_cause(db, p, payload, &mut entry)?;
    if task.is_none() && entry["payload"]["orderId"].is_null() {
        if let Some(order) = referenced_order(db, p, session, kind, &entry)? {
            entry["payload"]["orderId"] = json!(order);
        }
    }
    db.execute("INSERT INTO collab_session_bus(project,session,seq,audit_seq,type,member,task,attempt,payload,at)
        SELECT ?1,?2,coalesce((SELECT max(seq) FROM collab_session_bus WHERE project=?1 AND session=?2),0)+1,
          ?3,?4,?5,?6,?7,?8,coalesce(CASE WHEN length(?9)>=12 AND ?9 NOT GLOB '*[^0-9]*' THEN strftime('%Y-%m-%dT%H:%M:%fZ',cast(?9 AS REAL)/1000,'unixepoch') ELSE ?9 END,at) FROM collab_events WHERE project=?1 AND seq=?3",
        params![p,session,audit_seq,kind,member_id,task,attempt,entry.to_string(),opt(payload,"occurredAt")])?;
    let sequence = delivery_seq(db, p, audit_seq)?;
    bus_reader::index(db, p, session, sequence, member_id, task, attempt, &entry)?;
    Ok(())
}

// A delivery receipt points to the message itself. Its inherited replyTo can
// name a different object (the executor's task on a task.result message).
fn referenced_order(
    db: &Connection,
    p: &str,
    session: &str,
    kind: &str,
    entry: &Value,
) -> R<Option<String>> {
    let key = if entry["deliveryId"].is_string() {
        opt(entry, "messageId")
    } else {
        opt(entry, "replyTo")
    };
    let Some(key) = key else { return Ok(None) };
    let order: Option<String> = db
        .query_row(
            "SELECT coalesce(t.data->>'$.classic.orderId', b.payload->>'$.payload.orderId')
         FROM collab_bus_keys k JOIN collab_session_bus b USING(project,session,seq)
         LEFT JOIN collab_tasks t ON t.project=b.project AND t.id=b.task
         WHERE k.project=? AND k.session=? AND k.kind='messageId' AND k.value=?
         AND b.type='message.sent' ORDER BY k.seq LIMIT 1",
            params![p, session, key],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if order.is_some() || !matches!(kind, "member.waiting" | "member.resumed") {
        return Ok(order);
    }
    // The main conversation may be waiting on the order itself.
    Ok(db
        .query_row(
            "SELECT t.data->>'$.classic.orderId' FROM collab_tasks t
         JOIN collab_bus_keys k ON k.project=t.project AND k.value=t.id
         WHERE t.project=? AND t.id=? AND k.session=? AND k.kind='object' LIMIT 1",
            params![p, key, session],
            |r| r.get(0),
        )
        .optional()?
        .flatten())
}

pub(super) fn delivery_seq(db: &Connection, p: &str, audit: i64) -> R<i64> {
    Ok(db.query_row("SELECT coalesce((SELECT seq FROM collab_session_bus WHERE project=?1 AND audit_seq=?2),?2)",params![p,audit],|r|r.get(0))?)
}
pub(super) fn head_for_member(db: &Connection, p: &str, me: &Value) -> R<i64> {
    let Some(root) = team::root_for_member(db, p, member_id(me)?)? else {
        return seq(db, p);
    };
    Ok(db.query_row("SELECT coalesce(max(b.seq),0) FROM collab_session_bus b JOIN collab_members r ON r.project=b.project AND r.session=b.session WHERE r.project=? AND r.id=?",params![p,root],|r|r.get(0))?)
}

pub(super) fn page(
    db: &Connection,
    p: &str,
    session: &str,
    after: i64,
    before: Option<i64>,
    limit: usize,
) -> R<Value> {
    verify_session(db, p, session)?;
    bus_reader::query(
        db,
        p,
        session,
        &json!({"afterSequence":after,"beforeSequence":before,"limit":limit}),
    )
}
