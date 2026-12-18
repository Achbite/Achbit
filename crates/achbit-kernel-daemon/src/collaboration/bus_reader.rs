//! The bus indexes conversation facts. Reading its projection or a business
//! record never acknowledges mail, runs a rule or creates a model turn.
use super::*;
use rusqlite::{params_from_iter, types::Value as SqlValue};

pub(super) fn short(s: &str) -> String {
    let mut chars = s.chars();
    let mut text: String = chars.by_ref().take(160).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}

pub(super) fn audit_payload(kind: &str, payload: &Value) -> Value {
    let mut stored = payload.clone();
    match kind {
        "vendor.input.requested" | "vendor.input.answered" => {
            stored.as_object_mut().unwrap().remove("text");
        }
        "message.sent" | "classic.material" if stored["type"] != "task.result" => {
            stored.as_object_mut().unwrap().remove("text");
        }
        "message.sent" if stored.get("replyMessageId").is_none() => {
            // Keep the exact delivery context in its producer's attempt. Rehydrate it on consumption.
            stored.as_object_mut().unwrap().remove("text");
        }
        "message.review.submitted" => {
            if let Some(msg) = stored["message"].as_object_mut() {
                msg.remove("text");
            }
        }
        "attempt.succeeded" | "attempt.failed" | "attempt.cancelled" => {
            if let Some(obj) = stored.as_object_mut() {
                obj.remove("result");
            }
        }
        _ => {}
    }
    stored
}

pub(super) fn store_message(
    db: &Connection,
    p: &str,
    seq: i64,
    kind: &str,
    payload: &Value,
) -> R<()> {
    let message = match kind {
        "message.sent" | "classic.material" if payload["type"] != "task.result" => payload,
        "message.review.submitted" => &payload["message"],
        _ => return Ok(()),
    };
    db.execute(
        "INSERT INTO collab_message_contents(project,message,owner_seq,text) VALUES(?,?,?,?)
        ON CONFLICT(project,message) DO NOTHING",
        params![p, id(message, "messageId")?, seq, req(message, "text")?],
    )?;
    Ok(())
}

pub(super) fn hydrate_message(db: &Connection, p: &str, payload: &mut Value) -> R<()> {
    if payload["text"].is_string() {
        return Ok(());
    }
    let text: Option<String> = if payload["type"] == "task.result" {
        db.query_row("SELECT json_extract(data,'$.result') FROM collab_attempts WHERE project=? AND task=? AND id=?",
            params![p,opt(&payload["resultRef"],"taskId"),opt(&payload["resultRef"],"attemptId")],|r|r.get(0)).optional()?.flatten()
    } else {
        db.query_row(
            "SELECT text FROM collab_message_contents WHERE project=? AND message=?",
            params![p, id(payload, "messageId")?],
            |r| r.get(0),
        )
        .optional()?
    };
    if let Some(text) = text {
        payload["text"] = json!(text);
    }
    Ok(())
}

pub(super) fn projection(mut event: Value, kind: &str, raw: &Value) -> Value {
    let message = if kind == "message.review.submitted" {
        &raw["message"]
    } else {
        raw
    };
    let category = if event.get("stateSubject").is_some() {
        "state"
    } else {
        "communication"
    };
    event["category"] = json!(category);
    event["observedBy"] = json!("@host");
    if kind.starts_with("member.") && opt(raw, "actorId").is_some() {
        event["actorId"] = raw["actorId"].clone();
    }
    let summary = if kind == "classic.material" {
        None
    } else if message["type"] == "task.result" {
        opt(message, "outcome")
    } else {
        opt(message, "text")
            .or_else(|| opt(message, "title"))
            .or_else(|| opt(message, "reason"))
            .or_else(|| opt(message, "note"))
    };
    event["summary"] = json!(short(summary.unwrap_or(kind)));
    let mut compact = json!({});
    for key in [
        "messageId",
        "deliveryId",
        "deliveryMode",
        "replyTo",
        "replyMessageId",
        "tags",
        "authority",
        "resultRef",
        "sourceId",
        "sourceSessionId",
        "planId",
        "runId",
        "requestId",
        "interactionId",
        "operationId",
        "approvalId",
        "actorId",
        "decisionId",
        "orderId",
        "stage",
        "sourceMemberId",
        "fromTaskId",
        "fromAttemptId",
        "workerId",
        "decidedBy",
        "requestedBy",
        "triageTaskId",
        "coordinatorId",
        "escalationMessageId",
        "escalationDeliveryId",
        "reviewerId",
        "ownerId",
        "outcome",
        "status",
        "previousAttemptId",
        "type",
        "to",
        "from",
        "dispatch",
        "backfilled",
        "sourceSequence",
        "sourceAuditSequence",
        "occurredAt",
        "revision",
        "dependsOn",
        "orderIds",
        "targetId",
        "opinionTaskId",
        "wakeTaskId",
        "affectedAttempts",
    ] {
        if let Some(value) = message.get(key) {
            compact[key] = value.clone();
        }
    }
    if let Some(source) = message.get("source") {
        if source.is_object() {
            let mut ids = json!({});
            for k in [
                "messageId",
                "sessionId",
                "runId",
                "taskId",
                "attemptId",
                "decisionId",
                "requestedBy",
            ] {
                if let Some(v) = opt(source, k) {
                    ids[k] = json!(v);
                }
            }
            compact["source"] = ids;
        } else if source.is_string() {
            compact["source"] = source.clone();
        }
    }
    for key in ["messageId", "deliveryId", "replyTo", "tags"] {
        if let Some(value) = compact.get(key) {
            event[key] = value.clone();
        }
    }
    if category == "state" {
        if let Some(reason) = opt(raw, "reason") {
            compact["reason"] = json!(short(reason));
        }
    }
    event["payload"] = compact;
    event
}

pub(super) fn attach_cause(db: &Connection, p: &str, payload: &Value, entry: &mut Value) -> R<()> {
    if let Some(delivery) = opt(payload, "deliveryId") {
        if let Some(cause)=read_json(db,"SELECT e.payload FROM collab_deliveries d JOIN collab_events e ON d.project=e.project AND d.seq=e.seq WHERE d.project=? AND d.id=?",params![p,delivery])? {
            for key in ["messageId","replyTo","tags","deliveryMode"] {
                if let Some(value)=cause.get(key){entry[key]=value.clone();entry["payload"][key]=value.clone();}
            }
            if let Some(ty)=opt(&cause,"type"){entry["payload"]["originalMessageType"]=json!(ty);}
        }
    }
    Ok(())
}

pub(super) fn index(
    db: &Connection,
    p: &str,
    s: &str,
    seq: i64,
    member: Option<&str>,
    task: Option<&str>,
    attempt: Option<&str>,
    e: &Value,
) -> R<()> {
    let mut st = db.prepare(
        "INSERT OR IGNORE INTO collab_bus_keys(project,session,kind,value,seq) VALUES(?,?,?,?,?)",
    )?;
    let mut put = |kind: &str, v: &str| -> R<()> {
        st.execute(params![p, s, kind, v, seq])?;
        Ok(())
    };
    for key in ["category", "messageType", "messageId"] {
        if let Some(v) = opt(e, key) {
            put(key, v)?;
        }
    }
    if let Some(task) = task {
        let order: Option<String> = db
            .query_row(
                "SELECT data->>'$.classic.orderId' FROM collab_tasks WHERE project=? AND id=?",
                params![p, task],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if let Some(order) = order {
            put("object", &order)?;
        }
    }
    for v in [member, task, attempt, opt(e, "senderId")]
        .into_iter()
        .flatten()
    {
        put("object", v)?;
    }
    for key in [
        "messageId",
        "deliveryId",
        "replyTo",
        "replyMessageId",
        "sourceId",
        "sourceSessionId",
        "planId",
        "runId",
        "requestId",
        "operationId",
        "approvalId",
        "actorId",
        "decisionId",
        "ownerId",
        "orderId",
        "sourceMemberId",
        "fromTaskId",
        "fromAttemptId",
        "workerId",
        "decidedBy",
        "requestedBy",
        "triageTaskId",
        "coordinatorId",
        "escalationMessageId",
        "escalationDeliveryId",
        "reviewerId",
        "previousAttemptId",
    ] {
        if let Some(v) = opt(&e["payload"], key) {
            put("object", v)?;
        }
    }
    for field in [
        "targetId",
        "opinionTaskId",
        "wakeTaskId",
        "originalMessageType",
    ] {
        if let Some(v) = opt(&e["payload"], field) {
            if field == "originalMessageType" {
                put("messageType", v)?;
            } else {
                put("object", v)?;
            }
        }
    }
    if let Some(source) = e["payload"]["source"].as_object() {
        for id in source.values().filter_map(Value::as_str) {
            put("object", id)?;
        }
    }
    for field in ["dependsOn", "affectedAttempts", "orderIds"] {
        if let Some(ids) = e["payload"][field].as_array() {
            for v in ids.iter().filter_map(Value::as_str) {
                put("object", v)?;
            }
        }
    }
    for (k, field) in [("object", "recipientIds"), ("tag", "tags")] {
        if let Some(values) = e[field].as_array() {
            for v in values.iter().filter_map(Value::as_str) {
                put(k, v)?;
            }
        }
    }
    Ok(())
}

fn event(r: &rusqlite::Row<'_>, session: &str) -> R<Value> {
    let mut e: Value = serde_json::from_str(&r.get::<_, String>(5)?)?;
    e["sequence"] = json!(r.get::<_, i64>(0)?);
    e["eventRef"] = json!(format!("event:{}", r.get::<_, i64>(7)?));
    e["scopeSessionId"] = json!(session);
    e["type"] = json!(r.get::<_, String>(1)?);
    e["createdAt"] = json!(r.get::<_, String>(6)?);
    for (k, i) in [("memberId", 2), ("taskId", 3), ("attemptId", 4)] {
        if let Some(v) = r.get::<_, Option<String>>(i)? {
            e[k] = json!(v);
        }
    }
    Ok(e)
}

const SELECT: &str =
    "SELECT seq,type,member,task,attempt,payload,at,audit_seq FROM collab_session_bus b";
fn event_ref(s: &str) -> Option<i64> {
    let id = s.strip_prefix("event:")?.parse::<i64>().ok()?;
    (id > 0 && s == format!("event:{id}")).then_some(id)
}
fn number(v: &Value, k: &str) -> R<Option<i64>> {
    v.get(k)
        .filter(|x| !x.is_null())
        .map(|x| x.as_i64().ok_or_else(|| Failure(format!("Invalid {k}"))))
        .transpose()
}

/// SQLite's built-in lower() folds only ASCII. Fold literal user terms once per
/// scoped query and inspect individual business fields without materializing a second transcript.
fn search_terms(db: &Connection, command: &Value) -> R<bool> {
    let Some(value) = command.get("terms") else {
        return Ok(false);
    };
    let entries = value
        .as_array()
        .ok_or_else(|| Failure("Invalid terms".into()))?;
    let mut terms = std::collections::BTreeSet::new();
    for entry in entries {
        let text = entry
            .as_str()
            .ok_or_else(|| Failure("Invalid terms".into()))?;
        terms.extend(text.split_whitespace().map(str::to_lowercase));
    }
    if terms.is_empty() {
        return Ok(false);
    }
    db.create_scalar_function(
        "achbit_bus_matches",
        -1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        move |row| {
            for index in 0..row.len() {
                if let rusqlite::types::ValueRef::Text(bytes) = row.get_raw(index) {
                    let text = String::from_utf8_lossy(bytes).to_lowercase();
                    if terms.iter().any(|term| text.contains(term)) {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        },
    )?;
    Ok(true)
}

pub(super) fn query(db: &Connection, p: &str, s: &str, v: &Value) -> R<Value> {
    let after = number(v, "afterSequence")?.unwrap_or(0);
    let before = number(v, "beforeSequence")?;
    let limit = number(v, "limit")?.unwrap_or(100);
    if after < 0 || before.is_some_and(|n| n <= 0) || !(1..=256).contains(&limit) {
        return fail("Invalid conversation bus cursor or limit");
    }
    let mut predicate = "b.project=?1 AND b.session=?2".to_owned();
    let mut args: Vec<SqlValue> = vec![p.to_owned().into(), s.to_owned().into()];
    for (field, kind) in [
        ("category", "category"),
        ("objectId", "object"),
        ("messageType", "messageType"),
        ("tag", "tag"),
    ] {
        if let Some(value) = v.get(field) {
            let val = value
                .as_str()
                .filter(|x| !x.is_empty())
                .ok_or_else(|| Failure(format!("Invalid {field}")))?;
            if field == "category" && !matches!(val, "communication" | "state") {
                return fail("Invalid conversation bus category");
            }
            args.push(val.to_owned().into());
            let n = args.len();
            predicate.push_str(&format!(" AND (b.seq IN (SELECT seq FROM collab_bus_keys WHERE project=?1 AND session=?2 AND kind='{kind}' AND value=?{n})"));
            if field == "objectId" {
                if let Some(audit) = event_ref(val) {
                    predicate.push_str(&format!(" OR b.audit_seq={audit}"));
                }
            }
            if field == "objectId" {
                predicate.push_str(&format!(" OR b.audit_seq=(SELECT seq FROM collab_deliveries WHERE project=?1 AND id=?{n})"));
            }
            predicate.push(')');
        }
    }
    let terms_applied = search_terms(db, v)?;
    if terms_applied {
        predicate.push_str(include_str!("bus_terms.sql"));
    }
    let first_arg = args.len() + 1;
    let ordering = if before.is_some() { "DESC" } else { "ASC" };
    let select=format!("{SELECT} WHERE {predicate} AND b.seq>?{first_arg} AND b.seq<{upper} ORDER BY b.seq {ordering} LIMIT {limit}",upper=before.map(|n|n.to_string()).unwrap_or_else(||"9223372036854775807".to_owned()));
    args.push(after.into());
    let mut q = db.prepare(&select)?;
    let mut rows = q.query(params_from_iter(args.iter()))?;
    let mut events = Vec::new();
    while let Some(row) = rows.next()? {
        events.push(event(row, s)?);
    }
    if before.is_some() {
        events.reverse();
    }
    let through = events
        .last()
        .and_then(|e| e["sequence"].as_i64())
        .unwrap_or(after);
    let first = events
        .first()
        .and_then(|e| e["sequence"].as_i64())
        .or(before)
        .unwrap_or(after);
    *args.last_mut().unwrap() = first.into();
    let earlier=db.query_row(&format!("SELECT EXISTS(SELECT 1 FROM collab_session_bus b WHERE {predicate} AND b.seq<?{first_arg})"),params_from_iter(args.iter()),|r|r.get::<_,bool>(0))?;
    let mut result = json!({"events":events,"throughSequence":through,"hasEarlierEvents":earlier});
    if terms_applied {
        result["termsApplied"] = json!(true);
    }
    Ok(result)
}

fn receipts(db: &Connection, p: &str, seq: i64) -> R<Vec<Value>> {
    json_rows(db,"SELECT json_patch(json_object('deliveryId',d.id,'recipientId',d.recipient,'state',
        CASE WHEN w.reason IS NOT NULL THEN 'withdrawn' WHEN d.ack=1 THEN 'accepted'
        WHEN i.state='scheduled' AND (SELECT e.type FROM collab_events e WHERE e.project=d.project AND
          json_extract(e.payload,'$.deliveryId')=d.id AND e.type IN ('message.external.offered','message.external.accepted','message.external.deferred','message.external.uncertain')
          ORDER BY e.seq DESC LIMIT 1)='message.external.deferred' THEN 'deferred' ELSE coalesce(i.state,'pending') END),
        CASE WHEN w.reason IS NULL THEN '{}' ELSE json_object('reason',w.reason) END)
        FROM collab_deliveries d LEFT JOIN collab_withdrawals w ON w.project=d.project AND w.delivery=d.id
        LEFT JOIN collab_external_inputs i ON i.project=d.project AND i.delivery=d.id WHERE d.project=? AND d.seq=? ORDER BY d.rowid",
        params![p,seq])
}

pub(super) fn detail(db: &Connection, p: &str, s: &str, v: &Value) -> R<Value> {
    let requested = number(v, "sequence")?;
    let seq=match (requested,v.get("messageId"),v.get("eventRef")) {
        (None,None,Some(ref_value))=>{
            let audit=ref_value.as_str().and_then(event_ref).ok_or_else(||Failure("Invalid conversation eventRef".into()))?;
            db.query_row("SELECT seq FROM collab_session_bus WHERE project=? AND session=? AND audit_seq=?",params![p,s,audit],|r|r.get(0)).optional()?.ok_or_else(||Failure("Unknown conversation bus event".into()))?
        }
        (Some(n),None,None) if n>0=>n,
        (None,Some(_),None)=>db.query_row("SELECT b.seq FROM collab_bus_keys k JOIN collab_session_bus b USING(project,session,seq)
            WHERE k.project=? AND k.session=? AND k.kind='messageId' AND k.value=? AND b.type IN ('message.sent','message.review.submitted')
            ORDER BY (b.type='message.sent') DESC,b.seq LIMIT 1",params![p,s,id(v,"messageId")?],|r|r.get(0)).optional()?.ok_or_else(||Failure("Unknown conversation bus message".into()))?,
        _=>return fail("Specify one conversation bus sequence, messageId or eventRef"),
    };
    let mut q = db.prepare(&format!(
        "{SELECT} WHERE b.project=? AND b.session=? AND b.seq=?"
    ))?;
    let mut rows = q.query(params![p, s, seq])?;
    let r = rows
        .next()?
        .ok_or_else(|| Failure("Unknown conversation bus event".into()))?;
    let e = event(r, s)?;
    let audit: i64 = r.get(7)?;
    let mut payload = read_json(
        db,
        "SELECT payload FROM collab_events WHERE project=? AND seq=?",
        params![p, audit],
    )?
    .ok_or_else(|| Failure("Conversation bus source missing".into()))?;
    if e["payload"]["backfilled"] == true {
        for key in [
            "deliveryId",
            "dispatch",
            "decisionId",
            "tags",
            "previousAttemptId",
            "planId",
            "revision",
            "backfilled",
            "sourceAuditSequence",
        ] {
            if let Some(v) = e["payload"].get(key) {
                payload[key] = v.clone();
            }
        }
    }
    if let Some(key) = opt(&payload, "interactionId") {
        if let Some(field) = match e["type"].as_str() {
            Some("vendor.input.requested") => Some("prompt"),
            Some("vendor.input.answered") => Some("response"),
            _ => None,
        } {
            if let Some(card) = read_json(
                db,
                "SELECT data FROM collab_vendor_inputs WHERE project=? AND attempt=? AND id=?",
                params![p, opt(&e, "attemptId"), key],
            )? {
                payload["text"] = card[field].clone();
            }
        }
    }
    let mut receipt_seq = audit;
    if let Some(delivery) = opt(&payload, "deliveryId") {
        let original:Option<i64>=db.query_row("SELECT d.seq FROM collab_deliveries d JOIN collab_session_bus b ON b.project=d.project AND b.audit_seq=d.seq
            WHERE d.project=? AND b.session=? AND d.id=?",params![p,s,delivery],|r|r.get(0)).optional()?;
        if let Some(seq) = original {
            receipt_seq = seq;
        }
    }
    if (e["type"] == "message.sent" || e["type"] == "classic.material")
        && payload["type"] != "task.result"
    {
        hydrate_message(db, p, &mut payload)?;
    }
    if e["type"] == "message.review.submitted" {
        hydrate_message(db, p, &mut payload["message"])?;
    }
    let mut deliveries = receipts(db, p, receipt_seq)?;
    if e["type"] == "task.created" || e["messageType"] == "task.reassigned" {
        if let (Some(task), Some(attempt)) = (opt(&e, "taskId"), opt(&e, "attemptId")) {
            if let Some(title) = db
                .query_row(
                    "SELECT data->>'$.title' FROM collab_tasks WHERE project=? AND id=?",
                    params![p, task],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                payload["text"] = json!(title);
            }
            if let Some(receipt)=read_json(db,"SELECT json_object('deliveryId',delivery,'recipientId',recipient,'state',state,'boundary','taskClaim') FROM collab_assignments WHERE project=? AND attempt=?",params![p,attempt])?{
                deliveries.push(receipt);
            }else{payload["receiptUnavailable"]=json!("historical_claim_not_recorded");
            }
        }
    }
    let mut out = json!({"event":e,"payload":payload,"deliveries":deliveries});
    if matches!(
        opt(&e, "type"),
        Some("attempt.failed" | "attempt.cancelled" | "attempt.succeeded")
    ) || payload["type"] == "task.result"
    {
        if let (Some(task), Some(attempt)) = (opt(&e, "taskId"), opt(&e, "attemptId")) {
            if let Some(result)=read_json(db,"SELECT json_object('taskId',task,'attemptId',id,'text',data->>'$.result') FROM collab_attempts WHERE project=? AND task=? AND id=? AND json_type(data,'$.result')='text'",params![p,task,attempt])?{out["result"]=result;}
        }
    }
    Ok(out)
}
