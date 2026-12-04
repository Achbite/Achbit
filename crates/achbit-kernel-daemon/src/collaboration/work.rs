use super::*;

pub(super) fn task(db: &Connection, p: &str, t: &str) -> R<Value> {
    let mut data = read_json(
        db,
        "SELECT data FROM collab_tasks WHERE project=? AND id=?",
        params![p, t],
    )?
    .ok_or_else(|| Failure("Unknown project task".into()))?;
    data["attempts"] = json!(json_rows(
        db,
        "SELECT data FROM collab_attempts WHERE project=? AND task=? ORDER BY rowid",
        params![p, t]
    )?);
    Ok(data)
}
pub(super) fn tasks(db: &Connection, p: &str) -> R<Vec<Value>> {
    let mut st = db.prepare("SELECT id FROM collab_tasks WHERE project=? ORDER BY rowid")?;
    let ids = st.query_map([p], |r| r.get::<_, String>(0))?;
    ids.map(|t| task(db, p, &t?)).collect()
}
pub(super) fn scoped_task_ids(
    db: &Connection,
    p: &str,
    session: &str,
) -> R<std::collections::BTreeSet<String>> {
    verify_session(db, p, session)?;
    let mut st = db.prepare(include_str!("scoped_task_ids.sql"))?;
    let rows = st.query_map(params![p, session], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}
pub(super) fn member_history(db: &Connection, p: &str, v: &Value) -> R<Value> {
    let session = id(v, "scopeSessionId")?;
    let member_id = id(v, "memberId")?;
    let owned = scoped_task_ids(db, p, session)?;
    let mut st =
        db.prepare("SELECT id FROM collab_tasks WHERE project=? AND member=? ORDER BY rowid")?;
    let ids = st.query_map(params![p, member_id], |r| r.get::<_, String>(0))?;
    let mut tasks = Vec::new();
    for id in ids {
        let id = id?;
        if owned.contains(&id) {
            tasks.push(task(db, p, &id)?);
        }
    }
    let root = team::root_for_member(db, p, member_id)?;
    let in_team = if let Some(root) = root {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_members WHERE project=? AND id=? AND session=?)",
            params![p, root, session],
            |row| row.get::<_, bool>(0),
        )?
    } else {
        false
    };
    let profile = if in_team {
        member(db, p, member_id)?
    } else if let Some(task) = tasks.last() {
        // A legacy member may have been reassigned. Its current model and contact
        // list belong to the new conversation, so use the frozen assignment here.
        let attempt = current_attempt(task)?;
        json!({"id":member_id,"name":member_id,"historical":true,"registrationId":attempt["registration"]["id"],
            "registrationDefaults":attempt["registration"],"roleDescription":attempt["roleDescription"]})
    } else {
        return fail("Member is outside this session's history");
    };
    let through: i64 = db.query_row(
        "SELECT coalesce(max(seq),0) FROM collab_session_bus WHERE project=? AND session=?",
        params![p, session],
        |row| row.get(0),
    )?;
    Ok(
        json!({"projectId":p,"sessionId":session,"member":profile,"tasks":tasks,"throughSequence":through}),
    )
}
pub(super) fn new_attempt(db: &Connection, p: &str, t: &str, member: &Value) -> R<Value> {
    let current = registration(db, id(member, "registrationId")?)?;
    let mut reg = member
        .get("registrationDefaults")
        .cloned()
        .unwrap_or_else(|| current.clone());
    reg.as_object_mut().unwrap().remove("probe");
    reg["networkAccess"] = json!(current["networkAccess"] == true && reg["networkAccess"] == true);
    let mut sources =
        json!({"registrationRevision":reg["revision"],"memberRevision":member["revision"]});
    for key in ["templateId", "templateRevision"] {
        if let Some(value) = member.get(key) {
            sources[key] = value.clone();
        }
    }
    for (field, template) in [("model", "templateModel"), ("effort", "templateEffort")] {
        if let Some(value) = opt(member, field) {
            reg[field] = json!(value);
            sources[field] = json!("member");
        } else if let Some(value) = opt(member, template) {
            reg[field] = json!(value);
            sources[field] = json!("template");
        } else {
            sources[field] = json!(if opt(&reg, field).is_some() {
                "registration"
            } else {
                "runtime"
            });
        }
    }
    let aid = random_id(db)?;
    let duty_read_only: bool = db.query_row(
        "SELECT json_type(data,'$.ruleId') IS NOT NULL OR json_type(data,'$.opinionFor') IS NOT NULL FROM collab_tasks WHERE project=? AND id=?",
        params![p, t],
        |r| r.get(0),
    )?;
    let frozen = json!({
        "dutyReadOnly":duty_read_only,
        "id":aid,"status":"queued","registration":reg,"registrationRevision":reg["revision"],
        "memberRevision":member["revision"],"sources":sources,"roleDescription":member["roleDescription"].as_str().unwrap_or("")
    });
    db.execute(
        "INSERT INTO collab_attempts(project,task,id,status,data) VALUES(?,?,?,'queued',?)",
        params![p, t, aid, frozen.to_string()],
    )?;
    Ok(frozen)
}
pub(super) fn create(
    db: &Connection,
    p: &str,
    m: &str,
    title: &str,
    from: Option<&str>,
    deps: &[String],
) -> R<Value> {
    create_from(db, p, m, title, from, deps, from.unwrap_or("@host"))
}
fn create_from(
    db: &Connection,
    p: &str,
    m: &str,
    title: &str,
    from: Option<&str>,
    deps: &[String],
    sender: &str,
) -> R<Value> {
    let member = enabled_member(db, p, m)?;
    for dep in deps {
        let other = task(db, p, dep)?;
        if team::root_for_member(db, p, id(&other, "memberId")?)?
            != team::root_for_member(db, p, m)?
        {
            return fail("Task dependency belongs to another conversation");
        }
    }
    let t = random_id(db)?;
    let mut data = json!({"id":t,"title":title,"memberId":m,"status":"queued","dependsOn":deps});
    if let Some(owner) = team::owner_session(db, p, m)? {
        data["ownerSessionId"] = json!(owner);
    }
    if let Some(who) = from {
        data["requestedBy"] = json!(who);
    }
    db.execute(
        "INSERT INTO collab_tasks VALUES(?,?,?,'queued',?)",
        params![p, t, m, data.to_string()],
    )?;
    let attempt = new_attempt(db, p, &t, &member)?;
    append(
        db,
        p,
        "task.created",
        Some(m),
        Some(&t),
        opt(&attempt, "id"),
        &json!({"requestedBy":from,"senderId":sender,"dependsOn":deps}),
    )?;
    task(db, p, &t)
}
pub(super) fn current_attempt(t: &Value) -> R<&Value> {
    t["attempts"]
        .as_array()
        .and_then(|x| x.last())
        .ok_or_else(|| Failure("Task has no attempt".to_string()))
}
pub(super) fn set_status(
    db: &Connection,
    p: &str,
    t: &Value,
    mut a: Value,
    status: &str,
    payload: &Value,
) -> R<Value> {
    let tid = id(t, "id")?;
    let aid = id(&a, "id")?.to_string();
    let prior_status = a["status"].clone();
    a["status"] = json!(status);
    let mut data = t.clone();
    data.as_object_mut().unwrap().remove("attempts");
    data["status"] = json!(status);
    if status != "running" {
        data.as_object_mut().unwrap().remove("cancelRequested");
    }
    db.execute(
        "UPDATE collab_attempts SET data=?,status=?,session=?,run=? WHERE project=? AND id=?",
        params![
            a.to_string(),
            status,
            opt(&a, "sessionId"),
            opt(&a, "runId"),
            p,
            aid
        ],
    )?;
    db.execute(
        "UPDATE collab_tasks SET data=?,status=? WHERE project=? AND id=?",
        params![data.to_string(), status, p, tid],
    )?;
    let mut change = payload.clone();
    change["fromStatus"] = prior_status;
    append(
        db,
        p,
        &format!("attempt.{status}"),
        opt(t, "memberId"),
        Some(tid),
        Some(&aid),
        &change,
    )?;
    task(db, p, tid)
}
pub(super) fn ready(db: &Connection, p: &str, t: &Value) -> R<bool> {
    if !supervision::triage_admitted(db, p, t)? || !review::admitted(db, p, t)? {
        return Ok(false);
    }
    for dep in strings(t, "dependsOn")? {
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE project=? AND id=? AND status='succeeded')",params![p,dep],|r|r.get::<_,bool>(0))?{return Ok(false);}
    }
    Ok(true)
}
fn authorized(t: &Value, actor: &Value, member: &Value) -> bool {
    t["memberId"] == actor["id"]
        || (entities::may_delegate(actor, member)
            && (t["requestedBy"] == actor["id"] || opt(member, "managerId") == opt(actor, "id")))
}
pub(super) fn attempt_read(db: &Connection, p: &str, v: &Value, actor: Option<&Value>) -> R<Value> {
    let t = task(db, p, id(v, "taskId")?)?;
    if actor.is_none() && v.get("memberId").is_some() && v.get("scopeSessionId").is_none() {
        return fail("Member history requires its conversation scope");
    }
    if v.get("scopeSessionId").is_some() {
        let session = id(v, "scopeSessionId")?;
        if actor.is_some()
            || !scoped_task_ids(db, p, session)?.contains(id(&t, "id")?)
            || opt(&t, "memberId") != Some(id(v, "memberId")?)
        {
            return fail("Attempt is outside this session's member history");
        }
    }
    if let Some(a) = actor {
        if !authorized(&t, a, &member(db, p, id(&t, "memberId")?)?) {
            return fail("Task outside current mandate");
        }
    }
    let aid = id(v, "attemptId")?;
    let a = t["attempts"]
        .as_array()
        .and_then(|list| list.iter().find(|a| a["id"] == aid))
        .ok_or_else(|| Failure("Unknown attempt for this task".into()))?;
    if let Some(who) = actor {
        let changed = supervision::inspected(db, p, &t, a, member_id(who)?)?
            || review::inspected(db, p, &t, a, who)?;
        let mut receipt = if changed {
            let refreshed = task(db, p, id(&t, "id")?)?;
            let attempt = refreshed["attempts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["id"] == aid)
                .unwrap();
            json!({"task":refreshed,"attempt":attempt})
        } else {
            json!({"task":t,"attempt":a})
        };
        if review::responsible(db, p, &t, a, who)? {
            if let Some(text) = review::request_text(db, p, &t["userRequest"])? {
                receipt["userRequest"] = json!({"source":t["userRequest"],"text":text});
            }
        }
        return Ok(receipt);
    }
    let before = match v.get("beforeActivitySequence") {
        None => i64::MAX,
        Some(value) => value
            .as_i64()
            .filter(|s| *s > 0 && v.get("afterActivityCursor").is_none())
            .ok_or_else(|| Failure("Invalid earlier activity boundary".into()))?,
    };
    let (mut activity, more) = activity::read(db, p, a, before)?;
    if v.get("scopeSessionId").is_some() {
        tool_parts::command_previews(db, p, a, &mut activity)?;
    }
    // Include status and review even for a silent attempt. Unrelated bus events
    // cannot invalidate the selected task's execution cursor.
    use sha2::{Digest, Sha256};
    let latest = activity
        .last()
        .and_then(|r| r["sequence"].as_i64())
        .unwrap_or(0);
    let cursor = format!(
        "{:x}:{}",
        Sha256::digest(serde_json::to_vec(&(&t, &activity))?),
        latest
    );
    Ok(
        json!({"task":t,"attempt":a,"activity":activity,"activityCursor":cursor,"nextBeforeActivitySequence":more}),
    )
}
pub(super) fn task_action(
    db: &Connection,
    p: &str,
    action: &str,
    v: &Value,
    who: Option<&Value>,
) -> R<Value> {
    if action == "task.create" {
        let dependencies = strings(v, "dependsOn")?;
        let target = if let Some(actor) = who {
            if v.get("member").is_some() && v.get("memberId").is_some() {
                return fail("Choose one assignment recipient");
            }
            let address = req(
                v,
                if v.get("member").is_some() {
                    "member"
                } else {
                    "memberId"
                },
            )?;
            entities::resolve_recipient(db, p, address, |m| entities::may_delegate(actor, m))?
        } else {
            let member_id = id(v, "memberId")?;
            if v.get("scopeSessionId").is_some() {
                let session = id(v, "scopeSessionId")?;
                team::require_target(db, p, v, member_id)?;
                if !dependencies.is_empty() {
                    let owned = scoped_task_ids(db, p, session)?;
                    if dependencies.iter().any(|id| !owned.contains(id)) {
                        return fail("Dependency is outside this conversation");
                    }
                }
            }
            enabled_member(db, p, member_id)?
        };
        return create_from(
            db,
            p,
            member_id(&target)?,
            req(v, "title")?,
            who.and_then(|a| opt(a, "id")),
            &dependencies,
            who.and_then(|a| opt(a, "id")).unwrap_or("@user"),
        );
    }
    let t = task(db, p, id(v, "taskId")?)?;
    let m = id(&t, "memberId")?;
    let target = member(db, p, m)?;
    if let Some(a) = who {
        if !authorized(&t, a, &target) {
            return fail("Task outside current mandate");
        }
    }
    let mut attempt = current_attempt(&t)?.clone();
    let status = req(&attempt, "status")?.to_string();
    if action == "task.cancel" {
        if status == "cancelled" {
            return Ok(t);
        }
        if matches!(status.as_str(), "succeeded" | "failed") {
            return fail("Task already settled");
        }
        if status == "running"
            && (attempt["registration"]["kind"] != "native" || opt(&attempt, "runId").is_some())
        {
            if t["cancelRequested"] == true {
                return Ok(t);
            }
            db.execute("UPDATE collab_tasks SET data=json_set(data,'$.cancelRequested',json('true')) WHERE project=? AND id=?",params![p,id(&t,"id")?])?;
            append(
                db,
                p,
                "task.cancel.requested",
                Some(m),
                opt(&t, "id"),
                opt(&attempt, "id"),
                &json!({"senderId":who.and_then(|a|opt(a,"id")).unwrap_or("@user")}),
            )?;
            return task(db, p, id(&t, "id")?);
        }
        return settle(db, p, &t, attempt, "cancelled", "Cancelled by caller.");
    }
    if action == "task.retry" {
        if t.get("opinionFor").is_some() {
            return fail("Request a new independent opinion on the current evidence");
        }
        let returned = status == "succeeded" && attempt["review"]["status"] == "revisionRequested";
        if let Some(actor) = who.filter(|_| returned) {
            if attempt["id"] != id(v, "attemptId")?
                || !review::responsible(db, p, &t, &attempt, actor)?
            {
                return fail("Only the responsible coordinator may dispatch this revision");
            }
        } else if let Some(actor) = who {
            let expected = id(v, "attemptId")?;
            if attempt["id"] != expected {
                return fail("The referenced attempt is no longer current");
            }
            if status != "failed"
                || !supervision::is_owner(db, p, &t, member_id(actor)?)?
                || attempt["supervision"]["ownerId"] != actor["id"]
                || attempt["supervision"]["inspectedBy"] != actor["id"]
                || attempt["supervision"]["status"] != "assigned"
            {
                return fail(
                    "Only the assigned supervisor may retry a failure after inspecting its attempt",
                );
            }
            let used:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts WHERE project=?1 AND task=?2
                AND json_type(data,'$.supervisedRetryOf')='text' AND rowid>COALESCE((SELECT MAX(rowid) FROM collab_attempts
                WHERE project=?1 AND task=?2 AND json_type(data,'$.userRetryOf')='text'),0))",
                params![p,id(&t,"id")?],|r|r.get(0))?;
            if used {
                return fail("A supervisor already retried this task; a user decision is required");
            }
        }
        if opt(v, "attemptId").is_some_and(|expected| attempt["id"] != expected) {
            return fail("The referenced attempt is no longer current");
        }
        if !matches!(status.as_str(), "failed" | "cancelled")
            && attempt["review"]["status"] != "revisionRequested"
        {
            return fail("Only failed, cancelled or returned work can be retried");
        }
        let mut new = new_attempt(db, p, id(&t, "id")?, &enabled_member(db, p, m)?)?;
        if let Some(actor) = who {
            new["supervisedRetryBy"] = actor["id"].clone();
            new["retryTicket"] = new["id"].clone();
        }
        new[if returned {
            "revisionOf"
        } else if who.is_some() {
            "supervisedRetryOf"
        } else {
            "userRetryOf"
        }] = attempt["id"].clone();
        if returned {
            new["revisionDecisionId"] = attempt["review"]["decisionId"].clone();
            if let Some(note) = opt(&attempt["review"], "note") {
                new["revisionNote"] = json!(note);
            }
        }
        return set_status(
            db,
            p,
            &t,
            new,
            "queued",
            &json!({"previousAttemptId":attempt["id"]}),
        );
    }
    if opt(v, "attemptId") != opt(&attempt, "id") {
        return fail("Attempt is no longer current");
    }
    if t.get("opinionFor").is_some() {
        return fail("The isolated native review run owns its binding and settlement");
    }
    if attempt["registration"]["kind"] != "native" {
        return fail("External execution belongs to its driver");
    }
    if action == "task.settle" {
        return settle(
            db,
            p,
            &t,
            attempt,
            req(v, "outcome")?,
            opt(v, "result").unwrap_or(""),
        );
    }
    if !matches!(action, "task.claim" | "task.bind") {
        return fail("Unsupported task operation");
    }
    enabled_member(db, p, m)?;
    if action == "task.claim" && status == "running" {
        return Ok(t);
    }
    if (action == "task.claim" && status != "queued")
        || (action == "task.bind" && status != "running")
    {
        return fail("Invalid attempt state");
    }
    if !ready(db, p, &t)? {
        return fail("Unresolved task dependencies");
    }
    let caller_is_target = target["id"] == who.map(|m| &m["id"]).unwrap_or(&Value::Null).clone();
    let session = opt(v, "targetSessionId").or_else(|| {
        if caller_is_target {
            opt(v, "sessionId")
        } else {
            None
        }
    });
    if let Some(s) = session {
        verify_session(db, p, s)?;
        if opt(&target, "sessionId") != Some(s) {
            return fail("Execution Session does not match current member binding");
        }
        if opt(&attempt, "sessionId").is_some_and(|prev| prev != s) {
            return fail("Execution Session cannot change");
        }
        attempt["sessionId"] = json!(s);
    }
    if let Some(run) = opt(v, "runId") {
        if opt(&attempt, "sessionId").is_none() {
            return fail("Execution run requires a bound member Session");
        }
        if opt(&attempt, "runId").is_some_and(|prev| prev != run) {
            return fail("Execution run cannot change");
        }
        attempt["runId"] = json!(run);
    }
    if action == "task.bind" && attempt == *current_attempt(&t)? {
        return Ok(t);
    }
    let result = set_status(db, p, &t, attempt, "running", &json!({"source":action}))?;
    source::reconcile_bound(db, p, &result)?;
    task(db, p, id(&t, "id")?)
}
/// A delivery decision has its own identity and leaves the execution evidence intact.
pub(super) fn review(
    db: &Connection,
    project: &str,
    command: &Value,
    actor: Option<&Value>,
) -> R<Value> {
    let task_id = id(command, "taskId")?;
    let task_data = task(db, project, task_id)?;
    let attempt = current_attempt(&task_data)?;
    let attempt_id = id(command, "attemptId")?;
    if attempt["id"] != attempt_id || attempt["status"] != "succeeded" {
        return fail("This is no longer the current successful attempt");
    }
    let decision_id = id(command, "decisionId")?;
    if attempt["review"]["decisionId"] != decision_id || attempt["review"]["status"] != "pending" {
        return fail("The review decision is no longer pending");
    }
    let status = match req(command, "decision")? {
        "accept" => "accepted",
        "revise" => "revisionRequested",
        _ => return fail("Invalid review decision"),
    };
    let mut receipt = attempt["review"].clone();
    if let Some(actor) = actor {
        if !review::responsible(db, project, &task_data, attempt, actor)? {
            return fail("Only the responsible coordinator may review this attempt");
        }
        if receipt["inspectedBy"] != actor["id"] {
            return fail(
                "Read this attempt with projectInspect before deciding with projectReview",
            );
        }
        req(command, "note")?;
    }
    receipt["status"] = json!(status);
    receipt["decidedBy"] = actor.map_or(json!("@user"), |a| a["id"].clone());
    if let Some(note) = opt(command, "note") {
        receipt["note"] = json!(note);
    }
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review',json(?)) WHERE project=? AND task=? AND id=?",
        params![receipt.to_string(),project,task_id,attempt_id])?;
    append(
        db,
        project,
        "attempt.reviewed",
        opt(&task_data, "memberId"),
        Some(task_id),
        Some(attempt_id),
        &receipt,
    )?;
    task(db, project, task_id)
}

pub(super) fn settle(
    db: &Connection,
    p: &str,
    t: &Value,
    mut a: Value,
    outcome: &str,
    result: &str,
) -> R<Value> {
    if !matches!(outcome, "succeeded" | "failed" | "cancelled") {
        return fail("Invalid attempt outcome");
    }
    if a["status"] == outcome && a["result"].as_str().unwrap_or("") == result {
        return Ok(t.clone());
    }
    let cancellable =
        outcome == "cancelled" && matches!(a["status"].as_str(), Some("queued" | "waiting"));
    if a["status"] != "running" && !cancellable {
        return fail("Attempt is not running");
    }
    if outcome == "succeeded"
        && t.get("reviewWake").is_none()
        && t.get("opinionFor").is_none()
        && t.get("inboxWake").is_none()
    {
        a["review"] = json!({"decisionId":random_id(db)?,"status":"pending","ownerId":null});
        if let Some(owner) = review::owner(db, p, t)? {
            a["review"]["ownerId"] = owner["id"].clone();
        }
    }
    a["result"] = json!(result);
    let attempt_id = id(&a, "id")?.to_owned();
    let finished = set_status(db, p, t, a, outcome, &json!({"result":result}))?;
    if outcome == "failed" && t.get("opinionFor").is_none() {
        supervision::assign(db, p, t, &attempt_id, result)?;
    } else {
        let original = opt(t, "requestedBy");
        let retry_by =
            opt(current_attempt(t)?, "supervisedRetryBy").filter(|m| Some(*m) != original);
        let review_owner = opt(&current_attempt(&finished)?["review"], "ownerId")
            .filter(|who| Some(*who) != original && Some(*who) != retry_by);
        for recipient in [original, retry_by, review_owner].into_iter().flatten() {
            let sender = enabled_member(db, p, id(t, "memberId")?);
            let target = enabled_member(db, p, recipient);
            if let (Ok(sender), Ok(target)) = (sender, target) {
                if entities::related(&sender, &target)
                    && (Some(recipient) == original || supervision::is_owner(db, p, t, recipient)?)
                {
                    supervision::deliver_result(db, p, t, &attempt_id, recipient, outcome, result)?;
                }
            }
        }
    }
    gate::settled(db, p, t, &attempt_id, outcome, result)?;
    external_inbox::end_attempt(db, p, &attempt_id)?;
    if t["inboxWake"] == true && outcome != "failed" {
        // A fast terminal frame can win the race with the next batch. Release only
        // never-offered inputs. A known rejection gets at most one automatic wake.
        db.execute(
            "UPDATE collab_external_inputs SET wake_task=NULL WHERE project=? AND wake_task=?
            AND state='scheduled' AND attempt IS NOT ?",
            params![p, id(t, "id")?, attempt_id],
        )?;
    }
    if outcome == "failed" {
        task(db, p, id(t, "id")?)
    } else {
        Ok(finished)
    }
}
pub(super) fn settle_bound(db: &Connection, p: &str, s: &str, run: &str, payload: &Value) -> R<()> {
    let mut st=db.prepare("SELECT task,id FROM collab_attempts WHERE project=? AND session=? AND run=? AND status='running'")?;
    let list = st
        .query_map(params![p, s, run], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (tid, aid) in list {
        let t = task(db, p, &tid)?;
        let a = current_attempt(&t)?;
        if opt(a, "id") != Some(&aid) {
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
                AND json_extract(payload_json,'$.messageId')=? ORDER BY sequence DESC LIMIT 1",params![s,run,opt(payload,"finalMessageId")],|r|r.get(0)).optional()?
        } else {
            None
        };
        if recovery::handoff(db, p, &t, a, outcome, result)? {
            continue;
        }
        settle(
            db,
            p,
            &t,
            a.clone(),
            outcome,
            final_text.as_deref().unwrap_or(result),
        )?;
    }
    Ok(())
}
#[derive(Clone, Debug)]
pub(crate) struct ExternalJob {
    pub(crate) owner_session: Option<String>,
    pub(crate) project_id: String,
    pub(crate) member_id: String,
    pub(crate) task_id: String,
    pub(crate) attempt_id: String,
    pub(crate) registration_id: String,
    pub(crate) storage_key: String,
    pub(crate) kind: String,
    pub(crate) transport: String,
    pub(crate) args: Vec<String>,
    pub(crate) timeout_ms: u64,
    pub(crate) executable: String,
    pub(crate) model: String,
    pub(crate) effort: String,
    pub(crate) prompt: String,
    pub(crate) workspace: PathBuf,
    pub(crate) network_access: bool,
    pub(crate) revision: i64,
}
pub(super) fn assignment(task: &Value, attempt: &Value) -> R<String> {
    let mut prompt = req(task, "title")?.to_owned();
    if let Some(previous) = opt(attempt, "revisionOf") {
        prompt.push_str(&format!(
            "\n\nRevise the previous delivery (attempt {previous})."
        ));
        if let Some(note) = opt(attempt, "revisionNote") {
            prompt.push_str("\nReview feedback:\n");
            prompt.push_str(note);
        }
    }
    Ok(prompt)
}
pub(crate) fn claimed_external(c: &FsPath, s: &FsPath) -> Result<Option<ExternalJob>, String> {
    transaction(c, s, claim_external_job).map_err(|e| e.to_string())
}

fn claim_external_job(db: &Transaction<'_>) -> R<Option<ExternalJob>> {
    source::all_projects(db)?;
    mail::wake_waiters(db)?;
    supervision::dispatch_idle(db)?;
    let mut st = db.prepare(
        "SELECT t.project,t.id FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project
            AND a.task=t.id WHERE t.status='queued' AND a.status='queued'
            AND json_extract(a.data,'$.registration.kind')!='native' AND coalesce(json_extract(a.data,'$.registration.launchMode'),'managed')='managed' ORDER BY a.rowid",
    )?;
    let ids = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    for (p, tid) in ids {
        let t = task(db, &p, &tid)?;
        let m = id(&t, "memberId")?;
        let Ok(mem) = enabled_member(db, &p, m) else {
            continue;
        };
        let a = current_attempt(&t)?.clone();
        if !external_inbox::admitted(db, &p, &t, &mem)? {
            settle(
                db,
                &p,
                &t,
                a,
                "cancelled",
                "Inbox activation no longer has eligible pending mail",
            )?;
            continue;
        }
        let reg = &a["registration"];
        if mem["registrationId"] != reg["id"] || !ready(db, &p, &t)? {
            continue;
        }
        if let Some(sender) = opt(&t, "requestedBy") {
            if !enabled_member(db, &p, sender)
                .is_ok_and(|actor| entities::may_delegate(&actor, &mem))
            {
                continue;
            }
        }
        let active:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE project=? AND member=? AND status='running')",params![p,m],|row|row.get(0))?;
        if active {
            continue;
        }
        let root:Option<String>=db.query_row("SELECT w.canonical_root FROM project_workspace_bindings b JOIN workspaces w USING(workspace_id)
                WHERE b.project_id=? ORDER BY b.position LIMIT 1",[&p],|r|r.get(0)).optional()?;
        let base = id(reg, "id")?;
        let mut prompt = String::new();
        if let Some(role) = opt(&a, "roleDescription") {
            prompt.push_str(role);
            prompt.push_str("\n\n");
        }
        prompt.push_str(&assignment(&t, &a)?);
        if let Some(checkpoint) = opt(&a, "checkpoint") {
            if mail::checkpoint_deliveries(db, &p, &mem, &a["replyTo"])?.is_empty() {
                set_status(
                    db,
                    &p,
                    &t,
                    a.clone(),
                    "waiting",
                    &json!({"reason":"Matching delivery no longer visible"}),
                )?;
                continue;
            }
            prompt.push_str("\n\nResume this task from its saved checkpoint:\n");
            prompt.push_str(checkpoint);
        }
        set_status(
            db,
            &p,
            &t,
            a.clone(),
            "running",
            &json!({"registrationRevision":reg["revision"]}),
        )?;
        let Some(root) = root else {
            let running = task(db, &p, &tid)?;
            settle(
                db,
                &p,
                &running,
                current_attempt(&running)?.clone(),
                "failed",
                "Project has no bound workspace",
            )?;
            continue;
        };
        let owner_session = opt(&t, "ownerSessionId").map(str::to_owned);
        if owner_session.is_some() && req(reg, "kind")? != "custom" {
            prompt.push_str("\n\nProject workspace (read-only): ");
            prompt.push_str(&root);
        }
        return Ok(Some(ExternalJob {
            owner_session,
            project_id: p,
            member_id: m.to_owned(),
            task_id: tid,
            attempt_id: id(&a, "id")?.into(),
            registration_id: base.into(),
            storage_key: crate::external_agent::registration_storage_key(reg).map_err(Failure)?,
            kind: req(reg, "kind")?.into(),
            transport: opt(reg, "transport").unwrap_or("native-protocol").into(),
            args: reg["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            timeout_ms: reg["timeoutMs"].as_u64().unwrap_or(0),
            executable: req(reg, "executable")?.into(),
            model: reg["model"].as_str().unwrap_or("").into(),
            effort: reg["effort"].as_str().unwrap_or("").into(),
            prompt,
            workspace: PathBuf::from(root),
            network_access: reg["networkAccess"] == true,
            revision: reg["revision"].as_i64().unwrap_or(1),
        }));
    }
    Ok(None)
}
pub(crate) fn record_external_commands(
    c: &FsPath,
    s: &FsPath,
    job: &ExternalJob,
    evidence: Vec<Value>,
) -> Result<(), String> {
    transaction(c, s, |db| {
        let encoded = serde_json::to_string(&evidence)?;
        let changed = db.execute(
            "UPDATE collab_attempts SET data=json_set(data,'$.commandEvidence',json(?))
            WHERE project=? AND task=? AND id=? AND json_type(data,'$.commandEvidence') IS NULL",
            params![encoded, job.project_id, job.task_id, job.attempt_id],
        )?;
        if changed != 1 {
            let same: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM collab_attempts WHERE project=? AND task=? AND id=?
                AND json_extract(data,'$.commandEvidence')=?)",
                params![job.project_id, job.task_id, job.attempt_id, encoded],
                |row| row.get(0),
            )?;
            return if same {
                Ok(())
            } else {
                fail("External command evidence does not match the recorded attempt")
            };
        }
        Ok(())
    })
    .map_err(|error| error.to_string())
}

pub(crate) fn finish_external(
    c: &FsPath,
    s: &FsPath,
    j: &ExternalJob,
    outcome: &str,
    result: &str,
) -> Result<(), String> {
    transaction(c, s, |db| {
        let t = task(db, &j.project_id, &j.task_id)?;
        let a = current_attempt(&t)?;
        if t["status"] == "waiting" {
            return Ok(());
        }
        if opt(a, "id") != Some(&j.attempt_id) || t["status"] == "cancelled" {
            return Ok(());
        }
        settle(db, &j.project_id, &t, a.clone(), outcome, result)?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}
pub(crate) fn external_cancelled(c: &FsPath, j: &ExternalJob) -> Result<bool, String> {
    let db = Connection::open(c).map_err(|e| e.to_string())?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let active:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON a.project=t.project
        AND a.task=t.id JOIN collab_members m ON t.project=m.project AND t.member=m.id
        JOIN collab_registry r ON r.id=json_extract(m.data,'$.registrationId') WHERE a.project=?
        AND a.id=? AND t.status='running' AND a.status='running'
        AND coalesce(json_extract(t.data,'$.cancelRequested'),0)=0 AND json_extract(m.data,'$.enabled')
        AND json_extract(r.data,'$.enabled')
        AND json_extract(a.data,'$.registration.id')=r.id
        AND (NOT json_extract(a.data,'$.registration.networkAccess') OR json_extract(r.data,'$.networkAccess')))",params![j.project_id,j.attempt_id],|r|r.get(0)).map_err(|e|e.to_string())?;
    Ok(!active)
}
pub(crate) fn recover_external(c: &FsPath, s: &FsPath) -> Result<(), String> {
    transaction(c, s, |db| {
        let mut st = db.prepare(
            "SELECT project,task FROM collab_attempts WHERE status='running'
            AND json_extract(data,'$.registration.kind')!='native' AND coalesce(json_extract(data,'$.registration.launchMode'),'managed')='managed'",
        )?;
        let ids = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (p, id) in ids {
            let t = task(db, &p, &id)?;
            settle(
                db,
                &p,
                &t,
                current_attempt(&t)?.clone(),
                "failed",
                "Host restarted before the external driver recorded an outcome",
            )?;
        }
        Ok(())
    })
    .map_err(|e| e.to_string())
}
