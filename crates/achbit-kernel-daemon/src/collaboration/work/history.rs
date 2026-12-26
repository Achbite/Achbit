use super::*;

/// Join input provenance and timing only for the authorized reader. Neither is
/// passed back through assignment() or CLI prompt assembly.
fn member_history_facts(db: &Connection, project_id: &str, tasks: &mut [Value]) -> R<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    let mut task_positions = std::collections::HashMap::new();
    let mut attempt_positions = std::collections::HashMap::new();
    for (task_index, task) in tasks.iter().enumerate() {
        task_positions.insert(id(task, "id")?.to_owned(), task_index);
        for (attempt_index, attempt) in task["attempts"].as_array().unwrap().iter().enumerate() {
            attempt_positions.insert(id(attempt, "id")?.to_owned(), (task_index, attempt_index));
        }
    }
    let ids = serde_json::to_string(&task_positions.keys().collect::<Vec<_>>())?;
    let mut stmt = db.prepare(
        "SELECT task,attempt,type,at,payload->>'$.senderId',payload->>'$.dispatch' FROM collab_events
         WHERE project=?1 AND task IN (SELECT value FROM json_each(?2))
         AND type IN ('task.created','attempt.queued','attempt.running','attempt.waiting','attempt.succeeded','attempt.failed','attempt.cancelled')
         ORDER BY seq",
    )?;
    let mut rows = stmt.query(params![project_id, ids])?;
    while let Some(row) = rows.next()? {
        let task_id: String = row.get(0)?;
        let task_index = task_positions[&task_id];
        let event: String = row.get(2)?;
        if event == "task.created" {
            if tasks[task_index].get("createdAt").is_none() {
                let at: String = row.get(3)?;
                if !at.is_empty() {
                    tasks[task_index]["createdAt"] = json!(at);
                }
            }
            if let Some(origin) = reader_input_origin(row.get::<_, Option<String>>(4)?.as_deref()) {
                tasks[task_index]["inputOrigin"] = json!(origin);
            }
            continue;
        }
        let attempt_id: Option<String> = row.get(1)?;
        let Some(&(owner, attempt_index)) =
            attempt_id.as_ref().and_then(|id| attempt_positions.get(id))
        else {
            continue;
        };
        if owner != task_index {
            continue;
        }
        let attempt = &mut tasks[task_index]["attempts"][attempt_index];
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

pub(in crate::collaboration) fn member_history(
    db: &Connection,
    project_id: &str,
    query: &Value,
) -> R<Value> {
    let session = id(query, "scopeSessionId")?;
    let member_id = id(query, "memberId")?;
    verify_session(db, project_id, session)?;
    let page_size = match query.get("limit") {
        None => None,
        Some(value) => Some(
            value
                .as_i64()
                .filter(|n| (1..=80).contains(n))
                .ok_or_else(|| Failure("Invalid member history limit".into()))?,
        ),
    };
    let before = query
        .get("before")
        .map(|cursor| {
            let seq = cursor["createdSequence"]
                .as_i64()
                .filter(|n| *n >= 0)
                .ok_or_else(|| Failure("Invalid member history cursor".into()))?;
            Ok::<_, Failure>((seq, id(cursor, "taskId")?))
        })
        .transpose()?;
    let focus = query
        .get("focusTaskId")
        .map(|_| id(query, "focusTaskId"))
        .transpose()?;
    let known = query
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
                include_str!("../scoped_task_ids.sql"),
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
            params![project_id,session,member_id,seq,key,limit+1,focus],
            |row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))
        )?;
        task_keys = serde_json::from_str(&page)?;
        newest = last;
        focus_is_owned = includes_focus;
        audit = revision;
    } else {
        let mut statement = db.prepare(concat!(
            "SELECT id FROM collab_tasks WHERE project=?1 AND member=?3 AND id IN (",
            include_str!("../scoped_task_ids.sql"),
            ") ORDER BY rowid"
        ))?;
        task_keys = statement
            .query_map(params![project_id, session, member_id], |r| {
                Ok((0, r.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        newest = task_keys.last().map(|(_, id)| id.clone());
    }
    let root = team::root_for_member(db, project_id, member_id)?;
    let in_team = if let Some(root) = root {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_members WHERE project=? AND id=? AND session=?)",
            params![project_id, root, session],
            |row| row.get::<_, bool>(0),
        )?
    } else {
        false
    };
    let profile = if in_team {
        member(db, project_id, member_id)?
    } else if let Some(key) = newest {
        // A legacy member may have been reassigned; do not reveal its new profile.
        let snapshot = task(db, project_id, &key)?;
        let attempt = current_attempt(&snapshot)?;
        json!({"id":member_id,"name":member_id,"historical":true,"registrationId":attempt["registration"]["id"],
            "registrationDefaults":attempt["registration"],"roleDescription":attempt["roleDescription"]})
    } else {
        return fail("Member is outside this session's history");
    };
    let through: i64 = db.query_row(
        "SELECT coalesce(max(seq),0) FROM collab_session_bus WHERE project=? AND session=?",
        params![project_id, session],
        |row| row.get(0),
    )?;
    let mut reply = json!({"projectId":project_id,"sessionId":session,"member":profile,"tasks":[],"throughSequence":through});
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
        let mut rows = stmt.query(params![project_id, ids])?;
        while let Some(row) = rows.next()? {
            records.entry(row.get(0)?).or_default().push(row.get(2)?);
        }
        let mut revision_sources: Vec<_> = records.values().flatten().collect();
        revision_sources.sort_unstable();
        let source = serde_json::to_vec(&(
            project_id,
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
            return task(db, project_id, key);
        }
        let (data, attempts) = records
            .get(key)
            .and_then(|r| r.split_first())
            .ok_or_else(|| Failure("Unknown project task".into()))?;
        with_attempts(
            db,
            project_id,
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
    member_history_facts(db, project_id, &mut tasks)?;
    if separate_focus.is_some() {
        reply["focusedTask"] = tasks.pop().expect("focus was appended");
    }
    reply["tasks"] = Value::Array(tasks);
    Ok(reply)
}

/// A mailbox acknowledgement only proves receipt. Expose the outcome of a
/// separate inbox run only if this viewer can also inspect that specific work.
fn direct_delivery(
    db: &Connection,
    p: &str,
    source: &Value,
    attempt: &Value,
    viewer: &Value,
) -> R<Value> {
    let mut result = direct::receipt(db, p, source, attempt)?;
    let Some(Value::String(wake)) = result.as_object_mut().unwrap().remove("wakeTaskId") else {
        return Ok(result);
    };
    let Some(task) = read_json(
        db,
        "SELECT data FROM collab_tasks WHERE project=? AND id=? AND member=?",
        params![p, wake, id(source, "deliverTo")?],
    )?
    else {
        return Ok(result);
    };
    if task["inboxWake"] != true
        || task["userRequest"] != source["userRequest"]
        || task["ownerSessionId"] != source["ownerSessionId"]
        || !enabled_member(db, p, id(source, "deliverTo")?)
            .is_ok_and(|target| authorized(&task, viewer, &target))
    {
        return Ok(result);
    }
    // Do not attribute a later retry, or another letter's successful run, to this delivery.
    let info = read_json(
        db,
        "SELECT json_object('taskId',a.task,'attemptId',a.id,'status',a.status,
          'result',substr(a.data->>'$.result',1,1024),'truncated',length(a.data->>'$.result')>1024)
         FROM collab_attempts a WHERE a.project=?1 AND a.task=?2 AND (
           (a.status IN ('queued','running','waiting') AND ?3='delivered')
           OR EXISTS(SELECT 1 FROM collab_events e WHERE e.project=a.project AND e.task=a.task
             AND e.attempt=a.id AND e.type IN ('message.acknowledged','message.external.accepted')
             AND e.payload->>'$.deliveryId'=?4))
         ORDER BY a.rowid DESC LIMIT 1",
        params![p, wake, opt(&result, "status"), opt(&result, "deliveryId")],
    )?;
    if let Some(mut info) = info {
        if info["truncated"] == 1 {
            info["truncated"] = json!(true)
        } else {
            info.as_object_mut().unwrap().remove("truncated");
        }
        result["inbox"] = info;
    }
    Ok(result)
}

pub(in crate::collaboration) fn attempt_read(
    db: &Connection,
    project_id: &str,
    query: &Value,
    actor: Option<&Value>,
) -> R<Value> {
    let task_data = task(db, project_id, id(query, "taskId")?)?;
    if actor.is_none() && query.get("memberId").is_some() && query.get("scopeSessionId").is_none() {
        return fail("Member history requires its conversation scope");
    }
    if query.get("scopeSessionId").is_some() {
        let session = id(query, "scopeSessionId")?;
        if actor.is_some()
            || !scoped_task_ids(db, project_id, session)?.contains(id(&task_data, "id")?)
            || opt(&task_data, "memberId") != Some(id(query, "memberId")?)
        {
            return fail("Attempt is outside this session's member history");
        }
    }
    let attempt_id = id(query, "attemptId")?;
    let mut original_return_only = false;
    if let Some(selected_attempt) = actor {
        let sender = id(&task_data, "memberId")?;
        if !authorized(
            &task_data,
            selected_attempt,
            &member(db, project_id, sender)?,
        ) {
            if !supervision::may_inspect(db, project_id, &task_data, attempt_id, selected_attempt)?
                && !terminal::retired_return(
                    db,
                    project_id,
                    attempt_id,
                    sender,
                    member_id(selected_attempt)?,
                )?
            {
                return fail("Task outside current mandate");
            }
            original_return_only = true;
        }
    }
    let selected_attempt = task_data["attempts"]
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|selected_attempt| selected_attempt["id"] == attempt_id)
        })
        .ok_or_else(|| Failure("Unknown attempt for this task".into()))?;
    if let Some(who) = actor {
        let responsible = review::responsible(db, project_id, &task_data, selected_attempt, who)?;
        let basis = if responsible
            || supervision::may_inspect(db, project_id, &task_data, attempt_id, who)?
        {
            review::evidence(db, project_id, &task_data["userRequest"])?
        } else {
            None
        };
        let changed = supervision::inspected(
            db,
            project_id,
            &task_data,
            selected_attempt,
            member_id(who)?,
        )? || review::inspected(
            db,
            project_id,
            &task_data,
            selected_attempt,
            who,
            basis.as_ref().map(|b| &b.stamp),
        )?;
        let mut receipt = if changed {
            let refreshed = task(db, project_id, id(&task_data, "id")?)?;
            let attempt = refreshed["attempts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["id"] == attempt_id)
                .unwrap();
            json!({"task":refreshed,"attempt":attempt})
        } else {
            json!({"task":task_data,"attempt":selected_attempt})
        };
        if original_return_only {
            receipt["task"]["attempts"] = json!([receipt["attempt"].clone()]);
        } else if matches!(
            opt(&selected_attempt["registration"], "kind"),
            Some("codex" | "dsh" | "pi")
        ) {
            receipt["vendorInputStatus"] =
                vendor_inputs::status_counts(db, project_id, attempt_id)?;
            receipt["recentReturnedVendorInputs"] =
                json!(vendor_inputs::recent_returned(db, project_id, attempt_id)?);
        }
        if responsible {
            if let Some(status) = review::order_status(db, project_id, query, who, &task_data)? {
                receipt["orderAcceptance"] = status;
            }
            if !original_return_only
                && task_data["deliverTo"].is_string()
                && who["plannerMandate"] == true
                && (task_data["requestedBy"] == who["id"]
                    || task_data["ownerSessionId"].is_string()
                        && task_data["ownerSessionId"] == who["sessionId"])
            {
                receipt["directDelivery"] =
                    direct_delivery(db, project_id, &task_data, selected_attempt, who)?;
            }
            if let Some(report) = workflow::report(db, project_id, &task_data, selected_attempt)? {
                receipt["reviewReport"] = report;
            }
            let receipts = mail::review_receipts(db, project_id, &task_data, attempt_id)?;
            if !receipts.is_empty() {
                receipt["consultationReceipts"] = json!(receipts);
            }
        }
        if let Some(basis) = basis {
            receipt["userRequest"] = basis.for_owner();
        }
        model_view::task(&mut receipt["task"]);
        model_view::attempt(&mut receipt["attempt"]);
        return Ok(receipt);
    }
    let before = match query.get("beforeActivitySequence") {
        None => i64::MAX,
        Some(value) => value
            .as_i64()
            .filter(|s| *s > 0 && query.get("afterActivityCursor").is_none())
            .ok_or_else(|| Failure("Invalid earlier activity boundary".into()))?,
    };
    let mail_before = match query.get("beforeCommunicationSequence") {
        None => i64::MAX,
        Some(boundary) => boundary
            .as_i64()
            .filter(|n| {
                *n > 0
                    && query.get("scopeSessionId").is_some()
                    && query.get("afterActivityCursor").is_none()
                    && query.get("beforeActivitySequence").is_none()
            })
            .ok_or_else(|| Failure("Invalid earlier communication boundary".into()))?,
    };
    let mail = if let Some(scope) = opt(query, "scopeSessionId").filter(|_| before == i64::MAX) {
        Some(attempt_mail::read(
            db,
            project_id,
            scope,
            id(&task_data, "memberId")?,
            id(&task_data, "id")?,
            selected_attempt,
            mail_before,
        )?)
    } else {
        None
    };
    if query.get("beforeCommunicationSequence").is_some() {
        let (rows, next) =
            mail.ok_or_else(|| Failure("Member mail requires a scoped reader".into()))?;
        return Ok(
            json!({"task":task_data,"attempt":selected_attempt,"communications":rows,"nextBeforeCommunicationSequence":next}),
        );
    }
    let (mut activity, more) = activity::read(db, project_id, selected_attempt, before)?;
    if query.get("scopeSessionId").is_some() {
        tool_parts::command_previews(db, project_id, selected_attempt, &mut activity)?;
    }
    // Include status and review even for a silent attempt. Unrelated bus events
    // cannot invalidate the selected task's execution cursor.
    use sha2::{Digest, Sha256};
    let latest = activity
        .last()
        .and_then(|r| r["sequence"].as_i64())
        .unwrap_or(0);
    let approvals = if query.get("scopeSessionId").is_some() {
        file_approval::history(db, project_id, attempt_id)?
    } else {
        Vec::new()
    };
    let questions = if query.get("scopeSessionId").is_some() {
        vendor_inputs::history(db, project_id, attempt_id)?
    } else {
        Vec::new()
    };
    let cursor = format!(
        "{:x}:{}",
        Sha256::digest(serde_json::to_vec(&(
            &task_data, &activity, &approvals, &mail, &questions
        ))?),
        latest
    );
    let mut receipt = json!({"task":task_data,"attempt":selected_attempt,"activity":activity,"fileApprovals":approvals,"vendorInputs":questions,
        "activityCursor":cursor,"nextBeforeActivitySequence":more});
    if let Some((rows, next)) = mail {
        receipt["communications"] = json!(rows);
        receipt["nextBeforeCommunicationSequence"] = json!(next);
    }
    Ok(receipt)
}
