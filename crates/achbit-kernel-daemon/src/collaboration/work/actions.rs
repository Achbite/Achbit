use super::*;

pub(in crate::collaboration) fn task_action(
    db: &Connection,
    project_id: &str,
    action: &str,
    command: &Value,
    requesting_actor: Option<&Value>,
) -> R<Value> {
    if action == "task.create" {
        // The vendor mailbox has no profile catalog. Its frozen choice is validated on native claim.
        return create_task(db, project_id, command, requesting_actor, None);
    }
    let task_data = task(db, project_id, id(command, "taskId")?)?;
    let assigned_member_id = id(&task_data, "memberId")?;
    let target = member(db, project_id, assigned_member_id)?;
    if let Some(actor) = requesting_actor {
        if !authorized(&task_data, actor, &target)
            && !(action == "task.retry"
                && supervision::may_inspect(
                    db,
                    project_id,
                    &task_data,
                    id(command, "attemptId")?,
                    actor,
                )?)
        {
            return fail("Task outside current mandate");
        }
    }
    let mut attempt = current_attempt(&task_data)?.clone();
    let status = req(&attempt, "status")?.to_string();
    if action == "task.cancel" {
        if status == "cancelled" {
            return Ok(task_data);
        }
        if matches!(status.as_str(), "succeeded" | "failed") {
            return fail("Task already settled");
        }
        if status == "running"
            && (attempt["registration"]["kind"] != "native" || opt(&attempt, "runId").is_some())
        {
            if task_data["cancelRequested"] == true {
                return Ok(task_data);
            }
            db.execute("UPDATE collab_tasks SET data=json_set(data,'$.cancelRequested',json('true')) WHERE project=? AND id=?",params![project_id,id(&task_data,"id")?])?;
            append(
                db,
                project_id,
                "task.cancel.requested",
                Some(assigned_member_id),
                opt(&task_data, "id"),
                opt(&attempt, "id"),
                &json!({"senderId":requesting_actor.and_then(|a|opt(a,"id")).unwrap_or("@user")}),
            )?;
            return task(db, project_id, id(&task_data, "id")?);
        }
        return settle(
            db,
            project_id,
            &task_data,
            attempt,
            "cancelled",
            "Cancelled by caller.",
        );
    }
    if action == "task.retry" {
        if task_data.get("opinionFor").is_some() {
            return fail("Request a new independent opinion on the current evidence");
        }
        // Older clients dispatch the revision after recording its decision. A
        // current successor is the successful acknowledgement of that same request.
        if let Some(source) =
            opt(command, "attemptId").filter(|source| opt(&attempt, "revisionOf") == Some(*source))
        {
            let prior = task_data["attempts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| opt(a, "id") == Some(source))
                .unwrap();
            if let Some(actor) = requesting_actor {
                if !review::responsible(db, project_id, &task_data, prior, actor)? {
                    return fail("Only the responsible coordinator may dispatch this revision");
                }
            }
            return Ok(task_data);
        }
        let returned = status == "succeeded" && attempt["review"]["status"] == "revisionRequested";
        if let Some(actor) = requesting_actor.filter(|_| returned) {
            if attempt["id"] != id(command, "attemptId")?
                || !review::responsible(db, project_id, &task_data, &attempt, actor)?
            {
                return fail("Only the responsible coordinator may dispatch this revision");
            }
        } else if let Some(actor) = requesting_actor {
            let expected = id(command, "attemptId")?;
            if attempt["id"] != expected {
                return fail("The referenced attempt is no longer current");
            }
            if status != "failed"
                || !supervision::is_owner(db, project_id, &task_data, member_id(actor)?)?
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
                params![project_id,id(&task_data,"id")?],|r|r.get(0))?;
            if used {
                return fail("A supervisor already retried this task; a user decision is required");
            }
        }
        if opt(command, "attemptId").is_some_and(|expected| attempt["id"] != expected) {
            return fail("The referenced attempt is no longer current");
        }
        if !matches!(status.as_str(), "failed" | "cancelled")
            && attempt["review"]["status"] != "revisionRequested"
        {
            return fail("Only failed, cancelled or returned work can be retried");
        }
        let mut new = new_attempt(
            db,
            project_id,
            id(&task_data, "id")?,
            &enabled_member(db, project_id, assigned_member_id)?,
        )?;
        if let Some(actor) = requesting_actor {
            new["supervisedRetryBy"] = actor["id"].clone();
            new["retryTicket"] = new["id"].clone();
        }
        new[if returned {
            "revisionOf"
        } else if requesting_actor.is_some() {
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
        let sender = requesting_actor
            .and_then(|actor| opt(actor, "id"))
            .unwrap_or("@user");
        let receipt = assign_receipt(db, project_id, id(&new, "id")?, sender, assigned_member_id)?;
        let mut dispatch = json!({"previousAttemptId":attempt["id"],"senderId":sender,"deliveryId":receipt,
            "dispatch":if returned{"revision"}else{"retry"},"tags":["assignment"]});
        if returned {
            dispatch["decisionId"] = attempt["review"]["decisionId"].clone();
        }
        return set_status(db, project_id, &task_data, new, "queued", &dispatch);
    }
    if opt(command, "attemptId") != opt(&attempt, "id") {
        return fail("Attempt is no longer current");
    }
    if task_data.get("opinionFor").is_some() {
        return fail("The isolated native review run owns its binding and settlement");
    }
    if attempt["registration"]["kind"] != "native" {
        return fail("External execution belongs to its driver");
    }
    if action == "task.settle" {
        return settle(
            db,
            project_id,
            &task_data,
            attempt,
            req(command, "outcome")?,
            opt(command, "result").unwrap_or(""),
        );
    }
    if !matches!(action, "task.claim" | "task.bind") {
        return fail("Unsupported task operation");
    }
    enabled_member(db, project_id, assigned_member_id)?;
    if action == "task.claim" && status == "running" {
        return Ok(task_data);
    }
    if (action == "task.claim" && status != "queued")
        || (action == "task.bind" && status != "running")
    {
        return fail("Invalid attempt state");
    }
    if !ready(db, project_id, &task_data)? {
        return fail("Unresolved task dependencies");
    }
    let caller_is_target = target["id"]
        == requesting_actor
            .map(|assigned_member_id| &assigned_member_id["id"])
            .unwrap_or(&Value::Null)
            .clone();
    let session = opt(command, "targetSessionId").or_else(|| {
        if caller_is_target {
            opt(command, "sessionId")
        } else {
            None
        }
    });
    if let Some(s) = session {
        verify_session(db, project_id, s)?;
        if opt(&target, "sessionId") != Some(s) {
            return fail("Execution Session does not match current member binding");
        }
        if opt(&attempt, "sessionId").is_some_and(|prev| prev != s) {
            return fail("Execution Session cannot change");
        }
        attempt["sessionId"] = json!(s);
    }
    if let Some(run) = opt(command, "runId") {
        if opt(&attempt, "sessionId").is_none() {
            return fail("Execution run requires a bound member Session");
        }
        if opt(&attempt, "runId").is_some_and(|prev| prev != run) {
            return fail("Execution run cannot change");
        }
        attempt["runId"] = json!(run);
    }
    if action == "task.bind" && attempt == *current_attempt(&task_data)? {
        return Ok(task_data);
    }
    let result = set_status(
        db,
        project_id,
        &task_data,
        attempt,
        "running",
        &json!({"source":action}),
    )?;
    source::reconcile_bound(db, project_id, &result)?;
    task(db, project_id, id(&task_data, "id")?)
}
/// A delivery decision has its own identity and leaves the execution evidence intact.

pub(in crate::collaboration) fn create_task(
    db: &Connection,
    project_id: &str,
    command: &Value,
    requesting_actor: Option<&Value>,
    profiles: Option<model_config::Profiles<'_>>,
) -> R<Value> {
    let dependencies = strings(command, "dependsOn")?;
    let target = if let Some(actor) = requesting_actor {
        if command.get("member").is_some() && command.get("memberId").is_some() {
            return fail("Choose one assignment recipient");
        }
        let address = req(
            command,
            if command.get("member").is_some() {
                "member"
            } else {
                "memberId"
            },
        )?;
        routing::address(db, project_id, actor, address, None, |assigned_member_id| {
            entities::may_delegate(actor, assigned_member_id)
        })?
    } else {
        let named;
        let member_id = if command.get("member").is_some() {
            named = direct::assignee(db, project_id, command)?;
            member_id(&named)?
        } else {
            id(command, "memberId")?
        };
        if command.get("scopeSessionId").is_some() {
            let session = id(command, "scopeSessionId")?;
            team::require_target(db, project_id, command, member_id)?;
            if !dependencies.is_empty() {
                let owned = scoped_task_ids(db, project_id, session)?;
                if dependencies.iter().any(|id| !owned.contains(id)) {
                    return fail("Dependency is outside this conversation");
                }
            }
        }
        enabled_member(db, project_id, member_id)?
    };
    let mut normalized;
    let command = if let Some(profiles) = profiles.filter(|_| command.get("model").is_some()) {
        normalized = command.clone();
        if registration(db, id(&target, "registrationId")?)?["kind"] == "native" {
            model_config::normalize(&mut normalized, profiles)?;
        }
        &normalized
    } else {
        command
    };
    create_from(
        db,
        project_id,
        member_id(&target)?,
        req(command, "title")?,
        requesting_actor.and_then(|a| opt(a, "id")),
        &dependencies,
        requesting_actor
            .and_then(|a| opt(a, "id"))
            .unwrap_or("@user"),
        command,
    )
}

pub(in crate::collaboration) fn review(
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
    if receipt["classicWaiting"] == true {
        return fail("Classic delivery is waiting for the assigned reviewer");
    }
    if status == "accepted" && receipt["classicHandoffFailed"] == true {
        return fail("Planning handoff failed. Restore the selected team and request a revision before acceptance");
    }
    if actor.is_some()
        && status == "accepted"
        && task_data["classic"]["stage"] == "execute"
        && !receipt["classicReport"].is_object()
    {
        return fail("An independent report for this delivery is required before acceptance");
    }
    if let Some(gate) = opt(&receipt, "opinionStatus") {
        if gate != "ready"
            && (actor.is_some() || (gate == "waiting" && command["takeOver"] != true))
        {
            return fail("Independent opinion pending; inspect the review or explicitly take over");
        }
    }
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
    if task_data["userRequest"].is_object() {
        if let Some(facts) = review::evidence(db, project, &task_data["userRequest"])? {
            if actor.is_some() && receipt["inspectionBasis"] != facts.stamp {
                return fail(
                    "Read this attempt with projectInspect again to verify the current request",
                );
            }
            if status == "accepted" {
                if actor.is_none() && receipt["reviewBasis"] != facts.stamp {
                    return fail("This delivery has no verified decision for the current request");
                }
                if receipt["opinionStatus"] == "ready" && receipt["opinionBasis"] != facts.stamp
                    || receipt["classicReport"].is_object()
                        && receipt["classicReport"]["reviewBasis"] != facts.stamp
                {
                    return fail("The independent report does not cover the current request");
                }
            }
            receipt["reviewBasis"] = facts.stamp;
        } else if actor.is_some()
            || status == "accepted"
                && !review::recorded_basis(&task_data["userRequest"], &receipt["reviewBasis"])
        {
            return fail("The original user request is no longer available for this decision");
        }
    }
    record_decision(db, project, &task_data, receipt, command, actor, status)
}

fn record_decision(
    db: &Connection,
    project: &str,
    task_data: &Value,
    mut receipt: Value,
    command: &Value,
    actor: Option<&Value>,
    status: &str,
) -> R<Value> {
    let decided_by = actor.map_or("@user", |a| a["id"].as_str().unwrap_or(""));
    let task_id = id(task_data, "id")?;
    let attempt = current_attempt(task_data)?;
    let attempt_id = id(attempt, "id")?;
    receipt.as_object_mut().unwrap().remove("classicWaiting");
    receipt["status"] = json!(status);
    receipt["decidedBy"] = json!(decided_by);
    if let Some(note) = opt(command, "note") {
        receipt["note"] = json!(note);
    }
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review',json(?)) WHERE project=? AND task=? AND id=?",
        params![receipt.to_string(),project,task_id,attempt_id])?;
    append(
        db,
        project,
        "attempt.reviewed",
        opt(task_data, "memberId"),
        Some(task_id),
        Some(attempt_id),
        &receipt,
    )?;
    if status == "revisionRequested" {
        return task_action(
            db,
            project,
            "task.retry",
            &json!({"taskId":task_id,"attemptId":attempt_id}),
            actor,
        );
    }
    task(db, project, task_id)
}
