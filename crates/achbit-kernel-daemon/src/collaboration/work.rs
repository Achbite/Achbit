use super::*;

pub(super) fn task(db: &Connection, p: &str, t: &str) -> R<Value> {
    let data = read_json(
        db,
        "SELECT data FROM collab_tasks WHERE project=? AND id=?",
        params![p, t],
    )?
    .ok_or_else(|| Failure("Unknown project task".into()))?;
    let attempts = json_rows(
        db,
        "SELECT data FROM collab_attempts WHERE project=? AND task=? ORDER BY rowid",
        params![p, t],
    )?;
    with_attempts(db, p, t, data, attempts)
}

fn with_attempts(
    db: &Connection,
    p: &str,
    t: &str,
    mut data: Value,
    mut attempts: Vec<Value>,
) -> R<Value> {
    if let (Some(scope), Some(member)) = (opt(&data, "ownerSessionId"), opt(&data, "memberId")) {
        for attempt in &mut attempts {
            vendor_routes::check_checkpoint_history(db, p, t, scope, member, attempt)?;
        }
    }
    data["attempts"] = Value::Array(attempts);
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
/// Join input provenance and timing only for the authorized reader. Neither is
/// passed back through assignment() or CLI prompt assembly.
fn member_history_facts(db: &Connection, p: &str, tasks: &mut [Value]) -> R<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    let mut task_positions = std::collections::HashMap::new();
    let mut attempt_positions = std::collections::HashMap::new();
    for (i, task) in tasks.iter().enumerate() {
        task_positions.insert(id(task, "id")?.to_owned(), i);
        for (j, attempt) in task["attempts"].as_array().unwrap().iter().enumerate() {
            attempt_positions.insert(id(attempt, "id")?.to_owned(), (i, j));
        }
    }
    let ids = serde_json::to_string(&task_positions.keys().collect::<Vec<_>>())?;
    let mut stmt = db.prepare(
        "SELECT task,attempt,type,at,payload->>'$.senderId',payload->>'$.dispatch' FROM collab_events
         WHERE project=?1 AND task IN (SELECT value FROM json_each(?2))
         AND type IN ('task.created','attempt.queued','attempt.running','attempt.waiting','attempt.succeeded','attempt.failed','attempt.cancelled')
         ORDER BY seq",
    )?;
    let mut rows = stmt.query(params![p, ids])?;
    while let Some(row) = rows.next()? {
        let task_id: String = row.get(0)?;
        let i = task_positions[&task_id];
        let event: String = row.get(2)?;
        if event == "task.created" {
            if tasks[i].get("createdAt").is_none() {
                let at: String = row.get(3)?;
                if !at.is_empty() {
                    tasks[i]["createdAt"] = json!(at);
                }
            }
            if let Some(origin) = reader_input_origin(row.get::<_, Option<String>>(4)?.as_deref()) {
                tasks[i]["inputOrigin"] = json!(origin);
            }
            continue;
        }
        let attempt_id: Option<String> = row.get(1)?;
        let Some(&(owner, j)) = attempt_id.as_ref().and_then(|id| attempt_positions.get(id)) else {
            continue;
        };
        if owner != i {
            continue;
        }
        let attempt = &mut tasks[i]["attempts"][j];
        if event == "attempt.queued" {
            if let Some(dispatch @ ("retry" | "revision")) =
                row.get::<_, Option<String>>(5)?.as_deref()
            {
                attempt["readerDispatch"] = json!(dispatch);
                if let Some(origin) =
                    reader_input_origin(row.get::<_, Option<String>>(4)?.as_deref())
                {
                    attempt["readerDispatchOrigin"] = json!(origin);
                }
            }
            continue;
        }
        let field = if event == "attempt.running" {
            "startedAt"
        } else if event.strip_prefix("attempt.") == opt(attempt, "status") {
            "completedAt"
        } else {
            continue;
        };
        if attempt.get(field).is_none() {
            let at: String = row.get(3)?;
            if !at.is_empty() {
                attempt[field] = json!(at);
            }
        }
    }
    Ok(())
}

fn reader_input_origin(sender: Option<&str>) -> Option<&'static str> {
    match sender {
        Some("@user") => Some("user"),
        Some("@host") => Some("system"),
        Some(id) if !id.is_empty() && !id.starts_with('@') => Some("agent"),
        _ => None,
    }
}

pub(super) fn member_history(db: &Connection, p: &str, v: &Value) -> R<Value> {
    let session = id(v, "scopeSessionId")?;
    let member_id = id(v, "memberId")?;
    verify_session(db, p, session)?;
    let page_size = match v.get("limit") {
        None => None,
        Some(value) => Some(
            value
                .as_i64()
                .filter(|n| (1..=80).contains(n))
                .ok_or_else(|| Failure("Invalid member history limit".into()))?,
        ),
    };
    let before = v
        .get("before")
        .map(|cursor| {
            let seq = cursor["createdSequence"]
                .as_i64()
                .filter(|n| *n >= 0)
                .ok_or_else(|| Failure("Invalid member history cursor".into()))?;
            Ok::<_, Failure>((seq, id(cursor, "taskId")?))
        })
        .transpose()?;
    let focus = v
        .get("focusTaskId")
        .map(|_| id(v, "focusTaskId"))
        .transpose()?;
    let known = v
        .get("ifRevision")
        .map(|value| {
            value
                .as_str()
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(|| Failure("Invalid member history revision".into()))
        })
        .transpose()?;
    if page_size.is_none() && (before.is_some() || focus.is_some() || known.is_some())
        || before.is_some() && known.is_some()
    {
        return fail("Invalid member history paging combination");
    }
    let mut task_keys: Vec<(i64, String)>;
    let newest;
    let mut focus_is_owned = false;
    let mut audit = 0_i64;
    if let Some(limit) = page_size {
        let (seq, key) = before.unwrap_or((i64::MAX, ""));
        // Restrict tasks once, inside SQLite. Keep ownership and the page
        // watermark tied to the same snapshot, even for an empty last page.
        let (page, last, includes_focus, revision):(String,Option<String>,bool,i64) = db.query_row(
            concat!("WITH owned AS MATERIALIZED (
                SELECT t.id,t.rowid AS pos FROM collab_tasks t WHERE t.project=?1 AND t.member=?3 AND t.id IN (",
                include_str!("scoped_task_ids.sql"),
                ")), page AS (
                   SELECT id,birth FROM (
                       SELECT id,ifnull((SELECT min(e.seq) FROM collab_events e
                           WHERE e.project=?1 AND e.task=o.id AND e.type='task.created'),0) AS birth
                       FROM owned o
                   ) WHERE (birth,id)<(?4,?5) ORDER BY birth DESC,id DESC LIMIT ?6
                )
                SELECT (SELECT json_group_array(json_array(birth,id)) FROM page),
                    (SELECT id FROM owned ORDER BY pos DESC LIMIT 1),
                    EXISTS(SELECT 1 FROM owned WHERE id=?7),
                    (SELECT ifnull(max(e.seq),0) FROM collab_events e
                     WHERE e.project=?1 AND e.task IN (SELECT id FROM owned))"),
            params![p,session,member_id,seq,key,limit+1,focus],
            |row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))
        )?;
        task_keys = serde_json::from_str(&page)?;
        newest = last;
        focus_is_owned = includes_focus;
        audit = revision;
    } else {
        let mut st = db.prepare(concat!(
            "SELECT id FROM collab_tasks WHERE project=?1 AND member=?3 AND id IN (",
            include_str!("scoped_task_ids.sql"),
            ") ORDER BY rowid"
        ))?;
        task_keys = st
            .query_map(params![p, session, member_id], |r| Ok((0, r.get(0)?)))?
            .collect::<Result<_, _>>()?;
        newest = task_keys.last().map(|(_, id)| id.clone());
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
    } else if let Some(key) = newest {
        // A legacy member may have been reassigned; do not reveal its new profile.
        let snapshot = task(db, p, &key)?;
        let attempt = current_attempt(&snapshot)?;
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
    let mut reply = json!({"projectId":p,"sessionId":session,"member":profile,"tasks":[],"throughSequence":through});
    let mut records = std::collections::HashMap::<String, Vec<String>>::new();
    if let Some(limit) = page_size {
        use sha2::{Digest, Sha256};
        // The raw rows already needed for the revision are also the source
        // of the page. Decode only after a change and never reread each task.
        let ids = serde_json::to_string(
            &task_keys
                .iter()
                .take(limit as usize)
                .map(|(_, id)| id.as_str())
                .chain(focus.filter(|_| focus_is_owned))
                .collect::<Vec<_>>(),
        )?;
        let mut stmt=db.prepare("SELECT id,NULL,data FROM collab_tasks WHERE project=?1 AND id IN (SELECT value FROM json_each(?2))
            UNION ALL SELECT task,rowid,data FROM collab_attempts WHERE project=?1 AND task IN (SELECT value FROM json_each(?2))
            ORDER BY 1,2")?;
        let mut rows = stmt.query(params![p, ids])?;
        while let Some(row) = rows.next()? {
            records.entry(row.get(0)?).or_default().push(row.get(2)?);
        }
        let mut revision_sources: Vec<_> = records.values().flatten().collect();
        revision_sources.sort_unstable();
        let source = serde_json::to_vec(&(
            p,
            session,
            member_id,
            &profile,
            audit,
            &task_keys,
            &revision_sources,
            focus,
        ))?;
        let revision = format!("{:x}", Sha256::digest(source));
        let unchanged = known == Some(revision.as_str());
        reply["revision"] = json!(revision);
        reply["unchanged"] = json!(unchanged);
        reply["nextBefore"] = Value::Null;
        if unchanged {
            return Ok(reply);
        }
        let has_earlier = task_keys.len() > limit as usize;
        task_keys.truncate(limit as usize);
        if let Some((seq, id)) = task_keys.last().filter(|_| has_earlier) {
            reply["nextBefore"] = json!({"createdSequence":seq,"taskId":id});
        }
        task_keys.reverse();
    }
    let load = |key: &str| -> R<Value> {
        if page_size.is_none() {
            return task(db, p, key);
        }
        let (data, attempts) = records
            .get(key)
            .and_then(|r| r.split_first())
            .ok_or_else(|| Failure("Unknown project task".into()))?;
        with_attempts(
            db,
            p,
            key,
            serde_json::from_str(data)?,
            attempts
                .iter()
                .map(|a| serde_json::from_str(a))
                .collect::<Result<_, _>>()?,
        )
    };
    let mut tasks = task_keys
        .iter()
        .map(|(_, key)| load(key))
        .collect::<R<Vec<_>>>()?;
    let separate_focus =
        focus.filter(|id| focus_is_owned && !task_keys.iter().any(|(_, key)| key == id));
    if let Some(key) = separate_focus {
        tasks.push(load(key)?);
    }
    member_history_facts(db, p, &mut tasks)?;
    if separate_focus.is_some() {
        reply["focusedTask"] = tasks.pop().expect("focus was appended");
    }
    reply["tasks"] = Value::Array(tasks);
    Ok(reply)
}
pub(super) fn new_attempt(db: &Connection, p: &str, t: &str, member: &Value) -> R<Value> {
    retirement::admit(member)?;
    let options = read_json(db,"SELECT coalesce(json_extract(data,'$.assignmentOptions'),'{}') FROM collab_tasks WHERE project=? AND id=?",params![p,t])?.unwrap_or_else(||json!({}));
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
        if let Some(value) = opt(&options, field) {
            if !appointment::accepts(&reg, field) {
                return fail("Current executor does not accept this assignment option");
            }
            reg[field] = json!(value);
            sources[field] = json!("attempt");
        } else if let Some(value) = opt(member, field) {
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
    if reg["kind"] == "custom" {
        reg["args"] = json!(appointment::custom_args(&reg)?);
    }
    let aid = random_id(db)?;
    let duty_read_only: bool = db.query_row(
        "SELECT json_type(data,'$.ruleId') IS NOT NULL OR json_type(data,'$.opinionFor') IS NOT NULL FROM collab_tasks WHERE project=? AND id=?",
        params![p, t],
        |r| r.get(0),
    )?;
    let task_owner: Option<String> = db.query_row(
        "SELECT data->>'$.ownerSessionId' FROM collab_tasks WHERE project=? AND id=?",
        params![p, t],
        |r| r.get(0),
    )?;
    let owner = match task_owner {
        Some(s) => Some(s),
        None => team::owner_session(db, p, member_id(member)?)?,
    };
    let workspace = scope_domain::workspace(db, p, owner.as_deref())?;
    let frozen = json!({
        "workspaceSnapshot":workspace,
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
    create_from(
        db,
        p,
        m,
        title,
        from,
        deps,
        from.unwrap_or("@host"),
        &Value::Null,
    )
}
fn create_from(
    db: &Connection,
    p: &str,
    m: &str,
    title: &str,
    from: Option<&str>,
    deps: &[String],
    sender: &str,
    command: &Value,
) -> R<Value> {
    let member = enabled_member(db, p, m)?;
    retirement::admit(&member)?;
    routing::assignable(db, p, m)?;
    let options = appointment::assignment_options(
        &registration(db, id(&member, "registrationId")?)?,
        command,
    )?;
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
    if command.is_object() {
        let requested = bool_field(command, "requiredForAcceptance", true)?;
        let parent_optional = if let Some(actor) = from {
            db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t
                ON t.project=a.project AND t.id=a.task WHERE a.project=?1 AND t.member=?2
                AND (a.id=?3 OR (a.session=?4 AND a.run=?5)) AND t.data->>'$.requiredForAcceptance'=0)",
                params![p,actor,opt(command,"_sourceAttempt"),opt(command,"sessionId"),opt(command,"runId")],|row| row.get::<_,bool>(0))?
        } else {
            false
        };
        data["requiredForAcceptance"] = json!(requested && !parent_optional);
    }
    let references = task_materials::select(db, p, from, command)?;
    if !references.is_empty() {
        data["filesystemReferences"] = json!(references);
    }
    let guide = appointment::guide(db, p, &member, command, from)?;
    if guide.as_object().is_some_and(|o| !o.is_empty()) {
        data["contactGuide"] = guide;
    }
    if options.as_object().is_some_and(|o| !o.is_empty()) {
        data["assignmentOptions"] = options;
    }
    if let Some(owner) = team::owner_session(db, p, m)? {
        data["ownerSessionId"] = json!(owner);
    }
    if let Some(reviewer) = opt(command, "failureReviewerId") {
        supervision::configure_task(db, p, &data, reviewer, from)?;
        data["failureReviewerId"] = json!(reviewer);
    }
    if let Some(who) = from {
        data["requestedBy"] = json!(who);
    }
    db.execute(
        "INSERT INTO collab_tasks VALUES(?,?,?,'queued',?)",
        params![p, t, m, data.to_string()],
    )?;
    let attempt = new_attempt(db, p, &t, &member)?;
    let delivery_id = assign_receipt(db, p, id(&attempt, "id")?, sender, m)?;
    append(
        db,
        p,
        "task.created",
        Some(m),
        Some(&t),
        opt(&attempt, "id"),
        &json!({"requestedBy":from,"senderId":sender,"dependsOn":deps,"deliveryId":delivery_id,"tags":["assignment"],"title":bus_reader::short(title)}),
    )?;
    task(db, p, &t)
}
fn assign_receipt(
    db: &Connection,
    p: &str,
    attempt: &str,
    sender: &str,
    recipient: &str,
) -> R<String> {
    let receipt = random_id(db)?;
    db.execute("INSERT INTO collab_assignments(project,delivery,attempt,sender,recipient,state) VALUES(?,?,?,?,?,'pending')",params![p,receipt,attempt,sender,recipient])?;
    Ok(receipt)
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
    let aid = id(v, "attemptId")?;
    let mut original_return_only = false;
    if let Some(a) = actor {
        let sender = id(&t, "memberId")?;
        if !authorized(&t, a, &member(db, p, sender)?) {
            if !supervision::may_inspect(db, p, &t, aid, a)?
                && !terminal::retired_return(db, p, aid, sender, member_id(a)?)?
            {
                return fail("Task outside current mandate");
            }
            original_return_only = true;
        }
    }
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
        if original_return_only {
            receipt["task"]["attempts"] = json!([receipt["attempt"].clone()]);
        } else if matches!(
            opt(&a["registration"], "kind"),
            Some("codex" | "dsh" | "pi")
        ) {
            receipt["vendorInputStatus"] = vendor_inputs::status_counts(db, p, aid)?;
            receipt["recentReturnedVendorInputs"] =
                json!(vendor_inputs::recent_returned(db, p, aid)?);
        }
        let responsible = review::responsible(db, p, &t, a, who)?;
        if responsible {
            let receipts = mail::review_receipts(db, p, &t, aid)?;
            if !receipts.is_empty() {
                receipt["consultationReceipts"] = json!(receipts);
            }
        }
        if responsible || supervision::may_inspect(db, p, &t, aid, who)? {
            if let Some(text) = review::request_text(db, p, &t["userRequest"])? {
                receipt["userRequest"] = json!({"source":t["userRequest"],"text":text});
            }
        }
        model_view::task(&mut receipt["task"]);
        model_view::attempt(&mut receipt["attempt"]);
        return Ok(receipt);
    }
    let before = match v.get("beforeActivitySequence") {
        None => i64::MAX,
        Some(value) => value
            .as_i64()
            .filter(|s| *s > 0 && v.get("afterActivityCursor").is_none())
            .ok_or_else(|| Failure("Invalid earlier activity boundary".into()))?,
    };
    let mail_before = match v.get("beforeCommunicationSequence") {
        None => i64::MAX,
        Some(boundary) => boundary
            .as_i64()
            .filter(|n| {
                *n > 0
                    && v.get("scopeSessionId").is_some()
                    && v.get("afterActivityCursor").is_none()
                    && v.get("beforeActivitySequence").is_none()
            })
            .ok_or_else(|| Failure("Invalid earlier communication boundary".into()))?,
    };
    let mail = if let Some(scope) = opt(v, "scopeSessionId").filter(|_| before == i64::MAX) {
        Some(attempt_mail::read(
            db,
            p,
            scope,
            id(&t, "memberId")?,
            id(&t, "id")?,
            a,
            mail_before,
        )?)
    } else {
        None
    };
    if v.get("beforeCommunicationSequence").is_some() {
        let (rows, next) =
            mail.ok_or_else(|| Failure("Member mail requires a scoped reader".into()))?;
        return Ok(
            json!({"task":t,"attempt":a,"communications":rows,"nextBeforeCommunicationSequence":next}),
        );
    }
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
    let approvals = if v.get("scopeSessionId").is_some() {
        file_approval::history(db, p, aid)?
    } else {
        Vec::new()
    };
    let questions = if v.get("scopeSessionId").is_some() {
        vendor_inputs::history(db, p, aid)?
    } else {
        Vec::new()
    };
    let cursor = format!(
        "{:x}:{}",
        Sha256::digest(serde_json::to_vec(&(
            &t, &activity, &approvals, &mail, &questions
        ))?),
        latest
    );
    let mut receipt = json!({"task":t,"attempt":a,"activity":activity,"fileApprovals":approvals,"vendorInputs":questions,
        "activityCursor":cursor,"nextBeforeActivitySequence":more});
    if let Some((rows, next)) = mail {
        receipt["communications"] = json!(rows);
        receipt["nextBeforeCommunicationSequence"] = json!(next);
    }
    Ok(receipt)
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
            routing::address(db, p, actor, address, None, |m| {
                entities::may_delegate(actor, m)
            })?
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
            v,
        );
    }
    let t = task(db, p, id(v, "taskId")?)?;
    let m = id(&t, "memberId")?;
    let target = member(db, p, m)?;
    if let Some(a) = who {
        if !authorized(&t, a, &target)
            && !(action == "task.retry"
                && supervision::may_inspect(db, p, &t, id(v, "attemptId")?, a)?)
        {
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
        // Older clients dispatch the revision after recording its decision. A
        // current successor is the successful acknowledgement of that same request.
        if let Some(source) =
            opt(v, "attemptId").filter(|source| opt(&attempt, "revisionOf") == Some(*source))
        {
            let prior = t["attempts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| opt(a, "id") == Some(source))
                .unwrap();
            if let Some(actor) = who {
                if !review::responsible(db, p, &t, prior, actor)? {
                    return fail("Only the responsible coordinator may dispatch this revision");
                }
            }
            return Ok(t);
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
        let sender = who.and_then(|actor| opt(actor, "id")).unwrap_or("@user");
        let receipt = assign_receipt(db, p, id(&new, "id")?, sender, m)?;
        let mut dispatch = json!({"previousAttemptId":attempt["id"],"senderId":sender,"deliveryId":receipt,
            "dispatch":if returned{"revision"}else{"retry"},"tags":["assignment"]});
        if returned {
            dispatch["decisionId"] = attempt["review"]["decisionId"].clone();
        }
        return set_status(db, p, &t, new, "queued", &dispatch);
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

/// Direct and review-gated outcomes use the same result reference and the same exact wait keys.
pub(super) fn publish_result(db: &Connection, p: &str, task: &Value) -> R<()> {
    let current = current_attempt(task)?;
    let aid = id(current, "id")?;
    let tid = id(task, "id")?;
    let member = id(task, "memberId")?;
    let original = opt(task, "requestedBy");
    let retry_by = opt(current, "supervisedRetryBy").filter(|m| Some(*m) != original);
    let reviewer =
        opt(&current["review"], "ownerId").filter(|m| Some(*m) != original && Some(*m) != retry_by);
    for recipient in [original, retry_by, reviewer].into_iter().flatten() {
        let published:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
            WHERE d.project=? AND d.recipient=? AND e.task=? AND e.attempt=? AND e.type='message.sent' AND e.payload->>'$.type'='task.result')",params![p,recipient,tid,aid],|r|r.get(0))?;
        if published {
            continue;
        }
        let authorized = if Some(recipient) == original
            && terminal::retired_return(db, p, aid, member, recipient)?
        {
            true
        } else if let (Ok(sender), Ok(target)) = (
            enabled_member(db, p, member),
            enabled_member(db, p, recipient),
        ) {
            entities::related(&sender, &target)
                && (Some(recipient) == original || supervision::is_owner(db, p, task, recipient)?)
        } else {
            false
        };
        if authorized {
            supervision::deliver_result(
                db,
                p,
                task,
                aid,
                recipient,
                req(current, "status")?,
                current["result"].as_str().unwrap_or(""),
                false,
            )?;
        }
    }
    Ok(())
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
        && t.get("supervises").is_none()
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
    terminal::freeze(db, p, &finished, &attempt_id)?;
    let hold =
        if outcome == "succeeded" && current_attempt(&finished)?["review"]["status"] == "pending" {
            opinion::start_configured(db, p, &finished)?
        } else {
            false
        };
    let stale_opinion = opinion::complete_configured(db, p, t, outcome)?;
    if outcome == "failed" && t.get("opinionFor").is_none() {
        supervision::assign(db, p, t, &attempt_id, result)?;
    } else if !hold && !stale_opinion {
        publish_result(db, p, &finished)?;
    }
    gate::settled(db, p, t, &attempt_id, outcome, result)?;
    file_approval::end_attempt(db, p, &attempt_id)?;
    vendor_inputs::end_attempt(db, p, &attempt_id)?;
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
    retirement::advance(db, p, id(t, "memberId")?)?;
    if outcome == "failed" || hold {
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
    pub(crate) inbox_wake: bool,
    pub(crate) owner_session: Option<String>,
    pub(crate) project_id: String,
    pub(crate) member_id: String,
    pub(crate) task_id: String,
    pub(crate) attempt_id: String,
    pub(crate) registration_id: String,
    pub(crate) storage_key: String,
    pub(crate) account_profile: String,
    pub(crate) kind: String,
    pub(crate) provider_profile: Option<String>,
    pub(crate) expected_endpoint: Option<String>,
    pub(crate) official_subagents: Option<bool>,
    pub(crate) transport: String,
    pub(crate) args: Vec<String>,
    pub(crate) timeout_ms: u64,
    pub(crate) executable: String,
    pub(crate) model: String,
    pub(crate) effort: String,
    pub(crate) prompt: String,
    pub(crate) workspace: PathBuf,
    pub(crate) reference_paths: Vec<PathBuf>,
    pub(crate) network_access: bool,
    pub(crate) vendor_execution: bool,
    pub(crate) revision: i64,
}
pub(super) fn assignment(task: &Value, attempt: &Value) -> R<String> {
    let mut prompt = req(task, "title")?.to_owned();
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
pub(crate) fn claimed_external(c: &FsPath, s: &FsPath) -> Result<Option<ExternalJob>, String> {
    transaction(c, s, claim_external_job).map_err(|e| e.to_string())
}

fn claim_external_job(db: &Transaction<'_>) -> R<Option<ExternalJob>> {
    source::all_projects(db)?;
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
        // A resumed inbox task has already acknowledged its original input.
        // Revalidate the reply to its checkpoint before admitting the continuation.
        let accepted = if let Some(delivery) = opt(&a, "acceptedReplyDeliveryId") {
            let found = mail::accepted_answer(db, &p, &t, id(&a, "replyTo")?, Some(delivery))?;
            if found.is_none() {
                set_status(
                    db,
                    &p,
                    &t,
                    a.clone(),
                    "waiting",
                    &json!({"reason":"Previous answer no longer available"}),
                )?;
                continue;
            }
            found
        } else {
            None
        };
        if a["checkpoint"].is_string() && accepted.is_none() {
            let replies = mail::resume_deliveries(db, &p, &mem, &a)?;
            if !external_inbox::reserve_checkpoint(db, &p, &tid, id(&a, "id")?, &replies)? {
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
        }
        let admitted = if accepted.is_some() {
            t["inboxWake"] != true || supervision::planner_mandate(db, &mem)?
        } else {
            external_inbox::admitted(db, &p, &t, &mem)?
        };
        if !admitted {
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
        let workspace = match a.get("workspaceSnapshot") {
            Some(snapshot) => snapshot.clone(),
            None => scope_domain::workspace(db, &p, opt(&t, "ownerSessionId"))?,
        };
        let root = opt(&workspace, "cwd").map(String::from);
        let base = id(reg, "id")?;
        let mut prompt = String::new();
        if let Some(role) = opt(&a, "roleDescription") {
            prompt.push_str(role);
            prompt.push_str("\n\n");
        }
        prompt.push_str(&assignment(&t, &a)?);
        let choices = vendor_inputs::confirmed_choices(db, &p, &t, reg)?;
        if !choices.is_empty() {
            prompt.push_str("\n\nYour confirmed user choices for this order, in chronological order. Use them in this task unless the user requests a change:\n");
            prompt.push_str(&json!(choices).to_string());
        }
        prompt.push_str(&supervision::external_experience(db, &p, &t)?);
        let materials = task_materials::external_paths(db, &p, &t);
        let materials = match materials {
            Ok(items) => items,
            Err(error) => {
                settle(db, &p, &t, a.clone(), "failed", &error.to_string())?;
                continue;
            }
        };
        if !materials.is_empty() {
            let manifest: Vec<Value> = materials.iter().map(|(item,path)| json!({
                "referenceId":item["referenceId"],"kind":item["kind"],"name":item["displayName"],"path":path
            })).collect();
            prompt.push_str("\n\nRead the resources selected for this assignment: ");
            prompt.push_str(&json!(manifest).to_string());
        }
        if let Some(checkpoint) = opt(&a, "checkpoint") {
            prompt.push_str("\n\nResume this task from its saved checkpoint:\n");
            prompt.push_str(checkpoint);
            if a["handoffDeliveryId"].is_string() {
                prompt.push_str("\nA new peer handoff for this order resumed your formal assignment. Read the incoming work and finish this assignment if its requirements are met. The earlier reply remains a separate dependency if you still need it.");
            }
            if let Some(answer) = accepted {
                prompt.push_str(
                    "\nPreviously acknowledged answer to this checkpoint in this task:\n",
                );
                prompt.push_str(&model_message(&answer).to_string());
            }
        }
        let mut running = a.clone();
        if root.is_some() {
            running["externalProcessRelease"] = json!("pending");
        }
        set_status(
            db,
            &p,
            &t,
            running,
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
        let vendor_execution = cfg!(target_os = "macos")
            && owner_session.is_some()
            && reg["executionMode"] == "vendor";
        if owner_session.is_some() && req(reg, "kind")? != "custom" {
            prompt.push_str(concat!(
                "\n\nFor text and mailbox assignments, the assignment, incoming messages and checkpoint supply your working materials. ",
                "Use project_mailbox with member.contacts to find teammates, message.send for handoffs and message.wait for a needed reply. ",
                "Keep drafts, checklists, edits and reviews in the message text. Use workspace tools only for requested file work or attached files. ",
                "For text-only work, skip directory listings, file reads and writes, and shell commands, including on a resumed turn."
            ));
            prompt.push_str(if vendor_execution {
                "\n\nProject workspace: "
            } else {
                "\n\nProject workspace (read-only): "
            });
            prompt.push_str(&root);
        }
        return Ok(Some(ExternalJob {
            inbox_wake: t["inboxWake"] == true,
            owner_session,
            project_id: p,
            member_id: m.to_owned(),
            task_id: tid,
            attempt_id: id(&a, "id")?.into(),
            registration_id: base.into(),
            storage_key: crate::external_agent::registration_storage_key(reg).map_err(Failure)?,
            account_profile: opt(reg, "accountProfile").unwrap_or("managed").into(),
            kind: req(reg, "kind")?.into(),
            provider_profile: opt(reg, "providerProfile").map(str::to_owned),
            expected_endpoint: opt(reg, "expectedEndpoint").map(str::to_owned),
            official_subagents: opt(reg, "officialSubagents").map(|s| s == "allowed"),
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
            reference_paths: materials.into_iter().map(|(_, path)| path).collect(),
            network_access: reg["networkAccess"] == true,
            vendor_execution,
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

#[cfg(test)]
pub(crate) fn finish_external(
    c: &FsPath,
    s: &FsPath,
    j: &ExternalJob,
    outcome: &str,
    result: &str,
) -> Result<(), String> {
    finish_external_with_release(c, s, j, outcome, result, true)
}

pub(crate) fn finish_external_with_release(
    c: &FsPath,
    s: &FsPath,
    j: &ExternalJob,
    outcome: &str,
    result: &str,
    released: bool,
) -> Result<(), String> {
    transaction(c, s, |db| {
        // A parked or superseded attempt keeps its logical status. Its worker
        // still owns process teardown and settles that receipt on this attempt.
        let status: Option<String> = db
            .query_row(
                "SELECT status FROM collab_attempts WHERE project=?1 AND task=?2 AND id=?3",
                params![j.project_id, j.task_id, j.attempt_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(status) = status else {
            return Ok(());
        };
        let updated = db.execute(
            "UPDATE collab_attempts SET data=json_set(data,'$.externalProcessRelease',?1)
            WHERE project=?2 AND task=?3 AND id=?4 AND data->>'$.externalProcessRelease'='pending'",
            params![
                if released { "released" } else { "unconfirmed" },
                j.project_id,
                j.task_id,
                j.attempt_id
            ],
        )?;
        if status != "running" {
            if updated != 0 && released {
                retirement::advance(db, &j.project_id, &j.member_id)?;
            }
            return Ok(());
        }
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
