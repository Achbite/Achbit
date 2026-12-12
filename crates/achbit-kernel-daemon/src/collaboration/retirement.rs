//! Remove a live appointment while retaining stable historical task/member references.
use super::*;

pub(super) fn admit(member: &Value) -> R<()> {
    match opt(member, "lifecycle") {
        Some("draining" | "stopping" | "retired") => fail("Member is closing or retired"),
        _ => Ok(()),
    }
}

fn outstanding(db: &Connection, p: &str, m: &str) -> R<Vec<Value>> {
    json_rows(
        db,
        concat!(
            include_str!("attempt_lifetime.sql"),
            "SELECT json_object('taskId',a.task,'attemptId',a.id,'status',a.status)
       FROM outstanding_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
       WHERE a.project=? AND t.member=? ORDER BY a.ordinal"
        ),
        params![p, m],
    )
}

fn dependencies(db: &Connection, p: &str, m: &str) -> R<Vec<Value>> {
    json_rows(db, "SELECT json_object('kind','report','id',id) FROM collab_members WHERE project=?1 AND data->>'$.managerId'=?2 AND coalesce(data->>'$.lifecycle','active')!='retired'
      UNION ALL SELECT json_object('kind','failureReviewer','id',id) FROM collab_members WHERE project=?1 AND data->>'$.failureReviewerId'=?2
      UNION ALL SELECT json_object('kind','route','id',kind) FROM collab_review_routes WHERE project=?1 AND data->>'$.reviewerId'=?2 AND data->>'$.enabled'=1
      UNION ALL SELECT json_object('kind','rule','id',id) FROM collab_rules WHERE project=?1 AND data->>'$.targetId'=?2 AND data->>'$.enabled'=1
      UNION ALL SELECT json_object('kind','decision','id',id) FROM collab_attempts WHERE project=?1 AND data->>'$.review.ownerId'=?2 AND data->>'$.review.status'='pending'",params![p,m])
}

fn handover(
    db: &Connection,
    p: &str,
    departing: &str,
    replacement: &Value,
    deps: &[Value],
) -> R<()> {
    let next = member_id(replacement)?;
    if next == departing {
        return fail("Choose a different successor");
    }
    admit(replacement)?;
    let mut manager = opt(replacement, "managerId").map(str::to_owned);
    while let Some(id) = manager {
        if id == departing {
            return fail("Choose a successor outside the departing member's reporting tree");
        }
        manager = opt(&member(db, p, &id)?, "managerId").map(str::to_owned);
    }
    for dep in deps {
        let key = req(dep, "id")?;
        match req(dep, "kind")? {
            "report" => {
                if replacement["canDelegate"] != true {
                    return fail("Successor must be able to delegate");
                }
                let mut child = member(db, p, key)?;
                child["managerId"] = json!(next);
                child["revision"] = json!(child["revision"].as_i64().unwrap_or(0) + 1);
                entities::add_member(db, p, &child)?;
            }
            "failureReviewer" => {
                let center = member(db, p, key)?;
                failure_reviewer_config::set(db, p, &center, Some(next), "user")?;
            }
            "decision" => {
                if replacement["canDelegate"] != true {
                    return fail("Successor must be able to review work");
                }
                db.execute("UPDATE collab_attempts SET data=json_remove(json_set(data,'$.review.ownerId',?),'$.review.inspectedBy','$.review.wakeTaskId') WHERE project=? AND id=?",params![next,p,key])?;
            }
            "route" => {
                if registration(db, id(replacement, "registrationId")?)?["kind"] != "native" {
                    return fail("Review routes require a native reviewer");
                }
                db.execute("UPDATE collab_review_routes SET data=json_set(data,'$.reviewerId',?,'$.revision',1+(data->>'$.revision')) WHERE project=? AND kind=?",params![next,p,key])?;
            }
            "rule" => {
                db.execute("UPDATE collab_rules SET data=json_set(data,'$.targetId',?,'$.revision',1+(data->>'$.revision')) WHERE project=? AND id=?",params![next,p,key])?;
            }
            _ => return fail("Unknown member dependency"),
        }
    }
    Ok(())
}

fn receipt(member: &Value, attempts: Vec<Value>, dependencies: Vec<Value>) -> Value {
    json!({"operationId":member["retirement"]["operationId"],"memberId":member["id"],"state":member["lifecycle"],"revision":member["revision"],
        "affectedAttempts":attempts,"pendingDependencies":dependencies,"historicalMemberRef":{"memberId":member["id"],"teamRootId":member["teamRootId"]}})
}

pub(super) fn advance(db: &Connection, p: &str, m: &str) -> R<()> {
    let mut entry = member(db, p, m)?;
    if !matches!(opt(&entry, "lifecycle"), Some("draining" | "stopping"))
        || !outstanding(db, p, m)?.is_empty()
        || !dependencies(db, p, m)?.is_empty()
    {
        return Ok(());
    }
    entry["lifecycle"] = json!("retired");
    entry["enabled"] = json!(false);
    if let Some(s) = entry.as_object_mut().unwrap().remove("sessionId") {
        entry["historicalSessionId"] = s;
    }
    entry["revision"] = json!(entry["revision"].as_i64().unwrap_or(0) + 1);
    entities::add_member(db, p, &entry)?;
    append(
        db,
        p,
        "member.retired",
        Some(m),
        None,
        None,
        &json!({"operationId":entry["retirement"]["operationId"],"actorId":"@user","state":"retired"}),
    )?;
    if entry["retirement"]["rememberAsDefault"] == true {
        team::remember(db, p, m)?;
    }
    Ok(())
}

pub(super) fn command(db: &Connection, p: &str, v: &Value) -> R<Value> {
    id(v, "scopeSessionId")?;
    let m = id(v, "memberId")?;
    team::require_target(db, p, v, m)?;
    let mut entry = team::with_root(db, p, member(db, p, m)?)?;
    if entry["plannerMandate"] == true {
        return fail("Use conversation deletion for the coordinator");
    }
    let deps = dependencies(db, p, m)?;
    let mut active = outstanding(db, p, m)?;
    if entry["lifecycle"] == "retired" {
        return Ok(receipt(&entry, active, deps));
    }
    let rev = entities::revision(v, Some(&entry))?;
    let policy = req(v, "policy")?;
    if !matches!(policy, "whenIdle" | "afterCurrent" | "stop") {
        return fail("Unknown retirement policy");
    }
    if (!active.is_empty() && policy == "whenIdle")
        || (!deps.is_empty() && opt(v, "replacementMemberId").is_none())
    {
        let mut blocked = receipt(&entry, active, deps);
        blocked["state"] = json!("blocked");
        return Ok(blocked);
    }
    if let Some(next) = opt(v, "replacementMemberId") {
        team::require_target(db, p, v, next)?;
        handover(db, p, m, &enabled_member(db, p, next)?, &deps)?;
    }
    let state = if policy == "stop" || entry["lifecycle"] == "stopping" {
        "stopping"
    } else {
        "draining"
    };
    if !entry["retirement"].is_object() {
        entry["retirement"] = json!({"operationId":random_id(db)?});
    }
    entry["retirement"]["rememberAsDefault"] = json!(bool_field(v, "rememberAsDefault", false)?);
    entry["lifecycle"] = json!(state);
    entry["revision"] = json!(rev);
    entities::add_member(db, p, &entry)?;
    append(
        db,
        p,
        &format!("member.{state}"),
        Some(m),
        None,
        None,
        &json!({"operationId":entry["retirement"]["operationId"],"actorId":"@user","state":state,"replacementMemberId":v.get("replacementMemberId")}),
    )?;
    if state == "stopping" {
        for a in &active {
            // A previous checkpoint can still own process cleanup. Cancelling
            // its task now would act on the successor instead.
            if a["status"] == "waiting" && !db.query_row(
                "SELECT id=?3 FROM collab_attempts WHERE project=?1 AND task=?2 ORDER BY rowid DESC LIMIT 1",
                params![p,id(a,"taskId")?,id(a,"attemptId")?], |row|row.get::<_,bool>(0)
            )? {
                continue;
            }
            if matches!(opt(a, "status"), Some("queued" | "running" | "waiting")) {
                work::task_action(
                    db,
                    p,
                    "task.cancel",
                    &json!({"scopeSessionId":v["scopeSessionId"],"taskId":a["taskId"],"attemptId":a["attemptId"]}),
                    None,
                )?;
            }
        }
        active = outstanding(db, p, m)?;
    }
    advance(db, p, m)?;
    Ok(receipt(&member(db, p, m)?, active, dependencies(db, p, m)?))
}
