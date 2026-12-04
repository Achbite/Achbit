//! Only communication belongs on the conversation bus. Tool output and runtime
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
        "message.sent" => message(actor, payload["to"].clone(), req(payload, "type")?),
        "message.acknowledged" | "message.undeliverable" => {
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
        "attempt.opinion.requested" => message(actor, json!([id(payload, "reviewerId")?]), kind),
        "attempt.opinion.returned" => message(id(payload, "senderId")?, json!([actor]), kind),
        "attempt.review.assigned" => message("@host", json!([actor]), kind),
        "attempt.reviewed" => message(
            opt(payload, "decidedBy").unwrap_or("@host"),
            json!([actor]),
            kind,
        ),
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
            if payload["fromStatus"] == next {
                return Ok(None);
            }
            state("attempt", payload["fromStatus"].clone(), next)
        }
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
    let Some(mut entry) = descriptor(db, p, kind, actor, payload)? else {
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
    // A status notification carries correlation only. Evidence and tool output
    // remain in the originating attempt even when the terminal result is long.
    entry["payload"] = if entry.get("stateSubject").is_some() {
        let mut v = json!({});
        for key in ["runId", "replyTo", "requestId", "reason"] {
            if let Some(value) = payload.get(key).filter(|value| value.is_string()) {
                v[key] = value.clone();
            }
        }
        v
    } else {
        payload.clone()
    };
    db.execute("INSERT INTO collab_session_bus(project,session,seq,audit_seq,type,member,task,attempt,payload,at)
        SELECT ?1,?2,coalesce((SELECT max(seq) FROM collab_session_bus WHERE project=?1 AND session=?2),0)+1,
          ?3,?4,?5,?6,?7,?8,at FROM collab_events WHERE project=?1 AND seq=?3",
        params![p,session,audit_seq,kind,member_id,task,attempt,entry.to_string()])?;
    Ok(())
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
    if after < 0 || before.is_some_and(|s| s <= 0) || !(1..=256).contains(&limit) {
        return fail("Invalid conversation bus cursor or limit");
    }
    let order = if before.is_some() { "DESC" } else { "ASC" };
    let sql=format!("SELECT seq,type,member,task,attempt,payload,at FROM collab_session_bus WHERE project=?1 AND session=?2 AND seq>?3 AND (?4 IS NULL OR seq<?4) ORDER BY seq {order} LIMIT ?5");
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query(params![p, session, after, before, limit as i64])?;
    let mut events = Vec::new();
    while let Some(r) = rows.next()? {
        let mut e: Value = serde_json::from_str(&r.get::<_, String>(5)?)?;
        e["sequence"] = json!(r.get::<_, i64>(0)?);
        e["type"] = json!(r.get::<_, String>(1)?);
        e["createdAt"] = json!(r.get::<_, String>(6)?);
        for (key, i) in [("memberId", 2), ("taskId", 3), ("attemptId", 4)] {
            if let Some(v) = r.get::<_, Option<String>>(i)? {
                e[key] = json!(v);
            }
        }
        events.push(e);
    }
    if before.is_some() {
        events.reverse();
    }
    let last = events
        .last()
        .and_then(|e| e["sequence"].as_i64())
        .unwrap_or(after);
    let first = events
        .first()
        .and_then(|e| e["sequence"].as_i64())
        .or(before)
        .unwrap_or(after);
    let earlier: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_session_bus WHERE project=? AND session=? AND seq<?)",
        params![p, session, first],
        |r| r.get(0),
    )?;
    Ok(json!({"events":events,"throughSequence":last,"hasEarlierEvents":earlier}))
}
