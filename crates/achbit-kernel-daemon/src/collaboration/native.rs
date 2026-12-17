use super::*;
use crate::ReadyState;

fn job(db: &Connection, p: &str, t: &Value, a: &Value) -> R<Value> {
    let member = enabled_member(db, p, id(t, "memberId")?)?;
    if a["registration"]["kind"] != "native" || member["registrationId"] != a["registration"]["id"]
    {
        return fail("Native attempt binding changed");
    }
    let independent = t.get("opinionFor").is_some();
    let title = if t["opinionFor"].get("messageId").is_some() {
        gate::prompt(db, p, t)?
    } else if independent {
        opinion::prompt(db, p, t, &member)?
    } else {
        let assignment = workflow::assignment(db, p, t, a)?;
        [opt(a, "roleDescription"), Some(assignment.as_str())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let mut j = json!({"projectId":p,"memberId":member["id"],"taskId":t["id"],"attemptId":a["id"],"title":title,"proposedSessionId":a["proposedSessionId"],"runId":a["proposedRunId"]});
    let workspace = match a.get("workspaceSnapshot") {
        Some(snapshot) => snapshot.clone(),
        None => scope_domain::workspace(db, p, opt(t, "ownerSessionId"))?,
    };
    j["workspaceBindings"] = workspace["bindings"].clone();
    j["placementProjectId"] = if let Some(root) = opt(t, "ownerSessionId") {
        json!(scope_domain::placement(db, root)?)
    } else {
        json!(p)
    };
    if a.get("recoverySessionId").is_some() {
        j["recovery"] = recovery::continuation(db, p, a, &member)?
            .ok_or_else(|| Failure("Recovery reply is no longer accessible".into()))?;
    }
    let references = task_materials::references(db, p, t)?;
    if !references.is_empty() {
        j["filesystemReferences"] = json!(references);
    }
    if t["classic"]["stage"] == "execute" {
        j["classicWorker"] = json!(true);
    }
    if independent {
        j["projectOpinion"] = json!(true);
    }
    j["dutyReadOnly"] = json!(independent || t["ruleId"].is_string());
    if (t["reviewWake"] == true || t["inboxWake"] == true || t["supervises"].is_object())
        && member["plannerMandate"] == true
    {
        j["requiresPlanner"] = json!(true);
    }
    if let Some(id) = opt(&member, "sessionId").filter(|_| !independent) {
        j["sessionId"] = json!(id);
    }
    if let Some(profile) = opt(&a["registration"], "model") {
        j["profileId"] = json!(profile);
    }
    if let Some(effort) = opt(&a["registration"], "effort") {
        j["effort"] = json!(effort);
    }
    if let Some(s) = opt(&j, "sessionId").or_else(|| opt(&j, "proposedSessionId")) {
        j["sessionMatchesDomain"] = json!(verify_session(db, p, s).is_ok());
    }
    Ok(j)
}
fn active(db: &Connection, p: &str, v: &Value) -> R<(Value, Value)> {
    let t = work::task(db, p, id(v, "taskId")?)?;
    let a = work::current_attempt(&t)?.clone();
    if a["status"] != "running" || a["id"] != v["attemptId"] {
        return fail("No current native claim");
    }
    Ok((t, a))
}
pub(super) fn next(
    db: &Connection,
    capacity: i64,
    profiles: model_config::Profiles<'_>,
) -> R<Value> {
    source::all_projects(db)?;
    let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
    if source::has_journal(db)? {
        let mut cancelling=db.prepare("SELECT t.project,t.id,a.id,a.session,a.run FROM collab_tasks t JOIN collab_attempts a
            ON a.project=t.project AND a.task=t.id JOIN journal.session_events e ON e.session_id=a.session
            AND e.run_id=a.run AND e.event_type='run.started' WHERE t.status='running'
            AND json_extract(t.data,'$.cancelRequested') AND a.status='running'
            AND coalesce(json_extract(a.data,'$.cancelClaimUntil'),0)<=? ORDER BY a.rowid LIMIT 1")?;
        let candidate = cancelling
            .query_row([now], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .optional()?;
        if let Some((p, t, a, s, r)) = candidate {
            db.execute("UPDATE collab_attempts SET data=json_set(data,'$.cancelClaimUntil',?) WHERE project=? AND id=?",params![now+45,p,a])?;
            return Ok(
                json!({"job":null,"cancel":{"projectId":p,"taskId":t,"attemptId":a,"sessionId":s,"runId":r}}),
            );
        }
    }
    let in_flight:i64=db.query_row(
        "SELECT count(*) FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         WHERE a.status='running' AND t.status='running' AND json_extract(a.data,'$.registration.kind')='native'
         AND NOT EXISTS (SELECT 1 FROM collab_waits w WHERE w.project=a.project AND w.session=a.session AND w.run=a.run)",
        [],|row|row.get(0))?;
    let mut st=db.prepare("SELECT project,task FROM collab_attempts WHERE json_extract(data,'$.registration.kind')='native'
        AND (status='queued' OR (status='waiting' AND json_type(data,'$.recoverySessionId')='text')
         OR (status='running' AND json_extract(data,'$.claimUntil')<=?))
        ORDER BY rowid")?;
    let candidates = st
        .query_map([now], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (p, id) in candidates {
        let t = work::task(db, &p, &id)?;
        let mut a = work::current_attempt(&t)?.clone();
        if a["status"] != "running" && in_flight >= capacity {
            continue;
        }
        if let Some((s, r)) = opt(&a, "sessionId").zip(opt(&a, "runId")) {
            if source::has_journal(db)? && db.query_row("SELECT EXISTS(SELECT 1 FROM journal.session_events WHERE session_id=? AND run_id=? AND event_type='run.started')",params![s,r],|r|r.get::<_,bool>(0))?{continue;}
        }
        let key = super::id(&t, "memberId")?;
        if t.get("opinionFor").is_some() {
            // A delayed or retried claim must not disclose a delivery after its review or mandate has changed.
            if let Err(reason) = job(db, &p, &t, &a) {
                work::settle(db, &p, &t, a, "cancelled", &reason.to_string())?;
                continue;
            }
        }
        let Ok(member) = enabled_member(db, &p, key) else {
            continue;
        };
        if a["status"] == "queued" && !external_inbox::admitted(db, &p, &t, &member)? {
            work::settle(
                db,
                &p,
                &t,
                a,
                "cancelled",
                "Inbox activation no longer has eligible pending mail",
            )?;
            continue;
        }
        if member["registrationId"] != a["registration"]["id"] || !work::ready(db, &p, &t)? {
            continue;
        }
        if a.get("recoverySessionId").is_some() && recovery::needs_human(db, &p, &t, &a)? {
            continue;
        }
        if a.get("recoverySessionId").is_some()
            && recovery::continuation(db, &p, &a, &member)?.is_none()
        {
            let submitted = source::has_journal(db)? && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM journal.session_commands WHERE session_id=? AND command_id=?
                 AND json_extract(command_json,'$.type')='message.submit' AND json_extract(reply_json,'$.status')='accepted')",
                params![opt(&a, "recoverySessionId"), opt(&a,"id")], |row| row.get::<_,bool>(0))?;
            if a["status"] == "running" && !submitted {
                a.as_object_mut().unwrap().remove("recoveryDeliveryId");
                work::set_status(
                    db,
                    &p,
                    &t,
                    a,
                    "waiting",
                    &json!({"reason":"recovery_reply_unavailable"}),
                )?;
            }
            continue;
        }
        if let Some(sender) =
            opt(&t, "requestedBy").filter(|_| t["opinionFor"].get("messageId").is_none())
        {
            if !enabled_member(db, &p, sender)
                .is_ok_and(|actor| entities::may_delegate(&actor, &member))
            {
                continue;
            }
        }
        let occupied:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE project=? AND member=? AND id!=? AND status='running')",params![p,key,id],|r|r.get(0))?;
        if occupied {
            continue;
        }
        if let Some(s) = opt(&member, "sessionId").filter(|_| t.get("opinionFor").is_none()) {
            if source::has_journal(db)? && db.query_row(
                "SELECT coalesce((SELECT json_extract(payload_json,'$.mode') FROM journal.session_events WHERE session_id=? AND event_type='session.mode.updated' ORDER BY sequence DESC LIMIT 1),'full')='minimal'",
                [s], |r| r.get::<_, bool>(0))? {
                if a["status"] == "running" {
                    // The user switched modes after the lease was issued and before a run started.
                    let status = if a.get("recoverySessionId").is_some() { "waiting" } else { "queued" };
                    work::set_status(db, &p, &t, a, status, &json!({"reason":"session_minimal"}))?;
                }
                continue;
            }
            if source::has_journal(db)? && db.query_row("SELECT EXISTS(SELECT 1 FROM journal.session_events e WHERE session_id=?
                AND event_type='run.started' AND NOT EXISTS(SELECT 1 FROM journal.session_events end
                WHERE end.session_id=e.session_id AND end.run_id=e.run_id AND end.event_type='run.settled'))",[s],|r|r.get::<_,bool>(0))?{continue;}
        }
        // Old templates may contain a vendor alias. Resolve it on the existing attempt
        // before binding, so session creation and message submission use one identity.
        if let Err(error) = model_config::normalize(&mut a["registration"], profiles) {
            work::reject_launch(db, &p, &t, &error.to_string())?;
            continue;
        }
        if a["proposedSessionId"].is_null() {
            a["proposedSessionId"] = json!(format!("session:{}", random_id(db)?));
        }
        if a["proposedRunId"].is_null() {
            a["proposedRunId"] = json!(format!("run:{}", random_id(db)?));
        }
        a["claimUntil"] = json!(now + 45);
        let j = job(db, &p, &t, &a)?;
        if j["sessionId"].is_null() && j["recovery"].is_null() && t["ownerSessionId"].is_string() {
            // Only a Host-proposed, newly allocated Session follows its owner's deletion.
            // Reusing a manually bound Session never acquires its archive.
            a["provisionedSessionId"] = a["proposedSessionId"].clone();
        }
        if let Some(delivery) = j["recovery"]["delivery"].get("deliveryId") {
            a["recoveryDeliveryId"] = delivery.clone();
        }
        work::set_status(db, &p, &t, a, "running", &json!({"source":"native.next"}))?;
        return Ok(json!({"job":j}));
    }
    Ok(json!({"job":null}))
}
pub(super) fn command(db: &Connection, p: &str, action: &str, v: &Value) -> R<Value> {
    if action == "native.fail" {
        let t = work::task(db, p, id(v, "taskId")?)?;
        let a = work::current_attempt(&t)?;
        if a["id"] == v["attemptId"]
            && a.get("recoverySessionId").is_some()
            && recovery::needs_human(db, p, &t, a)?
        {
            return work::task(db, p, id(v, "taskId")?);
        }
    }
    let (t, mut a) = active(db, p, v)?;
    if action == "native.fail" {
        return work::settle(db, p, &t, a, "failed", req(v, "result")?);
    }
    let j = job(db, p, &t, &a)?;
    if action == "native.creation" {
        return Ok(j);
    }
    if action != "native.bind" {
        return fail("Unknown native worker command");
    }
    let s = id(v, "sessionId")?;
    if j["sessionId"]
        .as_str()
        .or_else(|| opt(&j, "proposedSessionId"))
        != Some(s)
        || j["runId"] != v["runId"]
    {
        return fail("Native execution identity mismatch");
    }
    if t.get("opinionFor").is_some() {
        verify_session(db, p, s)?;
    } else {
        entities::bind(db, p, &json!({"memberId":j["memberId"],"sessionId":s}))?;
    }
    if a["sessionId"] == s && a["runId"] == v["runId"] {
        return Ok(t);
    }
    a["sessionId"] = json!(s);
    a["runId"] = v["runId"].clone();
    let task = work::set_status(db, p, &t, a, "running", &json!({"source":"native.bind"}))?;
    source::reconcile_bound(db, p, &task)?;
    work::task(db, p, id(&t, "id")?)
}
pub(crate) async fn create_session(
    ready: ReadyState,
    headers: HeaderMap,
    Json(v): Json<Value>,
) -> Json<ApiResponse> {
    if let Err(e) = crate::local_agent_api::require_session_service(&ready.0.host, &headers) {
        return e;
    }
    let (c, s) = match ready.0.gui.lock() {
        Ok(gui) => (
            gui.paths.catalog_store_path.clone(),
            gui.paths.session_store_path.clone(),
        ),
        Err(_) => return ApiResponse::error("collaboration_store", "Catalog unavailable"),
    };
    let _creating = match id(&v, "attemptId")
        .and_then(|attempt| session_delete::Creation::begin(&c, attempt.to_owned()))
    {
        Ok(guard) => guard,
        Err(e) => return ApiResponse::error("collaboration_native_creation", e.to_string()),
    };
    let job = match tokio::task::spawn_blocking(move || {
        transaction(&c, &s, |db| {
            command(db, id(&v, "projectId")?, "native.creation", &v)
        })
    })
    .await
    {
        Ok(Ok(job)) => job,
        Ok(Err(e)) => return ApiResponse::error("collaboration_native_creation", e.to_string()),
        Err(e) => return ApiResponse::error("collaboration_store", e.to_string()),
    };
    let session = opt(&job, "sessionId")
        .or_else(|| opt(&job, "proposedSessionId"))
        .unwrap_or("");
    if let Ok(gui) = ready.0.gui.lock() {
        if let Some(existing) = gui.conversation_catalog.session(session) {
            return if existing.project_id.as_deref() == opt(&job, "placementProjectId")
                || job["sessionMatchesDomain"] == true
            {
                ApiResponse::ok(json!({"sessionId":session}))
            } else {
                ApiResponse::error(
                    "collaboration_native_creation",
                    "Session belongs to a different project",
                )
            };
        }
    }
    let body = json!({"sessionId":session,"projectId":job["placementProjectId"],"profileId":job["profileId"]});
    let request = match serde_json::from_value(body) {
        Ok(body) => body,
        Err(e) => return ApiResponse::error("collaboration_native_creation", e.to_string()),
    };
    let result = crate::conversation_api::conversation_session_create(ready, Json(request)).await;
    if result.ok {
        ApiResponse::ok(json!({"sessionId":session}))
    } else {
        result
    }
}

/// Reattach real Session actors after service restart. Historical waiting
/// facts retain a coordinator even if its reply arrived before the restart.
pub(super) fn recover(db: &Connection) -> R<Value> {
    source::all_projects(db)?;
    review::recover_wakes(db)?;
    if !source::has_journal(db)? {
        return Ok(json!({"runs":[]}));
    }
    let mut stmt=db.prepare(
        "WITH candidates(project,member,session,run) AS (
            SELECT a.project,t.member,a.session,a.run FROM collab_attempts a
            JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
            WHERE a.status='running' AND json_extract(a.data,'$.registration.kind')='native'
            UNION
            SELECT e.project,e.member,m.session,json_extract(e.payload,'$.runId') FROM collab_events e
            JOIN collab_members m ON m.project=e.project AND m.id=e.member WHERE e.type='member.waiting'
         )
         SELECT DISTINCT c.project,c.member,c.session,c.run FROM candidates c
         JOIN collab_members m ON m.project=c.project AND m.id=c.member AND m.session=c.session
         JOIN journal.session_events started ON started.session_id=c.session AND started.run_id=c.run
            AND started.event_type='run.started'
         WHERE NOT EXISTS(SELECT 1 FROM journal.session_events settled
            WHERE settled.session_id=c.session AND settled.run_id=c.run AND settled.event_type='run.settled')
         ORDER BY c.project,c.session,c.run")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut runs = Vec::new();
    for row in rows {
        let (project, member, session, run) = row?;
        let Ok(current) = enabled_member(db, &project, &member) else {
            continue;
        };
        if current["plannerMandate"] == true && source::require_planner(db, &session, &run).is_err()
        {
            continue;
        }
        runs.push(json!({"sessionId":session,"runId":run}));
    }
    Ok(json!({"runs":runs}))
}
