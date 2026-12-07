use super::*;

pub(super) fn event_page(db: &Connection, p: &str, after: i64) -> R<Value> {
    if after < 0 {
        return fail("Invalid event cursor");
    }
    let mut stmt=db.prepare("SELECT seq,type,member,task,attempt,payload,at FROM collab_events WHERE project=? AND seq>? ORDER BY seq LIMIT 256")?;
    let mut rows = stmt.query(params![p, after])?;
    let mut page = Vec::new();
    while let Some(r) = rows.next()? {
        let mut body: Value = serde_json::from_str(&r.get::<_, String>(5)?)?;
        // The older, project-wide audit API returns explicitly authored messages.
        // Automatic outcomes stay references even for this compatibility reader.
        match r.get::<_, String>(1)?.as_str() {
            "message.sent" if body["type"] != "task.result" => {
                bus_reader::hydrate_message(db, p, &mut body)?
            }
            "message.review.submitted" => bus_reader::hydrate_message(db, p, &mut body["message"])?,
            _ => {}
        }
        let mut event = json!({"sequence":r.get::<_,i64>(0)?,"type":r.get::<_,String>(1)?,"payload":body,"createdAt":r.get::<_,String>(6)?});
        for (k, i) in [("memberId", 2), ("taskId", 3), ("attemptId", 4)] {
            if let Some(s) = r.get::<_, Option<String>>(i)? {
                event[k] = json!(s);
            }
        }
        page.push(event);
    }
    let through = page
        .last()
        .and_then(|e| e["sequence"].as_i64())
        .unwrap_or(after);
    Ok(json!({"events":page,"throughSequence":through}))
}
pub(super) fn has_journal(db: &Connection) -> R<bool> {
    let attached: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='journal')",
        [],
        |r| r.get(0),
    )?;
    Ok(attached && db.query_row("SELECT EXISTS(SELECT 1 FROM journal.sqlite_master WHERE name='session_events' AND type='table')",[],|r|r.get::<_,bool>(0))?)
}
pub(super) fn require_planner(db: &Connection, s: &str, r: &str) -> R<()> {
    if !has_journal(db)? {
        return fail("Session journal unavailable");
    }
    let planner:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM journal.session_events start WHERE session_id=? AND run_id=?
        AND event_type='run.started'
        AND json_extract(payload_json,'$.runtimeSnapshot.collaborationRole')='planner'
        AND NOT EXISTS(SELECT 1 FROM journal.session_events end WHERE end.session_id=start.session_id
        AND end.run_id=start.run_id AND end.event_type='run.settled'))",params![s,r],|r|r.get(0))?;
    if !planner {
        return fail("Current run has no planner mandate");
    }
    Ok(())
}
pub(super) fn reconcile_bound(db: &Connection, p: &str, t: &Value) -> R<()> {
    if !has_journal(db)? {
        return Ok(());
    }
    let a = t["attempts"].as_array().and_then(|a| a.last());
    if let Some((s, r)) = a.and_then(|a| opt(a, "sessionId").zip(opt(a, "runId"))) {
        if let Some(payload)=read_json(db,"SELECT payload_json FROM journal.session_events WHERE session_id=? AND run_id=? AND event_type='run.settled'",params![s,r])?{
            work::settle_bound(db,p,s,r,&payload)?;
        }
    }
    Ok(())
}
pub(super) fn all_projects(db: &Connection) -> R<()> {
    let mut st = db.prepare(
        "SELECT DISTINCT project FROM collab_members UNION SELECT project FROM collab_rules",
    )?;
    let ids = st
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for p in ids {
        catchup(db, &p)?;
    }
    mail::wake_waiters(db)?;
    external_inbox::schedule_idle(db)
}
pub(super) fn plan_wait(
    db: &Connection,
    session: &str,
    run: &str,
    sequence: i64,
    event: &mut Value,
) -> R<()> {
    if !has_journal(db)? {
        return Ok(());
    }
    if let Some(plan)=read_json(db,"SELECT json_object('planId',payload_json->>'$.planId','revision',payload_json->>'$.revision') FROM journal.session_events WHERE session_id=? AND run_id=? AND event_type='plan.published' AND sequence<=? ORDER BY sequence DESC LIMIT 1",params![session,run,sequence])?{
        for key in ["planId","revision"]{event[key]=plan[key].clone();}
    }
    Ok(())
}
pub(super) fn run_binding(
    db: &Connection,
    p: &str,
    session: &str,
    run: &str,
) -> R<Option<(String, String)>> {
    Ok(db.query_row("SELECT task,id FROM collab_attempts WHERE project=? AND session=? AND run=? ORDER BY rowid DESC LIMIT 1",params![p,session,run],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
}
pub(super) fn catchup(db: &Connection, p: &str) -> R<()> {
    if has_journal(db)? {
        let mut stmt=db.prepare("WITH sources(id,session) AS (
            SELECT id,session FROM collab_members WHERE project=?1 AND session IS NOT NULL
            UNION SELECT t.member,a.session FROM collab_attempts a JOIN collab_tasks t ON t.id=a.task AND t.project=a.project
              WHERE a.project=?1 AND a.session IS NOT NULL AND a.status='running' AND json_type(t.data,'$.opinionFor')='object')
            SELECT m.id,m.session,coalesce(x.through,0) FROM sources m JOIN collab_session_identity c
            ON c.session_id=m.session AND c.project_id=?1 LEFT JOIN collab_sources x
            ON x.project=?1 AND x.session=m.session")?;
        let sources = stmt
            .query_map([p], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (m, s, through) in sources {
            let max: i64 = db.query_row(
                "SELECT coalesce(max(sequence),0) FROM journal.session_events WHERE session_id=?",
                [&s],
                |r| r.get(0),
            )?;
            if max <= through {
                continue;
            }
            let mut facts=db.prepare("SELECT sequence,event_id,event_type,run_id,payload_json,occurred_at FROM journal.session_events
                WHERE session_id=? AND sequence>? AND sequence<=?
                AND event_type IN ('session.collaboration.updated','agent.task.created','agent.task.started','agent.task.completed','agent.closed','agent.message.received','run.started','run.waiting','plan.confirmed','plan.revision.requested','plan.cancelled','plan.invalidated','plan.review.requested','run.finishing','run.runtime.released','run.runtime.release_failed','run.settled')
                ORDER BY sequence")?;
            let mut rows = facts.query(params![s, through, max])?;
            while let Some(r) = rows.next()? {
                let kind: String = r.get(2)?;
                let run: Option<String> = r.get(3)?;
                let payload: Value = serde_json::from_str(&r.get::<_, String>(4)?)?;
                let mut event = json!({"sourceSessionId":s,"sourceSequence":r.get::<_,i64>(0)?,"sourceEventId":r.get::<_,String>(1)?,"occurredAt":r.get::<_,String>(5)?});
                if let Some(id) = run.as_deref() {
                    event["runId"] = json!(id);
                }
                for k in [
                    "taskId",
                    "agentSessionId",
                    "childRunId",
                    "outcome",
                    "reason",
                    "role",
                    "finalMessageId",
                    "sourceSessionId",
                ] {
                    if let Some(value) = payload.get(k).filter(|x| x.is_string()) {
                        if k == "sourceSessionId" {
                            event["senderSessionId"] = value.clone()
                        } else {
                            event[k] = value.clone();
                        }
                    }
                }
                if let Some(e) = payload["error"].get("code") {
                    event["errorCode"] = e.clone();
                }
                let mut binding = None;
                if let Some(run) = run.as_deref() {
                    if kind == "run.waiting" && event["reason"] == "plan"
                        || kind.starts_with("plan.")
                    {
                        if kind.starts_with("plan.") {
                            let waiting:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_session_bus WHERE project=? AND type='run.waiting' AND payload->>'$.payload.sourceSessionId'=? AND payload->>'$.payload.runId'=? AND payload->>'$.payload.planId'=? AND payload->>'$.payload.revision'=?)",params![p,s,run,opt(&payload,"planId"),payload["revision"].as_i64()],|r|r.get(0))?;
                            if !waiting {
                                continue;
                            }
                            event["closesHumanWait"] = json!(true);
                            for key in ["planId", "revision"] {
                                event[key] = payload[key].clone();
                            }
                        } else {
                            plan_wait(db, &s, run, r.get(0)?, &mut event)?;
                        }
                        binding = run_binding(db, p, &s, run)?;
                    }
                }
                append(
                    db,
                    p,
                    &kind,
                    Some(&m),
                    binding.as_ref().map(|pair| pair.0.as_str()),
                    binding.as_ref().map(|pair| pair.1.as_str()),
                    &event,
                )?;
                if kind == "run.started" {
                    if let Some(run) = run.as_deref() {
                        recovery::accept_delivery(db, p, &s, run)?;
                    }
                }
                if kind == "run.settled" {
                    if let Some(run) = run.as_deref() {
                        work::settle_bound(db, p, &s, run, &payload)?;
                    }
                }
            }
            db.execute("INSERT INTO collab_sources VALUES(?,?,?) ON CONFLICT(project,session) DO UPDATE SET through=excluded.through",params![p,s,max])?;
        }
    }
    gate::expire(db, p)?;
    cancel_revoked_duties(db, p)?;
    super::pairing::reconcile(db, p)?;
    mail::resolve_waits(db, p)?;
    opinion::wake_idle(db, p)?;
    review::wake_idle(db, p)?;
    evaluate_rules(db, p)
}
fn fire(db: &Connection, p: &str, rule: &mut Value, key: &str, source: &Value) -> R<()> {
    let rid = id(rule, "id")?.to_string();
    if db.execute(
        "INSERT OR IGNORE INTO collab_firings VALUES(?,?,?)",
        params![p, rid, key],
    )? == 0
    {
        return Ok(());
    }
    let target = id(rule, "targetId")?.to_string();
    let attempt = if enabled_member(db, p, &target).is_ok_and(|m| retirement::admit(&m).is_ok()) {
        let mut title = req(rule, "name")?.to_owned();
        if rule["eventType"] == "source.received" {
            if let Some(text) = opt(source, "text") {
                title.push_str("\n\n");
                title.push_str(text);
            }
        }
        let task = work::create(db, p, &target, &title, None, &[])?;
        db.execute("UPDATE collab_tasks SET data=json_set(data,'$.ruleId',?,'$.ruleRevision',?,'$.occurrence',?) WHERE project=? AND id=?",
            params![rid,rule["revision"].as_i64(),key,p,id(&task,"id")?])?;
        db.execute("UPDATE collab_attempts SET data=json_set(data,'$.dutyReadOnly',json('true')) WHERE project=? AND task=?",
            params![p,id(&task,"id")?])?;
        Some(task)
    } else {
        None
    };
    append(
        db,
        p,
        if attempt.is_some() {
            "duty.fired"
        } else {
            "duty.skipped"
        },
        Some(&target),
        attempt.as_ref().and_then(|t| opt(t, "id")),
        None,
        &json!({"ruleId":rid,"ruleRevision":rule["revision"],"occurrence":key,"sourceId":source["sourceId"],"intervalsElapsed":source["intervalsElapsed"]}),
    )?;
    rule["lastOccurrence"] = json!(key);
    Ok(())
}
fn cancel_revoked_duties(db: &Connection, project: &str) -> R<()> {
    let mut stmt=db.prepare("SELECT t.id FROM collab_tasks t JOIN collab_rules r
        ON r.project=t.project AND r.id=json_extract(t.data,'$.ruleId') WHERE t.project=?
        AND t.status IN ('queued','running','waiting') AND coalesce(json_extract(t.data,'$.cancelRequested'),0)=0
        AND (NOT json_extract(r.data,'$.enabled') OR json_extract(r.data,'$.revision') != json_extract(t.data,'$.ruleRevision'))")?;
    let revoked = stmt
        .query_map([project], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for task in revoked {
        work::task_action(db, project, "task.cancel", &json!({"taskId":task}), None)?;
    }
    Ok(())
}
fn evaluate_rules(db: &Connection, p: &str) -> R<()> {
    let watermark = seq(db, p)?;
    let rules = json_rows(
        db,
        "SELECT data FROM collab_rules WHERE project=? AND json_extract(data,'$.enabled')",
        [p],
    )?;
    for mut rule in rules {
        let rid = id(&rule, "id")?.to_string();
        let rev = rule["revision"].as_i64().unwrap_or(1);
        if rule["source"] == "timer" {
            let due: Option<i64> = db
                .query_row(
                    "SELECT due FROM collab_rules WHERE project=? AND id=? AND due<=unixepoch()",
                    params![p, rid],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(due) = due else { continue };
            let now: i64 = db.query_row("SELECT unixepoch()", [], |row| row.get(0))?;
            let elapsed = (now - due) / rule["intervalSeconds"].as_i64().unwrap_or(1) + 1;
            fire(
                db,
                p,
                &mut rule,
                &format!("timer:{rev}:{due}"),
                &json!({"intervalsElapsed":elapsed}),
            )?;
            db.execute(
                "UPDATE collab_rules SET due=unixepoch()+?,data=? WHERE project=? AND id=?",
                params![rule["intervalSeconds"].as_i64(), rule.to_string(), p, rid],
            )?;
        } else {
            let through = rule["lastSequence"].as_i64().unwrap_or(0);
            if watermark <= through {
                continue;
            }
            let mut st=db.prepare("SELECT seq,payload,member FROM collab_events WHERE project=? AND seq>? AND seq<=? AND type=? ORDER BY seq")?;
            let mut rows = st.query(params![p, through, watermark, id(&rule, "eventType")?])?;
            while let Some(r) = rows.next()? {
                let n: i64 = r.get(0)?;
                let payload: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
                let target_root = team::root_for_member(db, p, id(&rule, "targetId")?)?;
                let event_root = match r.get::<_, Option<String>>(2)? {
                    Some(actor) => team::root_for_member(db, p, &actor)?,
                    None => None,
                };
                if event_root != target_root {
                    continue;
                }
                if payload["originDuty"] == true || payload["type"] == "task.result" {
                    continue;
                }
                if opt(&rule, "tag").is_some_and(|tag| {
                    !payload["tags"]
                        .as_array()
                        .is_some_and(|tags| tags.iter().any(|v| v == tag))
                }) {
                    continue;
                }
                // Scope mail-based triggers to the actual recipient; observing a tag is not permission to activate.
                if rule["eventType"] == "message.sent"
                    && !payload["to"]
                        .as_array()
                        .is_some_and(|to| to.contains(&rule["targetId"]))
                {
                    continue;
                }
                // A duty member's own settlement must not activate itself again.
                if rule["eventType"] == "run.settled"
                    && db
                        .query_row(
                            "SELECT member FROM collab_events WHERE project=? AND seq=?",
                            params![p, n],
                            |r| r.get::<_, Option<String>>(0),
                        )?
                        .as_deref()
                        == opt(&rule, "targetId")
                {
                    continue;
                }
                if rule["eventType"]=="run.settled" && db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project AND a.task=t.id
                     WHERE t.project=? AND a.session=? AND a.run=? AND json_extract(t.data,'$.ruleId') IS NOT NULL)",
                    params![p,opt(&payload,"sourceSessionId"),opt(&payload,"runId")],|row|row.get::<_,bool>(0)
                )?{continue;}
                fire(db, p, &mut rule, &format!("event:{n}"), &payload)?;
            }
            rule["lastSequence"] = json!(watermark);
            db.execute(
                "UPDATE collab_rules SET data=? WHERE project=? AND id=?",
                params![rule.to_string(), p, rid],
            )?;
        }
    }
    Ok(())
}
pub(crate) fn next_duty_delay(c: &FsPath) -> Result<Option<Duration>, String> {
    let db = Connection::open(c).map_err(|e| e.to_string())?;
    let seconds:Option<i64>=db.query_row("SELECT min(due)-unixepoch() FROM (SELECT due FROM collab_rules WHERE json_extract(data,'$.enabled') AND due IS NOT NULL UNION ALL SELECT deadline FROM collab_message_reviews WHERE status='pending')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
    Ok(seconds.map(|n| Duration::from_secs(n.max(0) as u64)))
}
