use super::*;
mod history;
pub(super) use history::attempt_read;
pub(super) use history::member_history;
mod actions;
pub(super) use actions::create_task;
pub(super) use actions::review;
pub(super) use actions::task_action;
mod external_jobs;
pub(crate) use external_jobs::claimed_external;
pub(crate) use external_jobs::external_cancelled;
#[cfg(test)]
pub(crate) use external_jobs::finish_external;
pub(crate) use external_jobs::finish_external_with_release;
pub(crate) use external_jobs::record_external_commands;
pub(crate) use external_jobs::recover_external;
pub(crate) use external_jobs::ExternalJob;
mod settlement;
pub(super) use settlement::publish_result;
pub(super) use settlement::reject_launch;
pub(super) use settlement::settle;
pub(super) use settlement::settle_bound;

pub(super) fn task(db: &Connection, project_id: &str, task_id: &str) -> R<Value> {
    let data = read_json(
        db,
        "SELECT data FROM collab_tasks WHERE project=? AND id=?",
        params![project_id, task_id],
    )?
    .ok_or_else(|| Failure("Unknown project task".into()))?;
    let attempts = json_rows(
        db,
        "SELECT data FROM collab_attempts WHERE project=? AND task=? ORDER BY rowid",
        params![project_id, task_id],
    )?;
    with_attempts(db, project_id, task_id, data, attempts)
}

fn with_attempts(
    db: &Connection,
    project_id: &str,
    task_id: &str,
    mut data: Value,
    mut attempts: Vec<Value>,
) -> R<Value> {
    if let (Some(scope), Some(member)) = (opt(&data, "ownerSessionId"), opt(&data, "memberId")) {
        for attempt in &mut attempts {
            vendor_routes::check_checkpoint_history(
                db, project_id, task_id, scope, member, attempt,
            )?;
        }
    }
    data["attempts"] = Value::Array(attempts);
    Ok(data)
}
pub(super) fn tasks(db: &Connection, project_id: &str) -> R<Vec<Value>> {
    let mut statement = db.prepare("SELECT id FROM collab_tasks WHERE project=? ORDER BY rowid")?;
    let ids = statement.query_map([project_id], |r| r.get::<_, String>(0))?;
    ids.map(|task_id| task(db, project_id, &task_id?)).collect()
}
pub(super) fn scoped_task_ids(
    db: &Connection,
    project_id: &str,
    session: &str,
) -> R<std::collections::BTreeSet<String>> {
    verify_session(db, project_id, session)?;
    let mut statement = db.prepare(include_str!("scoped_task_ids.sql"))?;
    let rows = statement.query_map(params![project_id, session], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(super) fn new_attempt(
    db: &Connection,
    project_id: &str,
    task_id: &str,
    member: &Value,
) -> R<Value> {
    retirement::admit(member)?;
    let options = read_json(db,"SELECT coalesce(json_extract(data,'$.assignmentOptions'),'{}') FROM collab_tasks WHERE project=? AND id=?",params![project_id,task_id])?.unwrap_or_else(||json!({}));
    let current = registration(db, id(member, "registrationId")?)?;
    let mut frozen_registration = member
        .get("registrationDefaults")
        .cloned()
        .unwrap_or_else(|| current.clone());
    frozen_registration.as_object_mut().unwrap().remove("probe");
    frozen_registration["networkAccess"] =
        json!(current["networkAccess"] == true && frozen_registration["networkAccess"] == true);
    let mut sources = json!({"registrationRevision":frozen_registration["revision"],"memberRevision":member["revision"]});
    for key in ["templateId", "templateRevision"] {
        if let Some(value) = member.get(key) {
            sources[key] = value.clone();
        }
    }
    for (field, template) in [("model", "templateModel"), ("effort", "templateEffort")] {
        if let Some(value) = opt(&options, field) {
            if !appointment::accepts(&frozen_registration, field) {
                return fail("Current executor does not accept this assignment option");
            }
            frozen_registration[field] = json!(value);
            sources[field] = json!("attempt");
        } else if let Some(value) = opt(member, field) {
            frozen_registration[field] = json!(value);
            sources[field] = json!("member");
        } else if let Some(value) = opt(member, template) {
            frozen_registration[field] = json!(value);
            sources[field] = json!("template");
        } else {
            sources[field] = json!(if opt(&frozen_registration, field).is_some() {
                "registration"
            } else {
                "runtime"
            });
        }
    }
    if frozen_registration["kind"] == "custom" {
        frozen_registration["args"] = json!(appointment::custom_args(&frozen_registration)?);
    }
    let attempt_id = random_id(db)?;
    let duty_read_only: bool = db.query_row(
        "SELECT json_type(data,'$.ruleId') IS NOT NULL OR json_type(data,'$.opinionFor') IS NOT NULL FROM collab_tasks WHERE project=? AND id=?",
        params![project_id, task_id],
        |r| r.get(0),
    )?;
    let task_owner: Option<String> = db.query_row(
        "SELECT data->>'$.ownerSessionId' FROM collab_tasks WHERE project=? AND id=?",
        params![project_id, task_id],
        |r| r.get(0),
    )?;
    let owner = match task_owner {
        Some(s) => Some(s),
        None => team::owner_session(db, project_id, member_id(member)?)?,
    };
    let workspace = scope_domain::workspace(db, project_id, owner.as_deref())?;
    let frozen = json!({
        "workspaceSnapshot":workspace,
        "dutyReadOnly":duty_read_only,
        "id":attempt_id,"status":"queued","registration":frozen_registration,"registrationRevision":frozen_registration["revision"],
        "memberRevision":member["revision"],"sources":sources,"roleDescription":member["roleDescription"].as_str().unwrap_or("")
    });
    db.execute(
        "INSERT INTO collab_attempts(project,task,id,status,data) VALUES(?,?,?,'queued',?)",
        params![project_id, task_id, attempt_id, frozen.to_string()],
    )?;
    Ok(frozen)
}

pub(super) fn create(
    db: &Connection,
    project_id: &str,
    assignee_id: &str,
    title: &str,
    from: Option<&str>,
    dependencies: &[String],
) -> R<Value> {
    create_from(
        db,
        project_id,
        assignee_id,
        title,
        from,
        dependencies,
        from.unwrap_or("@host"),
        &Value::Null,
    )
}
fn create_from(
    db: &Connection,
    project_id: &str,
    assignee_id: &str,
    title: &str,
    from: Option<&str>,
    dependencies: &[String],
    sender: &str,
    command: &Value,
) -> R<Value> {
    let member = enabled_member(db, project_id, assignee_id)?;
    retirement::admit(&member)?;
    routing::assignable(db, project_id, assignee_id)?;
    let options = appointment::assignment_options(
        &registration(db, id(&member, "registrationId")?)?,
        command,
    )?;
    for dep in dependencies {
        let other = task(db, project_id, dep)?;
        if team::root_for_member(db, project_id, id(&other, "memberId")?)?
            != team::root_for_member(db, project_id, assignee_id)?
        {
            return fail("Task dependency belongs to another conversation");
        }
    }
    let task_id = random_id(db)?;
    let mut data = json!({"id":task_id,"title":title,"memberId":assignee_id,"status":"queued","dependsOn":dependencies});
    if command.get("deliverTo").is_some() || command.get("deliveryMode").is_some() {
        let actor = from
            .map(|key| enabled_member(db, project_id, key))
            .transpose()?;
        direct::configure(db, project_id, actor.as_ref(), &member, command, &mut data)?;
    }
    if command.is_object() {
        let requested = bool_field(command, "requiredForAcceptance", true)?;
        let parent_optional = if let Some(actor) = from {
            db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t
                ON t.project=a.project AND t.id=a.task WHERE a.project=?1 AND t.member=?2
                AND (a.id=?3 OR (a.session=?4 AND a.run=?5)) AND t.data->>'$.requiredForAcceptance'=0)",
                params![project_id,actor,opt(command,"_sourceAttempt"),opt(command,"sessionId"),opt(command,"runId")],|row| row.get::<_,bool>(0))?
        } else {
            false
        };
        data["requiredForAcceptance"] = json!(requested && !parent_optional);
    }
    let references = task_materials::select(db, project_id, from, command)?;
    if !references.is_empty() {
        data["filesystemReferences"] = json!(references);
    }
    let guide = appointment::guide(db, project_id, &member, command, from)?;
    if guide.as_object().is_some_and(|o| !o.is_empty()) {
        data["contactGuide"] = guide;
    }
    if options.as_object().is_some_and(|o| !o.is_empty()) {
        data["assignmentOptions"] = options;
    }
    if let Some(owner) = team::owner_session(db, project_id, assignee_id)? {
        data["ownerSessionId"] = json!(owner);
    }
    if let Some(reviewer) = opt(command, "failureReviewerId") {
        supervision::configure_task(db, project_id, &data, reviewer, from)?;
        data["failureReviewerId"] = json!(reviewer);
    }
    if let Some(who) = from {
        data["requestedBy"] = json!(who);
    }
    db.execute(
        "INSERT INTO collab_tasks VALUES(?,?,?,'queued',?)",
        params![project_id, task_id, assignee_id, data.to_string()],
    )?;
    let attempt = new_attempt(db, project_id, &task_id, &member)?;
    let delivery_id = assign_receipt(db, project_id, id(&attempt, "id")?, sender, assignee_id)?;
    append(
        db,
        project_id,
        "task.created",
        Some(assignee_id),
        Some(&task_id),
        opt(&attempt, "id"),
        &json!({"requestedBy":from,"senderId":sender,"dependsOn":dependencies,"deliveryId":delivery_id,"tags":["assignment"],"title":bus_reader::short(title)}),
    )?;
    task(db, project_id, &task_id)
}
fn assign_receipt(
    db: &Connection,
    project_id: &str,
    attempt: &str,
    sender: &str,
    recipient: &str,
) -> R<String> {
    let receipt = random_id(db)?;
    db.execute("INSERT INTO collab_assignments(project,delivery,attempt,sender,recipient,state) VALUES(?,?,?,?,?,'pending')",params![project_id,receipt,attempt,sender,recipient])?;
    Ok(receipt)
}

pub(super) fn current_attempt(task_data: &Value) -> R<&Value> {
    task_data["attempts"]
        .as_array()
        .and_then(|x| x.last())
        .ok_or_else(|| Failure("Task has no attempt".to_string()))
}
pub(super) fn set_status(
    db: &Connection,
    project_id: &str,
    task_data: &Value,
    mut attempt_data: Value,
    status: &str,
    payload: &Value,
) -> R<Value> {
    let task_id = id(task_data, "id")?;
    let attempt_id = id(&attempt_data, "id")?.to_string();
    let prior_status = attempt_data["status"].clone();
    attempt_data["status"] = json!(status);
    let mut data = task_data.clone();
    data.as_object_mut().unwrap().remove("attempts");
    data["status"] = json!(status);
    if status != "running" {
        data.as_object_mut().unwrap().remove("cancelRequested");
    }
    db.execute(
        "UPDATE collab_attempts SET data=?,status=?,session=?,run=? WHERE project=? AND id=?",
        params![
            attempt_data.to_string(),
            status,
            opt(&attempt_data, "sessionId"),
            opt(&attempt_data, "runId"),
            project_id,
            attempt_id
        ],
    )?;
    db.execute(
        "UPDATE collab_tasks SET data=?,status=? WHERE project=? AND id=?",
        params![data.to_string(), status, project_id, task_id],
    )?;
    let mut change = payload.clone();
    change["fromStatus"] = prior_status;
    append(
        db,
        project_id,
        &format!("attempt.{status}"),
        opt(task_data, "memberId"),
        Some(task_id),
        Some(&attempt_id),
        &change,
    )?;
    task(db, project_id, task_id)
}
pub(super) fn ready(db: &Connection, project_id: &str, task_data: &Value) -> R<bool> {
    if !supervision::triage_admitted(db, project_id, task_data)?
        || !review::admitted(db, project_id, task_data)?
    {
        return Ok(false);
    }
    for dep in strings(task_data, "dependsOn")? {
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE project=? AND id=? AND status='succeeded')",params![project_id,dep],|r|r.get::<_,bool>(0))?{return Ok(false);}
    }
    Ok(true)
}
fn authorized(task_data: &Value, actor: &Value, member: &Value) -> bool {
    task_data["memberId"] == actor["id"]
        || (entities::may_delegate(actor, member)
            && (task_data["requestedBy"] == actor["id"]
                || opt(member, "managerId") == opt(actor, "id")))
}

pub(super) fn assignment(task: &Value, attempt: &Value) -> R<String> {
    let mut prompt = req(task, "title")?.to_owned();
    if task.get("deliverTo").is_some() {
        prompt.push_str("\n\nReturn the conclusion in your final response. The Host sends it to the designated teammate automatically. Do not send a second copy or wait for a reply.");
    }
    if task["inboxWake"] == true {
        prompt.push_str("\n\nThis turn handles the incoming letters. Your standing role is background. Act on work requested in these letters and on outstanding questions in the checkpoint. A receipt, status update or thanks with no request completes this turn on receipt. For those messages, finish quietly. Use facts already supplied when continuing a handoff.");
    }
    appointment::append_guide(&mut prompt, task);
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
