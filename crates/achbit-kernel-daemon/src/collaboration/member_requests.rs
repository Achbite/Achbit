//! Passive slices of the selected native run's existing journal. A visible
//! request, then one of its selected input contributions, authorizes each read.
use super::*;
const REQUESTS: &str = include_str!("member_requests.sql");
const PAGE: i64 = 40;

fn nonnegative(v: &Value, key: &str) -> R<i64> {
    match v.get(key) {
        None => Ok(0),
        Some(n) => n
            .as_i64()
            .filter(|&n| (0..=9_007_199_254_740_991).contains(&n))
            .ok_or_else(|| Failure(format!("Invalid {key}"))),
    }
}
pub(super) fn read(db: &Connection, p: &str, v: &Value) -> R<Value> {
    let (scope, member, task, attempt) = (
        id(v, "scopeSessionId")?,
        id(v, "memberId")?,
        id(v, "taskId")?,
        id(v, "attemptId")?,
    );
    if !work::scoped_task_ids(db, p, scope)?.contains(task) {
        return fail("Request is outside this conversation");
    }
    let a=read_json(db,"SELECT a.data FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
            WHERE a.project=? AND a.task=? AND a.id=? AND t.member=?",params![p,task,attempt,member])?
            .ok_or_else(||Failure("Unknown attempt for this member task".into()))?;
    if a["registration"]["kind"] != "native" {
        return fail("This executor owns its provider request history");
    }
    let (s, r) = (id(&a, "sessionId")?, id(&a, "runId")?);
    verify_session(db, p, s)?;
    let mut out = json!({"projectId":p,"scopeSessionId":scope,"memberId":member,"taskId":task,"attemptId":attempt,"sessionId":s,"runId":r});
    let list = v["action"] == "attempt.requests.list";
    if !source::has_journal(db)? {
        return fail("Member request journal unavailable");
    }
    let bound = if v.get("beforeSequence").is_some() {
        nonnegative(v, "beforeSequence")?
    } else {
        i64::MAX
    };
    let requested = if list {
        None
    } else {
        Some(id(v, "providerRequestId")?)
    };
    let mut requests = json_rows(
        db,
        REQUESTS,
        params![s, r, requested, bound, if list { PAGE + 1 } else { 1 }],
    )?;
    for row in &mut requests {
        if !row["errorMessage"].is_null() {
            row["errorMessage"] = json!(tool_parts::text(&row["errorMessage"]));
        }
    }
    if list {
        let more = requests.len() as i64 > PAGE;
        requests.truncate(PAGE as usize);
        out["nextBefore"] = if more {
            requests.last().unwrap()["sequence"].clone()
        } else {
            Value::Null
        };
        out["requests"] = json!(requests);
        return Ok(out);
    }
    let row = requests
        .pop()
        .ok_or_else(|| Failure("Unknown provider request in this attempt".into()))?;
    let composition = row["compositionSequence"].as_i64();
    out["request"] = row;
    if let Some(i) = v.get("messageIndex") {
        let index = i
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or_else(|| Failure("Invalid input message index".into()))?;
        let seq = composition
            .ok_or_else(|| Failure("No context receipt for this provider request".into()))?;
        let body = read_json(
            db,
            include_str!("member_request_input.sql"),
            params![s, r, seq, index],
        )?
        .ok_or_else(|| Failure("Unknown input message in this request".into()))?;
        let text = body
            .get("content")
            .filter(|v| v.is_string())
            .and_then(tool_parts::text);
        let (page, next) =
            tool_parts::source_page(text, nonnegative(v, "offset")?).map_err(Failure)?;
        out["messageIndex"] = json!(index);
        out["available"] = json!(page.is_some());
        out["text"] = json!(page.unwrap_or_default());
        out["nextOffset"] = json!(next);
        return Ok(out);
    }
    let start = nonnegative(v, "messageOffset")?;
    let messages=json_rows(db,"SELECT json_object('index',m.key,'role',json_extract(m.value,'$.role'),
            'label',json_extract(m.value,'$.label'),'source',json_extract(m.value,'$.contributionKind'),
            'contributionId',json_extract(m.value,'$.contributionId'),'blocks',json(coalesce(json_extract(m.value,'$.blocks'),'[]')),
            'filesystemReferences',json(coalesce(json_extract(m.value,'$.filesystemReferences'),'[]')))
        FROM journal.session_events e,json_each(CASE WHEN json_type(e.payload_json,'$.messages')='object'
            THEN achbit_context(e.payload_json,e.sequence,(SELECT b.payload_json FROM journal.session_events b
              WHERE b.session_id=e.session_id AND b.sequence=json_extract(e.payload_json,'$.messages.baseV1') AND b.event_type='context.composed'))
            ELSE e.payload_json END,'$.messages') m WHERE e.session_id=? AND e.run_id=? AND e.sequence=? AND e.event_type='context.composed' AND m.key>=? ORDER BY m.key LIMIT ?",
        params![s,r,composition,start,PAGE])?;
    let total = out["request"]["inputCount"].as_i64().unwrap_or(0);
    let end = start + messages.len() as i64;
    out["messages"] = json!(messages);
    out["nextMessageOffset"] = if end < total { json!(end) } else { Value::Null };
    out["partitions"]=json!(json_rows(db,"SELECT json_object('kind',json_extract(value,'$.kind'),'count',json_extract(value,'$.itemCount'))
       FROM journal.session_events e,json_each(e.payload_json,'$.partitions') WHERE e.session_id=? AND e.run_id=? AND e.sequence=? AND e.event_type='context.composed'",params![s,r,composition])?);
    Ok(out)
}
