use super::*;
pub(super) fn assignable(db: &Connection, p: &str, target: &str) -> R<()> {
    let active = db
        .query_row(
            "SELECT enabled AND lifecycle='active' FROM collab_routes WHERE project=? AND member=?",
            params![p, target],
            |r| r.get::<_, bool>(0),
        )
        .optional()?;
    match active {
        Some(true) => Ok(()),
        Some(false) => fail(&format!("route_inactive: {target}")),
        None => fail(&format!("route_missing: {target}")),
    }
}

fn scope<'a>(db: &Connection, p: &str, me: &'a Value) -> R<String> {
    let who = member_id(me)?;
    db.query_row(
        "SELECT scope FROM collab_routes WHERE project=? AND member=? AND enabled=1",
        params![p, who],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| {
        Failure(format!(
            "route_unavailable: sender {who} has no active route"
        ))
    })
}

pub(super) fn admitted(
    db: &Connection,
    p: &str,
    me: &Value,
    target: &str,
    reply: Option<&str>,
) -> R<()> {
    let scope = scope(db, p, me)?;
    let route: Option<(bool, String)> = db
        .query_row(
            "SELECT enabled,lifecycle FROM collab_routes WHERE project=? AND scope=? AND member=?",
            params![p, scope, target],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match route {
        Some((true, l)) if l == "active" => Ok(()),
        Some((true, l)) if matches!(l.as_str(), "draining" | "stopping") && reply.is_some() => {
            let valid=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_events e JOIN collab_deliveries d ON d.project=e.project AND d.seq=e.seq
                WHERE e.project=?1 AND e.type='message.sent' AND e.payload->>'$.messageId'=?4 AND d.sender=?2 AND d.recipient=?3
                AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=d.project AND w.delivery=d.id))
                OR EXISTS(SELECT 1 FROM collab_tasks WHERE project=?1 AND member=?3 AND id=?4 AND data->>'$.requestedBy'=?2)",
                params![p,target,member_id(me)?,reply],|r|r.get::<_,bool>(0))?;
            if valid {
                Ok(())
            } else {
                fail(&format!(
                    "route_inactive: {target} awaits only its outstanding replies"
                ))
            }
        }
        Some(_) => fail(&format!("route_inactive: {target}")),
        None => fail(&format!("route_missing: {target}")),
    }
}

pub(super) fn address(
    db: &Connection,
    p: &str,
    me: &Value,
    name: &str,
    reply: Option<&str>,
    allowed: impl Fn(&Value) -> bool,
) -> R<Value> {
    let scope = scope(db, p, me)?;
    let exact = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_routes WHERE project=? AND scope=? AND member=?)",
        params![p, scope, name],
        |r| r.get::<_, bool>(0),
    )?;
    if exact {
        admitted(db, p, me, name, reply)?;
        let m = enabled_member(db, p, name)?;
        return if allowed(&m) {
            Ok(m)
        } else {
            fail("Recipient is outside the current communication mandate")
        };
    }
    let mut query=db.prepare("SELECT member FROM collab_routes WHERE project=? AND scope=? AND name=? AND enabled=1 ORDER BY member")?;
    let ids = query.query_map(params![p, scope, name], |r| r.get::<_, String>(0))?;
    let mut matches = Vec::new();
    for id in ids {
        let id = id?;
        if admitted(db, p, me, &id, reply).is_ok() {
            let target = enabled_member(db, p, &id)?;
            if allowed(&target) {
                matches.push(target);
            }
        }
    }
    match matches.len() {
        1 => Ok(matches.pop().unwrap()),
        0 => fail(&format!(
            "route_missing: No eligible project contact matches this recipient: {name}"
        )),
        _ => fail(&format!(
            "Ambiguous recipient name {name:?}; choose one of these project contacts: {}",
            matches
                .iter()
                .filter_map(|m| opt(m, "id"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

pub(super) fn contacts(db: &Connection, p: &str, me: &Value) -> R<Vec<Value>> {
    let scope = scope(db, p, me)?;
    let ids=json_rows(db,"SELECT json_quote(member) FROM (SELECT member FROM collab_routes WHERE project=?1 AND scope=?2 AND enabled=1 AND manager=?3
        UNION SELECT member FROM collab_routes WHERE project=?1 AND scope=?2 AND enabled=1 AND member=?4
        UNION SELECT member FROM collab_routes WHERE project=?1 AND scope=?2 AND enabled=1 AND member IN (SELECT value FROM json_each(?5))) ORDER BY member",
        params![p,scope,member_id(me)?,opt(me,"managerId"),me["contacts"].to_string()])?;
    ids.iter()
        .map(|i| enabled_member(db, p, i.as_str().unwrap()))
        .collect()
}

pub(super) fn audit(db: &Connection, p: &str, s: &str, v: &Value) -> R<Value> {
    let id = opt(v, "memberId");
    let mut rows=json_rows(db,"WITH sources AS (SELECT * FROM collab_expected_routes WHERE project=?1 AND scope=?2 AND (?3 IS NULL OR member=?3)),
        actual AS (SELECT * FROM collab_routes WHERE project=?1 AND scope=?2 AND (?3 IS NULL OR member=?3))
        SELECT json_object('memberId',m.member,'status',CASE WHEN a.member IS NULL THEN 'missing_registration'
        WHEN m.enabled!=a.enabled OR m.registration!=a.registration OR m.lifecycle!=a.lifecycle OR m.name!=a.name OR m.manager IS NOT a.manager THEN 'stale_registration'
        WHEN a.enabled=0 THEN 'inactive' ELSE 'registered' END) FROM sources m LEFT JOIN actual a USING(member)
        UNION ALL SELECT json_object('memberId',a.member,'status','source_member_missing') FROM actual a
        WHERE NOT EXISTS (SELECT 1 FROM sources m WHERE m.member=a.member) ORDER BY 1",params![p,s,id])?;
    if rows.is_empty() {
        if let Some(id) = id {
            rows.push(json!({"memberId":id,"status":"source_member_missing"}));
        }
    }
    Ok(json!({"projectId":p,"scopeSessionId":s,"routes":rows}))
}
