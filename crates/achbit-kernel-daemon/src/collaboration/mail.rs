use super::*;

pub(super) fn visible(
    db: &Connection,
    p: &str,
    sender: &str,
    to: &Value,
    kind: &str,
    delivery: &str,
) -> R<bool> {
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
pub(super) fn add_reply_address(message: &mut Value) {
    if message["type"] == "question" {
        if let (Some(sender), Some(message_id)) = (opt(message, "from"), opt(message, "messageId"))
        {
            message["replyWith"] =
                json!({"action":"message.send","to":[sender],"type":"answer","replyTo":message_id});
        }
    }
}

pub(super) fn inbox(db: &Connection, p: &str, me: &Value, v: &Value) -> R<Value> {
    Ok(
        json!({"deliveries":inbox_page(db,p,me,v,false)?,"throughSequence":team_bus::head_for_member(db,p,me)?}),
    )
}

fn inbox_page(db: &Connection, p: &str, me: &Value, v: &Value, checkpoint: bool) -> R<Vec<Value>> {
    let mut st=db.prepare("SELECT d.id,d.seq,d.sender,e.payload,e.task,e.attempt,json_extract(sender.data,'$.name')
        FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        JOIN collab_members sender ON sender.project=d.project AND sender.id=d.sender WHERE d.project=? AND d.recipient=? AND d.ack=0
        AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=d.project AND x.delivery=d.id)
        AND NOT EXISTS(SELECT 1 FROM collab_external_inputs i WHERE i.project=d.project AND i.delivery=d.id AND (i.state='offered' OR (?3 AND i.state!='scheduled')))
        ORDER BY d.seq")?;
    let recipient = member_id(me)?;
    let mut rows = st.query(params![p, recipient, checkpoint])?;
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
        payload["to"] = json!(recipient);
        payload["fromName"] = json!(row.get::<_, String>(6)?);
        payload.as_object_mut().unwrap().remove("consultAttempts");
        add_reply_address(&mut payload);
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

pub(super) fn subscribed_to(member: &Value, kind: &str, tags: &[String]) -> R<bool> {
    Ok(strings(member, "subscriptions")?
        .iter()
        .any(|key| key == kind || tags.contains(key)))
}

fn send(db: &Connection, p: &str, me: &Value, v: &Value, attempt: Option<&str>) -> R<Value> {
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
    if let Some(to) = v.get("to") {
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
    check_reply(db, p, sender, opt(v, "replyTo"))?;
    let message = random_id(db)?;
    let mut payload = json!({"messageId":message,"from":sender,"to":targets,"type":kind,"text":req(v,"text")?,"tags":tags});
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
    let (sender, ack, kind): (String, bool, String) = db
        .query_row(
            "SELECT d.sender,d.ack,json_extract(e.payload,'$.type')
        FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        WHERE d.project=?1 AND d.id=?2 AND d.recipient=?3
        AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x WHERE x.project=?1 AND x.delivery=?2)",
            params![p, delivery, who],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| Failure("Unknown delivery".into()))?;
    if !ack {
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
    let active: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_attempts a
         JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         JOIN collab_members m ON m.project=t.project AND m.id=t.member
         WHERE a.project=? AND a.id=? AND t.member=? AND a.status='running' AND t.status='running'
         AND json_extract(a.data,'$.registration.id')=json_extract(m.data,'$.registrationId')
         AND coalesce(json_extract(t.data,'$.cancelRequested'),0)=0)",
        params![p, attempt, m],
        |row| row.get(0),
    )?;
    if !active {
        return fail("No active mandate for this attempt");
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
        "message.recv" => command(db, p, m, "message.recv", command_body),
        _ => fail("External attempt does not have this operation"),
    }
}

// A parked external CLI releases its process slot. The prompt is reconstructed
// from an explicit checkpoint and a fresh, permission-checked mailbox read.
fn park(db: &Connection, p: &str, m: &str, attempt: &str, me: &Value, v: &Value) -> R<Value> {
    let reply = id(v, "replyTo")?;
    let checkpoint = req(v, "checkpoint")?;
    validate_dependency(db, p, m, reply)?;
    let mut out = inbox(db, p, me, v)?;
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
    inbox_page(db, p, member, &json!({"replyTo":reply}), true)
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
        let matches = checkpoint_deliveries(db, &p, &me, &a["replyTo"])?;
        let historical = if matches.is_empty() {
            let Some(answer) = accepted_answer(db, &p, &t, reply, None)? else {
                continue;
            };
            Some(answer["deliveryId"].clone())
        } else {
            None
        };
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
        work::set_status(
            db,
            &p,
            &t,
            next,
            "queued",
            &json!({"replyTo":a["replyTo"],"previousAttemptId":a["id"]}),
        )?;
    }
    Ok(())
}

fn await_dependency(db: &Connection, p: &str, me: &Value, v: &Value) -> R<Value> {
    let member = member_id(me)?;
    let session = id(v, "sessionId")?;
    let run = id(v, "runId")?;
    let request = id(v, "requestId")?;
    let reply = id(v, "replyTo")?;
    validate_dependency(db, p, member, reply)?;
    let delivered = matching_reply(db, p, me, reply, None)?;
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
        return Ok(json!({"replyTo":reply,"ready":true,"delivery":mail}));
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
    let exists:bool=db.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM collab_tasks WHERE project=?1 AND id=?2 AND json_extract(data,'$.requestedBy')=?3
             UNION ALL SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
                 WHERE a.project=?1 AND (a.id=?2 OR a.task=?2) AND (json_extract(a.data,'$.supervisedRetryBy')=?3
                 OR json_extract(t.data,'$.requestedBy')=?3 OR json_extract(a.data,'$.review.ownerId')=?3)
             UNION ALL SELECT 1 FROM collab_events
             WHERE project=?1 AND member=?3 AND type='message.sent' AND json_extract(payload,'$.messageId')=?2
         )",params![p,reply,m],|r|r.get(0))?;
    if !exists {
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
