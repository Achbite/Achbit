//! Appointment and per-assignment choices. The executor registration owns its transport.
use super::*;

pub(super) fn accepts(reg: &Value, field: &str) -> bool {
    if reg["kind"] != "custom" || reg["transport"] == "antigravity-headless" {
        return true;
    }
    let marker = format!("{{{field}}}");
    reg["args"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|arg| arg.as_str().is_some_and(|s| s.contains(&marker)))
}

pub(super) fn assignment_options(reg: &Value, command: &Value) -> R<Value> {
    let mut options = json!({});
    for field in ["model", "effort"] {
        if command.get(field).is_none() {
            continue;
        }
        let value = req(command, field)?;
        if reg["kind"] == "native"
            && field == "effort"
            && !matches!(value, "low" | "medium" | "high" | "xhigh" | "max")
        {
            return fail("Choose a supported native reasoning effort");
        }
        if value.len() > 180 || value.chars().any(char::is_control) || !accepts(reg, field) {
            return fail(&format!(
                "The executor has no usable {field} binding for this value"
            ));
        }
        options[field] = json!(value);
    }
    Ok(options)
}

pub(super) fn custom_args(reg: &Value) -> R<Vec<String>> {
    let mut args = Vec::new();
    for raw in reg["args"].as_array().into_iter().flatten() {
        let mut arg = raw
            .as_str()
            .ok_or_else(|| Failure("Invalid CLI argument".into()))?
            .to_string();
        for field in ["model", "effort"] {
            let marker = format!("{{{field}}}");
            if arg.contains(&marker) {
                let value = opt(reg, field).ok_or_else(|| {
                    Failure(format!("Configure {field} for this CLI argument binding"))
                })?;
                arg = arg.replace(&marker, value);
            }
        }
        args.push(arg);
    }
    Ok(args)
}

pub(super) fn policy(db: &Connection, p: &str, v: &Value) -> R<Value> {
    let s = id(v, "scopeSessionId")?;
    let root = team::command_root(db, p, v)?
        .ok_or_else(|| Failure("Choose a collaboration conversation".into()))?;
    let mut owner = member(db, p, &root)?;
    if owner["ownerSessionId"] != s || owner["plannerMandate"] != true {
        return fail("Choose the team's coordinator conversation");
    }
    let enabled = v["enabled"]
        .as_bool()
        .ok_or_else(|| Failure("Choose a customization policy".into()))?;
    if owner["classicTeam"].is_object() {
        owner["classicPreviousCustomization"] = json!(enabled);
    }
    owner["allowCustomMembers"] = json!(enabled);
    db.execute(
        "UPDATE collab_members SET data=? WHERE project=? AND id=?",
        params![owner.to_string(), p, root],
    )?;
    append(
        db,
        p,
        "team.customization.updated",
        Some(&root),
        None,
        None,
        &json!({"actorId":"@user","enabled":enabled}),
    )?;
    Ok(json!({"allowCustomMembers":enabled}))
}

pub(super) fn capabilities(db: &Connection, owner: &Value, out: &mut Value) -> R<()> {
    if owner["plannerMandate"] != true {
        return Ok(());
    }
    if let Some(team) = owner.get("classicTeam") {
        out["classicTeam"] = team.clone();
    }
    if let Some(session) = opt(owner, "sessionId") {
        out["scopeSessionId"] = json!(session);
    }
    out["allowCustomMembers"] = json!(owner["allowCustomMembers"] == true);
    if let Some(reviewer) = opt(owner, "failureReviewerId") {
        out["failureReviewer"] = json!({"memberId":reviewer,"source":opt(owner,"failureReviewerSource").unwrap_or("user")});
    }
    if owner["allowCustomMembers"] == true
        && (owner["failureReviewerId"].is_null() || owner["failureReviewerSource"] == "coordinator")
    {
        out["reviewerTemplates"] = json!(json_rows(db,
            "WITH installed AS (
                SELECT data->>'$.templateId' AS template, data->>'$.templateMemberKey' AS role
                FROM collab_members
                WHERE project=?1 AND data->>'$.teamRootId'=?2 AND data->>'$.enabled'=1
                    AND coalesce(data->>'$.lifecycle','active')='active'
             )
             SELECT json_object('templateId',t.id,'roleId',r.value->>'$.id','name',r.value->>'$.name')
             FROM collab_templates t, json_each(t.data,'$.members') r
             JOIN collab_registry e ON e.id=r.value->>'$.registrationId'
             WHERE e.data->>'$.enabled'=1 AND coalesce(e.data->>'$.pendingRemoval',0)=0
                AND coalesce(e.data->>'$.launchMode','managed')!='manual'
                AND e.data->>'$.kind' IN ('native','pi','dsh','codex')
                AND NOT EXISTS (SELECT 1 FROM json_each(r.value,'$.contacts') c WHERE NOT EXISTS(
                    SELECT 1 FROM installed i WHERE i.template=t.id AND i.role=c.value))
                AND (r.value->>'$.managerId' IS NULL OR EXISTS(
                    SELECT 1 FROM installed i WHERE i.template=t.id AND i.role=r.value->>'$.managerId'))
             ORDER BY t.id,r.key", params![out["projectId"].as_str(),member_id(owner)?])?);
    }
    let entries = json_rows(db,"SELECT data FROM collab_registry WHERE json_extract(data,'$.enabled')=1 AND coalesce(json_extract(data,'$.pendingRemoval'),0)=0 AND (data->>'$.scopeSessionId' IS NULL OR data->>'$.scopeSessionId'=?) ORDER BY id",[opt(owner,"ownerSessionId")])?;
    out["availableExecutors"] = json!(entries.iter().map(|r| {
        let mut executor = json!({
            "registrationId":r["id"], "name":r["name"], "kind":r["kind"], "model":r["model"],
            "effort":r["effort"], "supportsModel":accepts(r,"model"), "supportsEffort":accepts(r,"effort"),
            "officialSubagentControl":match r["kind"].as_str() {
                Some(kind) if crate::external_agent::supports_subagent_control(kind) => "negotiated",
                Some("pi") => "unsupported", _ => "unknown"
            }, "officialSubagents":r["officialSubagents"]
        });
        if let Some(adapter) = crate::external_agent::registered_adapter(r) {
            executor["adapter"] = adapter;
        }
        executor
    }).collect::<Vec<_>>());
    Ok(())
}

fn require_customization(owner: &Value) -> R<()> {
    if owner["plannerMandate"] != true || owner["allowCustomMembers"] != true {
        return fail("Enable custom members for this collaboration conversation");
    }
    Ok(())
}

fn appointed_by(db: &Connection, p: &str, owner: &Value, target: &Value) -> R<bool> {
    if target["managerId"] != owner["id"] || target["teamRootId"] != owner["id"] {
        return Ok(false);
    }
    // Existing appointments already retain the author and the issued member ID.
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_receipts WHERE project=? AND actor=?
         AND body->>'$.action'='member.createForSession' AND response->>'$.id'=?)",
        params![p, member_id(owner)?, member_id(target)?],
        |row| row.get(0),
    )?)
}

pub(super) fn set_contact(
    db: &Connection,
    p: &str,
    mut member: Value,
    peer: &str,
    connected: bool,
) -> R<()> {
    let mut contacts = strings(&member, "contacts")?;
    if contacts.iter().any(|id| id == peer) == connected {
        return Ok(());
    }
    if connected {
        if contacts.len() >= 512 {
            return fail("Too many contacts");
        }
        contacts.push(peer.to_owned());
    } else {
        contacts.retain(|id| id != peer);
    }
    member["contacts"] = json!(contacts);
    member["revision"] = json!(member["revision"].as_i64().unwrap_or(0) + 1);
    entities::add_member(db, p, &member)?;
    Ok(())
}

pub(super) fn connect(db: &Connection, p: &str, v: &Value, owner: &Value) -> R<Value> {
    require_customization(owner)?;
    let resolve = |field| -> R<Value> {
        let peer = routing::address(db, p, owner, req(v, field)?, None, |m| {
            m["managerId"] == owner["id"]
        })?;
        if !appointed_by(db, p, owner, &peer)? {
            return fail("Select members appointed by this coordinator in this conversation");
        }
        Ok(peer)
    };
    let left = resolve("member")?;
    let right = resolve("peer")?;
    if left["id"] == right["id"] {
        return fail("Choose two different members");
    }
    let receipt = json!({"memberId":left["id"],"peerId":right["id"]});
    set_contact(db, p, left, member_id(&right)?, true)?;
    set_contact(db, p, right, id(&receipt, "memberId")?, true)?;
    Ok(receipt)
}

pub(super) fn create(db: &Connection, p: &str, v: &Value, owner: &Value) -> R<Value> {
    require_customization(owner)?;
    let scope = id(owner, "ownerSessionId")?;
    let registry = match (v.get("registrationId"), v.get("executor")) {
        (Some(_), None) => registration(db, id(v, "registrationId")?)?,
        (None, Some(spec)) => {
            let mut spec = spec.clone();
            let oneshot = spec["kind"] == "custom" && spec["transport"] == "oneshot-stdio";
            let vendor = cfg!(target_os = "macos")
                && matches!(opt(&spec, "kind"), Some("pi" | "dsh" | "codex"))
                && spec["transport"] == "native-protocol"
                && spec["executable"] == spec["kind"]
                && spec.as_object().is_some_and(|fields| {
                    fields.keys().all(|k| {
                        matches!(
                            k.as_str(),
                            "name" | "kind" | "transport" | "executable" | "model" | "effort"
                        )
                    })
                });
            if !oneshot && !vendor {
                return fail("Use a private one-shot command, a supported installed macOS CLI name, or an existing registration");
            }
            let key = random_id(db)?;
            spec["id"] = json!(key);
            let mut saved = entities::registry_action(
                db,
                "registry.save",
                &json!({"expectedRevision":0,"entity":spec}),
            )?;
            saved["scopeSessionId"] = json!(scope);
            db.execute(
                "UPDATE collab_registry SET data=? WHERE id=?",
                params![saved.to_string(), key],
            )?;
            saved
        }
        _ => return fail("Choose a registered executor or supply one private command executor"),
    };
    if opt(&registry, "scopeSessionId").is_some_and(|s| s != scope) {
        return fail("Executor belongs to another collaboration conversation");
    }
    if registry["enabled"] != true || registry["pendingRemoval"] == true {
        return fail("Executor is unavailable");
    }
    let options = assignment_options(&registry, v)?;
    let mut entity = json!({"id":random_id(db)?,"name":req(v,"name")?,"managerId":owner["id"],"registrationId":registry["id"]});
    for key in [
        "model",
        "effort",
        "roleDescription",
        "canDelegate",
        "canBroadcast",
        "subscriptions",
        "sendTypes",
        "receiveTypes",
    ] {
        if let Some(value) = options.get(key).or_else(|| v.get(key)) {
            entity[key] = value.clone();
        }
    }
    entity["firstWork"] = v.get("firstWork").cloned().unwrap_or(json!("assignment"));
    let mut contact_ids = Vec::new();
    let mut appointees = Vec::new();
    for address in strings(v, "contacts")? {
        let peer = routing::address(db, p, owner, &address, None, |_| true)?;
        let peer_id = member_id(&peer)?.to_owned();
        if !contact_ids.contains(&peer_id) {
            contact_ids.push(peer_id);
            if appointed_by(db, p, owner, &peer)? {
                appointees.push(peer);
            }
        }
    }
    entity["contacts"] = json!(contact_ids);
    let saved = entities::project_action(
        db,
        p,
        "member.save",
        &json!({"scopeSessionId":owner["ownerSessionId"],"rememberAsDefault":false,"expectedRevision":0,"entity":entity}),
    )?;
    for peer in appointees {
        set_contact(db, p, peer, member_id(&saved)?, true)?;
    }
    Ok(saved)
}

pub(super) fn guide(
    db: &Connection,
    p: &str,
    target: &Value,
    command: &Value,
    from: Option<&str>,
) -> R<Value> {
    let mut guide = json!({});
    if let Some(center) =
        team::root_for_member(db, p, member_id(target)?)?.or_else(|| from.map(str::to_owned))
    {
        // A member can always escalate via its direct manager. A nested manager knows its own coordinator.
        let address = opt(target, "managerId").unwrap_or(&center);
        if address != member_id(target)? {
            let owner = member(db, p, address)?;
            guide["escalateTo"] = json!({"memberId":address,"name":owner["name"]});
        }
    }
    if let Some(raw) = command.get("consult") {
        let list = raw
            .as_array()
            .filter(|a| a.len() <= 8)
            .ok_or_else(|| Failure("Choose up to eight consultation contacts".into()))?;
        let issuer = match from {
            Some(m) => Some(member(db, p, m)?),
            None => team::command_root(db, p, command)?
                .map(|m| member(db, p, &m))
                .transpose()?,
        };
        let mut contacts = Vec::new();
        for row in list {
            let topic = req(row, "topic")?;
            if topic.len() > 600 {
                return fail("Give a short consultation topic");
            }
            let peer = routing::address(db, p, target, req(row, "member")?, None, |peer| {
                peer["id"] != target["id"]
                    && (entities::may_send(target, peer, "question")
                        && entities::may_send(peer, target, "answer")
                        || issuer.as_ref().is_some_and(|owner| {
                            entities::may_delegate(owner, peer)
                                && entities::may_delegate(owner, target)
                        }))
            })?;
            let item = json!({"memberId":peer["id"],"name":peer["name"],"topic":topic});
            if !contacts.contains(&item) {
                contacts.push(item);
            }
        }
        guide["contacts"] = json!(contacts);
    }
    Ok(guide)
}

pub(super) fn append_guide(prompt: &mut String, task: &Value) {
    if let Some(contacts) = task["contactGuide"]["contacts"]
        .as_array()
        .filter(|c| !c.is_empty())
    {
        prompt.push_str("\n\nTask contacts (send a directed question using type=question and the member ID; reply with type=answer and the original message ID in replyTo):");
        for peer in contacts {
            prompt.push_str(&format!(
                "\n- {}: {} [{}]",
                peer["topic"].as_str().unwrap_or(""),
                peer["name"].as_str().unwrap_or(""),
                peer["memberId"].as_str().unwrap_or("")
            ));
        }
    }
    if let Some(id) = opt(&task["contactGuide"]["escalateTo"], "memberId") {
        prompt.push_str(&format!("\nFor unresolved questions, unavailable contacts or decisions about user intent, report the question and what you learned to {} [{}].",task["contactGuide"]["escalateTo"]["name"].as_str().unwrap_or("coordinator"),id));
    }
}
