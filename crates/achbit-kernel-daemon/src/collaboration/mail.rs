use super::*;

pub(super) fn visible(
    db: &Connection,
    p: &str,
    sender: &str,
    to: &Value,
    kind: &str,
    delivery: &str,
) -> R<bool> {
    if sender == "@host" {
        return Ok(kind == "assignment.required" && to["plannerMandate"] == true
            && db.query_row("SELECT EXISTS(SELECT 1 FROM collab_deliveries d JOIN collab_events e USING(project,seq)
             WHERE d.project=? AND d.id=? AND d.recipient=? AND e.type='member.assignment.required' AND e.member=d.recipient)",
                params![p,delivery,member_id(to)?],|row|row.get::<_,bool>(0))?);
    }
    if kind == "handoff"
        && to["firstWork"] == "assignment"
        && deferred_assignment_origin(db, p, member_id(to)?, delivery)?.is_some()
    {
        return Ok(false);
    }
    if kind == "failure.escalated" {
        return supervision::escalated_mail_visible(db, p, sender, to, delivery);
    }
    if kind == "answer" {
        let reply:Option<String>=db.query_row("SELECT e.payload->>'$.replyTo' FROM collab_events e JOIN collab_deliveries d ON e.project=d.project AND e.seq=d.seq WHERE d.project=? AND d.id=? AND e.payload->>'$.replyTo' IS NOT NULL",params![p,delivery],|r|r.get(0)).optional()?;
        if let Some(reply) = reply {
            if supervision::reply_recipient(db, p, sender, &reply)?.as_deref()
                == Some(member_id(to)?)
            {
                return Ok(true);
            }
        }
    }
    if kind == "task.result"
        && (terminal::retired_delivery(db, p, delivery, sender, member_id(to)?)?
            || supervision::notice_visible(db, p, sender, to, delivery)?)
    {
        return Ok(true);
    }
    match enabled_member(db, p, sender) {
        Ok(from) if entities::may_send(&from, to, kind) => Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM collab_routes s JOIN collab_routes r ON s.project=r.project AND s.scope=r.scope WHERE s.project=? AND s.member=? AND r.member=? AND s.enabled=1 AND r.enabled=1)",params![p,sender,member_id(to)?],|row|row.get(0))?),
        Ok(from) => consult::delivery(db, p, delivery, &from, to, kind),
        Err(_) => Ok(false),
    }
}
// Peer content stays in the recipient's inbox. Only the coordinator can resolve
// an assignment-first member's missing mandate for this particular order.
fn deferred_assignment_origin(
    db: &Connection,
    p: &str,
    to: &str,
    delivery: &str,
) -> R<Option<Value>> {
    read_json(
        db,
        "WITH letter(origin) AS (
        SELECT coalesce(src.data->'$.userRequest',e.payload->'$.userRequest')
        FROM collab_deliveries d JOIN collab_events e USING(project,seq)
        LEFT JOIN collab_tasks src ON src.project=e.project AND src.id=e.task
        WHERE d.project=?1 AND d.id=?2 AND e.payload->>'$.replyTo' IS NULL)
        SELECT origin FROM letter WHERE origin IS NOT NULL AND NOT EXISTS(
           SELECT 1 FROM collab_tasks t WHERE t.project=?1 AND t.member=?3
           AND (t.data->>'$.requestedBy' IS NOT NULL OR t.id=origin->>'$.taskId')
           AND t.data->>'$.userRequest.sessionId' IS origin->>'$.sessionId'
           AND t.data->>'$.userRequest.messageId' IS origin->>'$.messageId'
           AND t.data->>'$.userRequest.taskId' IS origin->>'$.taskId')",
        params![p, delivery, to],
    )
}

pub(super) fn notify_missing_assignment(
    db: &Connection,
    p: &str,
    to: &Value,
    delivery: &str,
    message: &str,
) -> R<()> {
    let target = member_id(to)?;
    let Some(origin) = deferred_assignment_origin(db, p, target, delivery)? else {
        return Ok(());
    };
    let Some(root) = team::root_for_member(db, p, target)? else {
        return Ok(());
    };
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_events WHERE project=?1 AND member=?2
        AND type='member.assignment.required' AND payload->>'$.targetMemberId'=?3
        AND payload->>'$.userRequest.sessionId' IS ?4 AND payload->>'$.userRequest.messageId' IS ?5
        AND payload->>'$.userRequest.taskId' IS ?6)",
        params![
            p,
            root,
            target,
            opt(&origin, "sessionId"),
            opt(&origin, "messageId"),
            opt(&origin, "taskId")
        ],
        |r| r.get(0),
    )?;
    if exists {
        return Ok(());
    }
    let name = req(to, "name")?;
    let notification = json!({"messageId":random_id(db)?,"from":"@host","to":[root],"type":"assignment.required",
        "targetMemberId":target,"userRequest":origin,"sourceMessageId":message,
        "text":format!("A peer handoff is queued for {name}. This member starts from a formal assignment for this order. Dispatch its planned assignment if still outstanding. The original letter will be delivered to {name} in that turn.")});
    let seq = append(
        db,
        p,
        "member.assignment.required",
        Some(&root),
        None,
        None,
        &notification,
    )?;
    db.execute(
        "INSERT INTO collab_deliveries(project,id,seq,sender,recipient) VALUES(?,?,?,'@host',?)",
        params![p, random_id(db)?, seq, root],
    )?;
    Ok(())
}

// Older task-result events already stored the producing task and attempt in
// their journal columns. Expose the same correlation contract when replayed.
fn delivery_payload(db: &Connection, p: &str, row: &rusqlite::Row<'_>) -> R<Value> {
    let mut payload: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
    if payload["type"] == "task.result" && !payload["resultRef"].is_object() {
        if let (Some(t), Some(a)) = (
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ) {
            payload["resultRef"] = json!({"taskId":t,"attemptId":a});
        }
    }
    bus_reader::hydrate_message(db, p, &mut payload)?;
    Ok(payload)
}
pub(super) fn attach_review(row: &rusqlite::Row<'_>, message: &mut Value) -> R<()> {
    if let Some(status) = row.get::<_, Option<String>>("review_status")? {
        message["reviewStatus"] = json!(status);
    }
    Ok(())
}

pub(super) fn add_reply_address(db: &Connection, p: &str, message: &mut Value) -> R<()> {
    let (Some(sender), Some(message_id)) = (opt(message, "from"), opt(message, "messageId")) else {
        return Ok(());
    };
    if message["type"] == "question" {
        message["replyWith"] =
            json!({"action":"message.send","to":[sender],"type":"answer","replyTo":message_id});
    } else if message["type"] == "ready" {
        // The producer can receive a handoff before it has parked on its readiness letter.
        message["replyWith"] = json!({"replyTo":message_id});
    } else {
        // A receipt may also ask for a handoff. Offer its correlation only when the sender
        // has parked on this exact letter. The recipient still chooses what the reply means.
        let waiting: bool = db.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM collab_waits WHERE project=?1 AND member=?2 AND reply_to=?3
                UNION ALL
                SELECT 1 FROM collab_tasks t JOIN collab_attempts a ON a.rowid=(
                    SELECT max(last.rowid) FROM collab_attempts last WHERE last.project=t.project AND last.task=t.id)
                WHERE t.project=?1 AND t.member=?2 AND t.status='waiting' AND a.status='waiting'
                  AND a.data->>'$.replyTo'=?3 AND json_type(a.data,'$.checkpoint')='text')",
            params![p, sender, message_id],
            |row| row.get(0),
        )?;
        if waiting {
            message["replyWith"] = json!({"replyTo":message_id});
        }
    }
    Ok(())
}

pub(super) fn inbox(db: &Connection, p: &str, me: &Value, v: &Value) -> R<Value> {
    inbox_for_attempt(db, p, me, v, None)
}

fn inbox_for_attempt(
    db: &Connection,
    p: &str,
    me: &Value,
    v: &Value,
    attempt: Option<&str>,
) -> R<Value> {
    Ok(
        json!({"deliveries":inbox_page(db,p,me,v,false,attempt)?,"throughSequence":team_bus::head_for_member(db,p,me)?}),
    )
}

fn inbox_page(
    db: &Connection,
    p: &str,
    me: &Value,
    v: &Value,
    checkpoint: bool,
    attempt: Option<&str>,
) -> R<Vec<Value>> {
    let mut st=db.prepare(concat!("WITH reserved AS (", include_str!("reserved_external_deliveries.sql"), ")
        SELECT d.id,d.seq,d.sender,e.payload,e.task,e.attempt,coalesce(sender.data->>'$.name',d.sender),
            (", include_str!("direct_result.sql"), ") AS review_status
        FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        LEFT JOIN collab_members sender ON sender.project=d.project AND sender.id=d.sender WHERE d.project=? AND d.recipient=? AND d.ack=0
        AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=d.project AND x.delivery=d.id)
        AND NOT EXISTS(SELECT 1 FROM collab_external_inputs i WHERE i.project=d.project AND i.delivery=d.id AND (i.state='offered' OR (?3 AND i.state!='scheduled')))
        AND (?3 OR NOT EXISTS(SELECT 1 FROM reserved r WHERE r.project=d.project AND r.delivery=d.id AND r.attempt IS NOT ?4))
        AND (?5 IS NULL OR d.id=?5)
        ORDER BY d.seq"))?;
    let recipient = member_id(me)?;
    let mut rows = st.query(params![
        p,
        recipient,
        checkpoint,
        attempt,
        opt(v, "deliveryId")
    ])?;
    let current = opt(v, "replyTo")
        .map(|key| latest_for_task(db, p, key))
        .transpose()?
        .flatten();
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let sender: String = row.get(2)?;
        if opt(v, "from").is_some_and(|filter| filter != sender) {
            continue;
        }
        let mut payload = delivery_payload(db, p, row)?;
        if !visible(
            db,
            p,
            &sender,
            me,
            req(&payload, "type")?,
            &row.get::<_, String>(0)?,
        )? {
            continue;
        }
        if opt(v, "replyTo").is_some_and(|r| !matches_reply(&payload, r, current.as_deref())) {
            continue;
        }
        payload["deliveryId"] = json!(row.get::<_, String>(0)?);
        payload["sequence"] = json!(team_bus::delivery_seq(db, p, row.get::<_, i64>(1)?)?);
        attach_review(row, &mut payload)?;
        payload["to"] = json!(recipient);
        payload["fromName"] = json!(row.get::<_, String>(6)?);
        payload.as_object_mut().unwrap().remove("consultAttempts");
        add_reply_address(db, p, &mut payload)?;
        out.push(payload);
        if out.len() == 100 {
            break;
        }
    }
    Ok(out)
}
pub(super) fn check_reply(db: &Connection, p: &str, sender: &str, reply: Option<&str>) -> R<()> {
    if let Some(reply) = reply {
        let can_read:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_deliveries d JOIN collab_events e ON d.project=e.project
            AND d.seq=e.seq WHERE d.project=? AND (d.recipient=? OR d.sender=?)
            AND json_extract(e.payload,'$.messageId')=? AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x
            WHERE x.project=d.project AND x.delivery=d.id))",params![p,sender,sender,reply],|r|r.get(0))?;
        if !can_read {
            return fail("Unknown or inaccessible original message");
        }
    }
    Ok(())
}

pub(super) fn delivered_from(
    db: &Connection,
    p: &str,
    message: &str,
    from: &str,
    to: &str,
) -> R<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_deliveries d
         JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
         WHERE d.project=? AND d.sender=? AND d.recipient=? AND e.payload->>'$.messageId'=?
         AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=d.project AND w.delivery=d.id))",
        params![p,from,to,message], |r|r.get(0))?)
}

pub(super) fn subscribed_to(member: &Value, kind: &str, tags: &[String]) -> R<bool> {
    Ok(strings(member, "subscriptions")?
        .iter()
        .any(|key| key == kind || tags.contains(key)))
}

pub(super) fn delivery_mode(input: &Value) -> R<Option<&str>> {
    match input.get("deliveryMode") {
        None => Ok(None),
        Some(value) => match value.as_str() {
            Some(mode @ ("notify" | "text" | "work")) => Ok(Some(mode)),
            _ => fail("Unknown deliveryMode"),
        },
    }
}

pub(super) fn send(
    db: &Connection,
    p: &str,
    me: &Value,
    v: &Value,
    attempt: Option<&str>,
) -> R<Value> {
    let sender = member_id(me)?;
    let mut targets = Vec::new();
    let broadcast = bool_field(v, "broadcast", false)?;
    let subscribed = bool_field(v, "subscribers", false)?;
    let kind = opt(v, "type").unwrap_or("message");
    if kind == "task.result" {
        return fail("Task result messages are generated by the execution owner");
    }
    let task_id: Option<String> = attempt
        .map(|a| {
            db.query_row(
                "SELECT task FROM collab_attempts WHERE project=? AND id=?",
                params![p, a],
                |r| r.get::<_, String>(0),
            )
        })
        .transpose()?;
    let mut failure_source = None;
    let exception = if kind == "failure.escalated" {
        if broadcast || subscribed {
            return fail("Failure escalation has one bound recipient");
        }
        let targets = strings(v, "to")?;
        if targets.len() != 1 {
            return fail("Failure escalation has one bound recipient");
        }
        let (source, case) = supervision::escalation_source(
            db,
            p,
            sender,
            &targets[0],
            task_id.as_deref(),
            attempt,
            opt(v, "replyTo"),
        )?;
        failure_source = Some(json!({"taskId":source["id"],"attemptId":case["attemptId"]}));
        if let Some(message) = opt(&case, "escalationMessageId") {
            return Ok(
                json!({"messageId":message,"deliveries":[{"deliveryId":case["escalationDeliveryId"],"to":targets[0],"status":"received"}],"status":"received"}),
            );
        }
        Some(targets[0].clone())
    } else if kind == "answer" && !broadcast && !subscribed {
        opt(v, "replyTo")
            .map(|key| supervision::reply_recipient(db, p, sender, key))
            .transpose()?
            .flatten()
    } else {
        None
    };
    let tags = strings(v, "tags")?;
    let mut consult_paths = serde_json::Map::new();
    // A reply token only addresses a question that was actually delivered to this member.
    // Pass the derived address through the same current mandate checks as an explicit recipient.
    let mut addresses = v.get("to").cloned();
    if kind == "answer"
        && !broadcast
        && !subscribed
        && addresses
            .as_ref()
            .is_none_or(|to| to.as_array().is_some_and(Vec::is_empty))
    {
        if let Some(reply) = opt(v, "replyTo") {
            let original: Option<String> = db.query_row(
                "SELECT d.sender FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
                 WHERE d.project=? AND d.recipient=? AND e.payload->>'$.messageId'=? AND e.payload->>'$.type'='question'
                 AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=d.project AND w.delivery=d.id)",
                params![p,sender,reply], |r| r.get(0)).optional()?;
            if let Some(address) = original {
                addresses = Some(json!([address]));
            }
        }
    }
    if let Some(to) = &addresses {
        let addresses = to
            .as_array()
            .filter(|items| items.len() <= 512)
            .ok_or_else(|| Failure("Invalid recipients".into()))?;
        let introduced = consult::candidates(db, p, sender, attempt, opt(v, "replyTo"))?;
        for address in addresses {
            let address = address
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Failure("Invalid recipient".into()))?;
            let recipient = routing::address(db, p, me, address, opt(v, "replyTo"), |m| {
                opt(m, "id").is_some_and(|candidate| exception.as_deref() == Some(candidate))
                    || entities::may_send(me, m, kind)
                    || (entities::types_allow(me, m, kind)
                        && opt(m, "id").is_some_and(|id| introduced.contains_key(id)))
            })?;
            let target = member_id(&recipient)?.to_owned();
            if exception.as_deref() != Some(target.as_str())
                && !entities::may_send(me, &recipient, kind)
            {
                let origin = &introduced[&target];
                if !consult::current(db, p, origin, me, &recipient, kind)? {
                    return fail("Task consultation is no longer active");
                }
                consult_paths.insert(target.clone(), json!(origin));
            }
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
    }
    let direct_count = targets.len();
    if (broadcast || subscribed) && me["canBroadcast"] != true {
        return fail("Member does not have broadcast permission");
    }
    if broadcast || subscribed {
        for m in routing::contacts(db, p, me)? {
            let recipient = member_id(&m)?.to_string();
            if !entities::may_send(me, &m, kind)
                || routing::admitted(db, p, me, &recipient, opt(v, "replyTo")).is_err()
            {
                continue;
            }
            let matches = subscribed_to(&m, kind, &tags)?;
            if (broadcast || matches) && !targets.contains(&recipient) {
                targets.push(recipient);
            }
        }
    }
    if targets.is_empty() {
        return fail("No eligible recipients");
    }
    if kind == "result" && opt(v, "replyTo").is_none() {
        if let Some(task) = task_id.as_deref() {
            classic::check_result_route(db, p, task, &targets)?;
        }
    }
    check_reply(db, p, sender, opt(v, "replyTo"))?;
    let message = random_id(db)?;
    let mut payload = json!({"messageId":message,"from":sender,"to":targets,"type":kind,"text":req(v,"text")?,"tags":tags});
    if let Some(mode) = delivery_mode(v)? {
        if kind != "message" || v.get("replyTo").is_some() || broadcast || subscribed {
            return fail("deliveryMode applies only to a directed message");
        }
        payload["deliveryMode"] = json!(mode);
    }
    if let Some(origin) = failure_source {
        payload["failureSource"] = origin;
    }
    if !consult_paths.is_empty() {
        payload["consultAttempts"] = Value::Object(consult_paths);
    }
    let duty: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE project=? AND member=? AND status='running'
        AND json_type(data,'$.ruleId') IS NOT NULL)",
        params![p, sender],
        |r| r.get(0),
    )?;
    if task_id.is_none() {
        if let (Some(session), Some(run)) = (opt(v, "sessionId"), opt(v, "runId")) {
            if let Some(origin) = review::session_request(db, p, session, run)? {
                payload["userRequest"] = origin;
            }
        }
    }
    if duty {
        payload["originDuty"] = json!(true);
    }
    if let Some(r) = opt(v, "replyTo") {
        payload["replyTo"] = json!(r);
    }
    if let Some(receipt) = gate::hold(
        db,
        p,
        &payload,
        v,
        direct_count,
        task_id.as_deref(),
        attempt,
    )? {
        return Ok(receipt);
    }
    publish(db, p, &payload, task_id.as_deref(), attempt)
}

pub(super) fn publish(
    db: &Connection,
    p: &str,
    payload: &Value,
    task_id: Option<&str>,
    attempt: Option<&str>,
) -> R<Value> {
    let sender = id(payload, "from")?;
    let message = id(payload, "messageId")?;
    let targets = strings(payload, "to")?;
    let actor = enabled_member(db, p, sender)?;
    for target in &targets {
        routing::admitted(db, p, &actor, target, opt(payload, "replyTo"))?;
    }
    if let (Some(task), Some(source), [recipient]) = (task_id, attempt, targets.as_slice()) {
        if let Some(receipt) = workflow::attach_material(db, p, task, source, recipient, payload)? {
            return Ok(receipt);
        }
    }
    let seq = append(
        db,
        p,
        "message.sent",
        Some(sender),
        task_id,
        attempt,
        payload,
    )?;
    let mut deliveries = Vec::new();
    for target in targets {
        let delivery = random_id(db)?;
        db.execute(
            "INSERT INTO collab_deliveries(project,id,seq,sender,recipient) VALUES(?,?,?,?,?)",
            params![p, delivery, seq, sender, target],
        )?;
        if payload["type"] == "handoff" {
            let receiver = member(db, p, &target)?;
            if receiver["firstWork"] == "assignment" {
                notify_missing_assignment(db, p, &receiver, &delivery, message)?;
            }
        }
        if let Some(origin) = payload["consultAttempts"]
            .get(&target)
            .and_then(Value::as_str)
        {
            db.execute(
                "INSERT INTO collab_consult_deliveries(project,delivery,attempt) VALUES(?,?,?)",
                params![p, delivery, origin],
            )?;
        }
        if payload["type"] == "failure.escalated" {
            let (source, case) = supervision::escalation_source(
                db,
                p,
                sender,
                &target,
                task_id,
                attempt,
                opt(payload, "replyTo"),
            )?;
            supervision::note_escalation(db, p, &source, case, message, &delivery)?;
        }
        deliveries.push(json!({"deliveryId":delivery,"to":target,"status":"received"}));
    }
    Ok(
        json!({"messageId":message,"sequence":team_bus::delivery_seq(db,p,seq)?,"deliveries":deliveries,"status":"received"}),
    )
}
fn acknowledge(
    db: &Connection,
    p: &str,
    who: &str,
    me: &Value,
    v: &Value,
    attempt: Option<&str>,
) -> R<Value> {
    let delivery = id(v, "deliveryId")?;
    let (sender, ack, kind, reserved): (String, bool, String, Option<String>) = db
        .query_row(
            concat!(
                "WITH reserved AS (",
                include_str!("reserved_external_deliveries.sql"),
                ")
        SELECT d.sender,d.ack,json_extract(e.payload,'$.type'),r.attempt
        FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        LEFT JOIN reserved r ON r.project=d.project AND r.delivery=d.id
        WHERE d.project=?1 AND d.id=?2 AND d.recipient=?3
        AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=?1 AND x.delivery=?2)"
            ),
            params![p, delivery, who],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| Failure("Unknown delivery".into()))?;
    if !ack {
        if reserved
            .as_deref()
            .is_some_and(|owner| Some(owner) != attempt)
        {
            return fail("Delivery is reserved for another attempt");
        }
        if !visible(db, p, &sender, me, &kind, delivery)? {
            return fail("Delivery permission revoked");
        }
        let task: Option<String> = db
            .query_row(
                "SELECT task FROM collab_attempts WHERE project=? AND id=?",
                params![p, attempt],
                |row| row.get(0),
            )
            .optional()?;
        db.execute(
            "UPDATE collab_deliveries SET ack=1 WHERE project=? AND id=?",
            params![p, delivery],
        )?;
        db.execute(
            "UPDATE collab_external_inputs SET state='accepted' WHERE project=?1 AND delivery=?2
            AND (state IN ('scheduled','uncertain') OR (state='offered' AND attempt=?3))",
            params![p, delivery, attempt],
        )?;
        append(
            db,
            p,
            "message.acknowledged",
            Some(who),
            task.as_deref(),
            attempt,
            &json!({"deliveryId":delivery,"from":sender}),
        )?;
    }
    Ok(json!({"deliveryId":delivery,"acknowledged":true}))
}
pub(super) fn command(db: &Connection, p: &str, who: &str, action: &str, v: &Value) -> R<Value> {
    let me = enabled_member(db, p, who)?;
    match action {
        "message.recv" | "message.wait" => inbox(db, p, &me, v),
        "message.await" => await_dependency(db, p, &me, v),
        "message.send" => repeat(db, p, who, v, || {
            let bound:Option<String>=db.query_row(
                "SELECT id FROM collab_attempts WHERE project=? AND session=? AND run=? AND status='running'",
                params![p,opt(v,"sessionId"),opt(v,"runId")],|r|r.get(0)).optional()?;
            send(db, p, &me, v, bound.as_deref())
        }),
        "message.ack" => {
            let bound:Option<String>=db.query_row(
                "SELECT id FROM collab_attempts WHERE project=? AND session=? AND run=? AND status='running'",
                params![p,opt(v,"sessionId"),opt(v,"runId")],|r|r.get(0)).optional()?;
            acknowledge(db, p, who, &me, v, bound.as_deref())
        }
        _ => fail("Unsupported member messaging operation"),
    }
}
pub(crate) fn external_message(
    c: &FsPath,
    s: &FsPath,
    p: &str,
    m: &str,
    attempt: &str,
    v: Value,
) -> Result<Value, String> {
    transaction(c, s, |db| external_command(db, p, m, attempt, &v)).map_err(|e| e.to_string())
}

pub(super) fn external_command(
    db: &Connection,
    p: &str,
    m: &str,
    attempt: &str,
    command_body: &Value,
) -> R<Value> {
    let independent: Option<bool> = db
        .query_row(
            "SELECT (t.data->>'$.classic.stage') IS 'review' FROM collab_attempts a
         JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         JOIN collab_members m ON m.project=t.project AND m.id=t.member
         WHERE a.project=? AND a.id=? AND t.member=? AND a.status='running' AND t.status='running'
         AND json_extract(a.data,'$.registration.id')=json_extract(m.data,'$.registrationId')
         AND coalesce(json_extract(t.data,'$.cancelRequested'),0)=0",
            params![p, attempt, m],
            |row| row.get(0),
        )
        .optional()?;
    match independent {
        None => return fail("No active mandate for this attempt"),
        Some(true) => {
            return fail("An independent report cannot use the team mailbox or manage tasks")
        }
        Some(false) => {}
    }
    let me = enabled_member(db, p, m)?;
    if matches!(command_body["action"].as_str(), Some("task.create" | "task.retry" | "task.review")) && db.query_row(
        "SELECT json_extract(data,'$.dutyReadOnly') IS 1 FROM collab_attempts WHERE project=? AND id=?",
        params![p,attempt], |row|row.get::<_,bool>(0)
    )?{return fail("Read-only duty cannot delegate new work");}
    match req(command_body, "action")? {
        "message.send" => repeat(db, p, m, command_body, || {
            send(db, p, &me, command_body, Some(attempt))
        }),
        "attempt.read" => work::attempt_read(db, p, command_body, Some(&me)),
        "task.review" => repeat(db, p, m, command_body, || {
            work::review(db, p, command_body, Some(&me))
        }),
        action @ ("task.create" | "task.retry") => repeat(db, p, m, command_body, || {
            let mut dispatch = command_body.clone();
            if action == "task.create" {
                dispatch["_sourceAttempt"] = json!(attempt);
            }
            let task = work::task_action(db, p, action, &dispatch, Some(&me))?;
            if action != "task.create" {
                return Ok(task);
            }
            let origin = read_json(db,"SELECT json_extract(t.data,'$.userRequest') FROM collab_attempts a
                JOIN collab_tasks t ON t.id=a.task AND t.project=a.project WHERE a.project=? AND a.id=?
                AND json_type(t.data,'$.userRequest')='object'",params![p,attempt])?;
            opinion::configure_delivery(
                db,
                p,
                command_body,
                review::link_request(db, p, task, origin)?,
            )
        }),
        "message.wait" => park(db, p, m, attempt, &me, command_body),
        "member.contacts" => {
            let mut contacts = Vec::new();
            for target in routing::contacts(db, p, &me)? {
                if entities::related(&me, &target)
                    && enabled_member(db, p, member_id(&target)?).is_ok()
                {
                    contacts.push(json!({"id":target["id"], "name":target["name"], "canDelegate":entities::may_delegate(&me,&target)}));
                }
            }
            Ok(json!({"members":contacts}))
        }
        "message.ack" => acknowledge(db, p, m, &me, command_body, Some(attempt)),
        "message.recv" => inbox_for_attempt(db, p, &me, command_body, Some(attempt)),
        _ => fail("External attempt does not have this operation"),
    }
}

// A parked external CLI releases its process slot. The prompt is reconstructed
// from an explicit checkpoint and a fresh, permission-checked mailbox read.
fn park(db: &Connection, p: &str, m: &str, attempt: &str, me: &Value, v: &Value) -> R<Value> {
    let reply = id(v, "replyTo")?;
    let checkpoint = req(v, "checkpoint")?;
    validate_dependency(db, p, m, reply)?;
    let mut out = inbox_for_attempt(db, p, me, v, Some(attempt))?;
    if out["deliveries"].as_array().is_some_and(|d| !d.is_empty()) {
        out["waiting"] = json!(false);
        return Ok(out);
    }
    let tid: String = db.query_row(
        "SELECT task FROM collab_attempts WHERE project=? AND id=?",
        params![p, attempt],
        |r| r.get(0),
    )?;
    let t = work::task(db, p, &tid)?;
    let mut a = work::current_attempt(&t)?.clone();
    if t["cancelRequested"] == true || a["id"] != attempt {
        return fail("Attempt is no longer available");
    }
    if let Some(answer) = accepted_answer(db, p, &t, reply, None)? {
        let delivery = id(&answer, "deliveryId")?;
        let referenced: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_events WHERE project=? AND task=?
            AND attempt=? AND type='attempt.answer.referenced' AND payload->>'$.deliveryId'=?)",
            params![p, tid, attempt, delivery],
            |r| r.get(0),
        )?;
        if !referenced {
            append(
                db,
                p,
                "attempt.answer.referenced",
                Some(m),
                Some(&tid),
                Some(attempt),
                &json!({"deliveryId":delivery,"replyTo":reply,"receivedAttemptId":answer["acceptedInAttemptId"]}),
            )?;
        }
        out["deliveries"] = json!([answer]);
        out["waiting"] = json!(false);
        return Ok(out);
    }
    external_inbox::end_attempt(db, p, attempt)?;
    a["checkpoint"] = json!(checkpoint);
    a["replyTo"] = json!(reply);
    work::set_status(db, p, &t, a, "waiting", &json!({"replyTo":reply}))?;
    out["waiting"] = json!(true);
    Ok(out)
}
/// A review sees the question, answer and original intake identifiers.
pub(super) fn review_receipts(
    db: &Connection,
    p: &str,
    task: &Value,
    attempt: &str,
) -> R<Vec<Value>> {
    json_rows(
        db,
        include_str!("answered_dependency.sql"),
        params![
            p,
            id(task, "id")?,
            id(task, "memberId")?,
            Option::<&str>::None,
            Option::<&str>::None,
            attempt
        ],
    )
}

/// Original proof is owned by the questioning task. An earlier ACK is never
/// reassigned to the process that looks up that proof.
pub(super) fn accepted_answer(
    db: &Connection,
    p: &str,
    task: &Value,
    question: &str,
    delivery: Option<&str>,
) -> R<Option<Value>> {
    let proof = read_json(
        db,
        include_str!("answered_dependency.sql"),
        params![
            p,
            id(task, "id")?,
            id(task, "memberId")?,
            question,
            delivery,
            Option::<&str>::None
        ],
    )?;
    let Some(proof) = proof else { return Ok(None) };
    let mut message = read_json(
        db,
        "SELECT e.payload FROM collab_events e JOIN collab_deliveries d
        ON e.project=d.project AND e.seq=d.seq WHERE d.project=? AND d.id=?",
        params![p, id(&proof, "deliveryId")?],
    )?
    .ok_or_else(|| Failure("Missing acknowledged answer".into()))?;
    bus_reader::hydrate_message(db, p, &mut message)?;
    message.as_object_mut().unwrap().remove("consultAttempts");
    message["to"] = proof["to"].clone();
    message["deliveryId"] = proof["deliveryId"].clone();
    message["acceptedInAttemptId"] = proof["receivedAttemptId"].clone();
    Ok(Some(message))
}

/// Only undispatched, visible replies may resume a parked external process.
pub(super) fn checkpoint_deliveries(
    db: &Connection,
    p: &str,
    member: &Value,
    reply: &Value,
) -> R<Vec<Value>> {
    inbox_page(db, p, member, &json!({"replyTo":reply}), true, None)
}

// A formal assignment can receive new business input while parked on a progress letter.
// A binding refers to the arriving delivery; the original reply address stays intact.
pub(super) fn resume_deliveries(
    db: &Connection,
    p: &str,
    me: &Value,
    attempt: &Value,
) -> R<Vec<Value>> {
    if let Some(delivery) = opt(attempt, "handoffDeliveryId") {
        return inbox_page(db, p, me, &json!({"deliveryId":delivery}), true, None);
    }
    checkpoint_deliveries(db, p, me, &attempt["replyTo"])
}

fn parked_order_handoff(
    db: &Connection,
    p: &str,
    me: &Value,
    task: &Value,
    attempt: &Value,
) -> R<Option<Value>> {
    if attempt["externalProcessRelease"] != "released" || !task["userRequest"].is_object() {
        return Ok(None);
    }
    let mut q = db.prepare(include_str!("parked_order_handoff.sql"))?;
    let deliveries = q.query_map(
        params![p, member_id(me)?, id(task, "id")?, id(attempt, "replyTo")?],
        |row| row.get::<_, String>(0),
    )?;
    for delivery in deliveries {
        let mut mail = inbox_page(db, p, me, &json!({"deliveryId":delivery?}), true, None)?;
        if let Some(letter) = mail.pop() {
            return Ok(Some(letter));
        }
    }
    Ok(None)
}

pub(super) fn wake_waiters(db: &Connection) -> R<()> {
    let mut st =
        db.prepare("SELECT project,id FROM collab_tasks WHERE status='waiting' ORDER BY rowid")?;
    let waiting = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    for (p, tid) in waiting {
        let t = work::task(db, &p, &tid)?;
        let a = work::current_attempt(&t)?;
        let Ok(me) = enabled_member(db, &p, id(&t, "memberId")?) else {
            continue;
        };
        if a["registration"]["kind"] == "native" {
            continue;
        }
        let Some(reply) = opt(a, "replyTo") else {
            continue;
        };
        let mut matches = checkpoint_deliveries(db, &p, &me, &a["replyTo"])?;
        let historical = if matches.is_empty() {
            accepted_answer(db, &p, &t, reply, None)?.map(|answer| answer["deliveryId"].clone())
        } else {
            None
        };
        let mut reason = json!({"replyTo":reply,"previousAttemptId":a["id"]});
        if matches.is_empty() && historical.is_none() {
            let Some(letter) = parked_order_handoff(db, &p, &me, &t, a)? else {
                continue;
            };
            reason["handoffDeliveryId"] = letter["deliveryId"].clone();
            matches.push(letter);
        }
        let aid = random_id(db)?;
        if historical.is_none()
            && !external_inbox::reserve_checkpoint(db, &p, &tid, &aid, &matches)?
        {
            continue;
        }
        // Continue the frozen assignment. Runtime receipts and vendor history belong
        // to the attempt that produced them, even when this resumes the same task.
        let mut next = json!({"previousAttemptId":a["id"],"id":aid,"status":"queued"});
        if let Some(delivery) = historical {
            next["acceptedReplyDeliveryId"] = delivery;
        }
        if let Some(delivery) = reason.get("handoffDeliveryId") {
            next["handoffDeliveryId"] = delivery.clone();
        }
        for field in [
            "workspaceSnapshot",
            "dutyReadOnly",
            "registration",
            "registrationRevision",
            "memberRevision",
            "sources",
            "roleDescription",
            "checkpoint",
            "replyTo",
            "supervisedRetryBy",
            "supervisedRetryOf",
            "userRetryOf",
            "revisionOf",
            "revisionDecisionId",
            "revisionNote",
            "retryTicket",
        ] {
            if let Some(value) = a.get(field) {
                next[field] = value.clone();
            }
        }
        db.execute(
            "INSERT INTO collab_attempts(project,task,id,status,data) VALUES(?,?,?,'queued',?)",
            params![p, tid, aid, next.to_string()],
        )?;
        work::set_status(db, &p, &t, next, "queued", &reason)?;
    }
    Ok(())
}

// A receipt acknowledges delivery, not an answer. Only a live sender parked on
// this exact question can block its coordinator from waiting on the same order.
pub(super) fn blocking_classic_question(
    db: &Connection,
    p: &str,
    owner: &str,
    order: &str,
) -> R<Option<String>> {
    Ok(db.query_row(
        "SELECT w.reply_to FROM collab_waits w
         JOIN collab_message_contents c ON c.project=w.project AND c.message=w.reply_to
         JOIN collab_events e ON e.project=c.project AND e.seq=c.owner_seq
         JOIN collab_deliveries d ON d.project=e.project AND d.seq=e.seq AND d.sender=w.member
         JOIN collab_tasks t ON t.project=e.project AND t.id=e.task
         JOIN collab_attempts a ON a.project=e.project AND a.task=e.task AND a.id=e.attempt
         WHERE w.project=?1 AND d.recipient=?2 AND d.ack=1 AND e.type='message.sent'
           AND e.payload->>'$.type'='question' AND a.status='running'
           AND t.data->>'$.classic.coordinatorId'=?2 AND t.data->>'$.classic.orderId'=?3
           AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=d.project AND x.delivery=d.id)
         ORDER BY e.seq LIMIT 1",
        params![p,owner,order], |r|r.get(0)).optional()?)
}

fn await_dependency(db: &Connection, p: &str, me: &Value, v: &Value) -> R<Value> {
    let member = member_id(me)?;
    let session = id(v, "sessionId")?;
    let run = id(v, "runId")?;
    let request = id(v, "requestId")?;
    let reply = id(v, "replyTo")?;
    validate_dependency(db, p, member, reply)?;
    let delivered = matching_reply(db, p, me, reply, None)?;
    if delivered.is_none() && me["plannerMandate"] == true {
        if let Some(question) = blocking_classic_question(db, p, member, reply)? {
            return fail(&format!("This order needs your answer. Use projectSend with type answer and replyTo {question}, or request the necessary user decision."));
        }
    }
    // Persist the operation identity once, then reevaluate readiness and visibility
    // on every retry. A cached "still waiting" receipt must not hide a later reply.
    repeat(db, p, member, v, || {
        if delivered.is_none() {
            db.execute(
                "INSERT INTO collab_waits VALUES(?,?,?,?,?,?)",
                params![p, member, session, run, request, reply],
            )?;
            append(
                db,
                p,
                "member.waiting",
                Some(member),
                None,
                None,
                &json!({"runId":run,"replyTo":reply,"requestId":request}),
            )?;
        }
        Ok(json!({"replyTo":reply}))
    })?;
    if let Some(mail) = delivered {
        let mut content = model_delivery(&mail);
        // projectWait is returned to an Achbit model. Its reply uses the native agent tool.
        if content["replyWith"]["type"] == "answer" {
            content["replyWith"] =
                json!({"action":"projectSend","to":[],"type":"answer","replyTo":mail["messageId"]});
        }
        return Ok(json!({"replyTo":reply,"ready":true,"delivery":content}));
    }
    Ok(json!({"replyTo":reply,"ready":false}))
}
// A retry ticket survives a parked driver's new process attempt. A logical
// task ID follows only the task's latest attempt; historical deliveries remain
// visible through the unfiltered mailbox and events history.
fn latest_for_task(db: &Connection, p: &str, key: &str) -> R<Option<String>> {
    Ok(db
        .query_row(
            "SELECT id FROM collab_attempts WHERE project=? AND task=? ORDER BY rowid DESC LIMIT 1",
            params![p, key],
            |row| row.get(0),
        )
        .optional()?)
}

fn matches_reply(payload: &Value, reply: &str, current: Option<&str>) -> bool {
    let reference = &payload["resultRef"];
    if let Some(a) = current {
        if payload["type"] == "task.result" && reference.is_object() {
            return reference["taskId"] == reply && reference["attemptId"] == a;
        }
    }
    payload["replyTo"] == reply
        || (payload["type"] == "task.result" && reference["attemptId"] == reply)
}
fn validate_dependency(db: &Connection, p: &str, m: &str, reply: &str) -> R<()> {
    let waitable: Option<bool> = db.query_row(
        "SELECT 1 FROM collab_tasks WHERE project=?1 AND id=?2 AND json_extract(data,'$.requestedBy')=?3
             UNION ALL SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
                 WHERE a.project=?1 AND (a.id=?2 OR a.task=?2) AND (json_extract(a.data,'$.supervisedRetryBy')=?3
                 OR json_extract(t.data,'$.requestedBy')=?3 OR json_extract(a.data,'$.review.ownerId')=?3)
             UNION ALL SELECT payload->>'$.deliveryMode' IS NOT 'notify' FROM collab_events
             WHERE project=?1 AND member=?3 AND type='message.sent' AND json_extract(payload,'$.messageId')=?2
             LIMIT 1",params![p,reply,m],|r|r.get(0)).optional()?;
    if waitable == Some(false) {
        return fail("A notification does not request a reply.");
    }
    if waitable.is_none() {
        let attached: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_message_contents c JOIN collab_events e
             ON e.project=c.project AND e.seq=c.owner_seq
             WHERE c.project=? AND c.message=? AND e.member=? AND e.type='classic.material')",
            params![p, reply, m],
            |r| r.get(0),
        )?;
        if attached {
            return fail("Review evidence is already attached. No reply is expected. Submit the work in your final response.");
        }
        return fail("The dependency must name this member's outgoing message or delegated task");
    }
    Ok(())
}
pub(super) fn matching_reply(
    db: &Connection,
    p: &str,
    me: &Value,
    reply: &str,
    delivery: Option<&str>,
) -> R<Option<Value>> {
    let mut query=db.prepare("SELECT d.id,d.seq,d.sender,e.payload,e.task,e.attempt FROM collab_deliveries d
        JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        WHERE d.project=?1 AND d.recipient=?2 AND (json_extract(e.payload,'$.replyTo')=?3 OR json_extract(e.payload,'$.resultRef.taskId')=?3
          OR (json_extract(e.payload,'$.type')='task.result' AND e.attempt=?3)) AND (?4 IS NULL OR d.id=?4)
        AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=d.project AND x.delivery=d.id)
        ORDER BY d.seq DESC")?;
    let current = latest_for_task(db, p, reply)?;
    let mut rows = query.query(params![p, member_id(me)?, reply, delivery])?;
    while let Some(row) = rows.next()? {
        let sender: String = row.get(2)?;
        let mut payload = delivery_payload(db, p, row)?;
        if !matches_reply(&payload, reply, current.as_deref())
            || !visible(
                db,
                p,
                &sender,
                me,
                req(&payload, "type")?,
                &row.get::<_, String>(0)?,
            )?
        {
            continue;
        }
        payload["deliveryId"] = json!(row.get::<_, String>(0)?);
        payload["sequence"] = json!(team_bus::delivery_seq(db, p, row.get::<_, i64>(1)?)?);
        payload["to"] = me["id"].clone();
        payload.as_object_mut().unwrap().remove("consultAttempts");
        return Ok(Some(payload));
    }
    Ok(None)
}
/// The inbox acknowledged these letters in the old Session, but no model turn read them.
pub(super) fn unconsumed_recovery_inputs(
    db: &Connection,
    p: &str,
    me: &Value,
    session: &str,
    run: &str,
    reply: &str,
) -> R<Vec<Value>> {
    let mut st = db.prepare(
        "SELECT d.id,d.seq,d.sender,e.payload,e.task,e.attempt,coalesce(j.payload_json->>'$.senderAwaitingReply',0),
                j.payload_json->>'$.reviewStatus' AS review_status
         FROM journal.session_events j
         JOIN collab_deliveries d ON d.project=?1 AND d.recipient=?2 AND d.ack=1
           AND d.id=j.payload_json->>'$.deliveryId'
         JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
           AND e.payload->>'$.messageId'=j.payload_json->>'$.messageId'
         WHERE j.session_id=?3 AND j.run_id=?4 AND j.event_type='agent.message.received'
           AND e.payload->>'$.type'!='ready' AND e.payload->>'$.deliveryMode' IS NOT 'notify'
           AND (j.payload_json->>'$.senderAwaitingReply'=1 OR e.payload->>'$.type' NOT IN ('answer','task.result','note','update'))
           AND j.sequence>(SELECT w.payload_json->>'$.result.wait.afterSequence'
               FROM journal.session_events w WHERE w.session_id=?3 AND w.run_id=?4
               AND w.event_type='agent.control.completed'
               AND ((w.payload_json->>'$.operation.action'='projectWait' AND w.payload_json->>'$.operation.replyTo'=?5)
                 OR (w.payload_json->>'$.result.managedDependency'=1 AND w.payload_json->>'$.result.replyTo'=?5))
               ORDER BY w.sequence DESC LIMIT 1)
           AND NOT EXISTS(SELECT 1 FROM journal.session_events c WHERE c.session_id=?3 AND c.run_id=?4
               AND c.event_type='context.composed' AND c.payload_json->>'$.purpose'='agent'
               AND coalesce(c.payload_json->>'$.modelView.throughSequence',c.sequence)>=j.sequence)
           AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=d.project AND x.delivery=d.id)
         ORDER BY j.sequence",
    )?;
    let mut rows = st.query(params![p, member_id(me)?, session, run, reply])?;
    let mut inputs = Vec::new();
    while let Some(row) = rows.next()? {
        let delivery: String = row.get(0)?;
        let sender: String = row.get(2)?;
        let mut message = delivery_payload(db, p, row)?;
        if visible(db, p, &sender, me, req(&message, "type")?, &delivery)? {
            message["deliveryId"] = json!(delivery);
            if row.get::<_, bool>(6)? {
                message["replyWith"] = json!({"replyTo":message["messageId"]});
            }
            attach_review(row, &mut message)?;
            inputs.push(model_delivery(&message));
        }
    }
    Ok(inputs)
}

// Keep call-specific receipts for journal recovery; the project view counts each dependency once.
pub(super) fn waiting(db: &Connection, p: &str) -> R<Vec<Value>> {
    json_rows(
        db,
        "SELECT json_object('memberId',member,'runId',run,'replyTo',reply_to,'requestId',request)
        FROM collab_waits WHERE rowid IN (
            SELECT min(rowid) FROM collab_waits WHERE project=? GROUP BY member,run,reply_to
        ) ORDER BY rowid",
        [p],
    )
}
pub(super) fn resolve_waits(db: &Connection, p: &str) -> R<()> {
    let journal = source::has_journal(db)?;
    for dep in waiting(db, p)? {
        let m = id(&dep, "memberId")?;
        let run = id(&dep, "runId")?;
        let reply = id(&dep, "replyTo")?;
        let member = enabled_member(db, p, m);
        let reason = if let Ok(actor) = member {
            if matching_reply(db,p,&actor,reply,None)?.is_some(){Some("reply_received")}
            else if journal && db.query_row("SELECT EXISTS(SELECT 1 FROM journal.session_events WHERE session_id=? AND run_id=? AND event_type='run.settled')",params![opt(&actor,"sessionId"),run],|r|r.get::<_,bool>(0))?{Some("run_settled")}else{None}
        } else {
            Some("mandate_revoked")
        };
        if let Some(reason) = reason {
            db.execute(
                "DELETE FROM collab_waits WHERE project=? AND member=? AND run=? AND reply_to=?",
                params![p, m, run, reply],
            )?;
            append(
                db,
                p,
                "member.resumed",
                Some(m),
                None,
                None,
                &json!({"runId":run,"replyTo":reply,"reason":reason}),
            )?;
        }
    }
    Ok(())
}

pub(crate) fn model_message(mail: &Value) -> Value {
    let mut message = serde_json::json!({"type":mail["type"],"text":mail["text"]});
    for field in [
        "replyTo",
        "resultRef",
        "outcome",
        "replyMessageId",
        "deliveryMode",
        "reviewStatus",
    ] {
        if let Some(value) = mail.get(field) {
            message[field] = value.clone();
        }
    }
    let legacy_question = mail["type"].is_null()
        && mail["replyWith"]["type"] == "answer"
        && mail["messageId"].is_string()
        && mail["replyWith"]["replyTo"] == mail["messageId"];
    if mail["type"] == "question" || legacy_question {
        message["type"] = serde_json::json!("question");
        message["replyWith"] = serde_json::json!({"action":"message.send","type":"answer","replyTo":mail["messageId"]});
    } else if opt(mail, "messageId").is_some_and(|id| {
        mail["type"] == "handoff" || opt(&mail["replyWith"], "replyTo") == Some(id)
    }) {
        message["replyWith"] = serde_json::json!({"replyTo":mail["messageId"]});
    }
    message
}

/// The IDs are business handles for explicit mailbox operations.
pub(crate) fn model_delivery(mail: &Value) -> Value {
    let mut content = model_message(mail);
    for key in ["deliveryId", "messageId"] {
        if let Some(value) = mail.get(key) {
            content[key] = value.clone();
        }
    }
    content
}
