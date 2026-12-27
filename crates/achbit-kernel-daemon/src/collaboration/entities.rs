use super::*;

pub(super) fn seed(db: &Connection) -> R<()> {
    // An INSERT OR IGNORE still needs a writer even when the built-ins already exist.
    // A removed default template is also fully initialized and must stay removed.
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_registry WHERE id='native')
         AND (EXISTS(SELECT 1 FROM collab_templates WHERE id='native-executor')
           OR EXISTS(SELECT 1 FROM collab_template_removals WHERE id='native-executor'))",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let native = json!({"id":"native","name":"Achbit","kind":"native","enabled":true,"executable":"",
        "model":"","effort":"","networkAccess":false,"revision":1});
    db.execute(
        "INSERT OR IGNORE INTO collab_registry VALUES('native',?)",
        [native.to_string()],
    )?;
    super::templates::seed(db)
}

/// Run inside the management request's transaction. Decisions to retain entries
/// are final even if the original project or account directory is removed later.
pub(super) fn retire_external_seeds(db: &Transaction<'_>, data_dir: &FsPath) -> R<()> {
    if db.execute(
        "INSERT OR IGNORE INTO collab_migrations(id) VALUES ('retire_external_seeds_v1')",
        [],
    )? == 0
    {
        return Ok(());
    }
    for (kind, name) in [
        ("pi", "Pi CLI"),
        ("dsh", "DeepSeek Harness"),
        ("codex", "Codex CLI"),
    ] {
        let original = json!({"id":kind,"name":name,"kind":kind,"enabled":false,"executable":kind,
            "model":"","effort":"","networkAccess":false,"revision":1});
        let row = read_json(db, "SELECT data FROM collab_registry WHERE id=?", [kind])?;
        if row.as_ref() != Some(&original) {
            continue;
        }
        let account = crate::external_agent::account_home_path(data_dir, kind);
        // A missing directory is the only filesystem result that proves it is unused.
        if !matches!(std::fs::symlink_metadata(account), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        db.execute(
            "DELETE FROM collab_registry WHERE id=?1
             AND NOT EXISTS (SELECT 1 FROM collab_members WHERE json_extract(data,'$.registrationId')=?1)
             AND NOT EXISTS (SELECT 1 FROM collab_templates t, json_each(t.data,'$.members') m WHERE json_extract(m.value,'$.registrationId')=?1)
             AND NOT EXISTS (SELECT 1 FROM collab_team_defaults t, json_each(t.data,'$.members') m WHERE json_extract(m.value,'$.registrationId')=?1)
             AND NOT EXISTS (SELECT 1 FROM collab_attempts WHERE json_extract(data,'$.registration.id')=?1)",
            [kind],
        )?;
    }
    Ok(())
}
pub(super) fn revision(v: &Value, old: Option<&Value>) -> R<i64> {
    let current = old.and_then(|x| x["revision"].as_i64()).unwrap_or(0);
    if v["expectedRevision"].as_i64() != Some(current) {
        return fail("Configuration revision conflict; reload current values");
    }
    Ok(current + 1)
}
pub(super) fn registry_action(db: &Connection, a: &str, v: &Value) -> R<Value> {
    if let Some(key) = opt(v, "id").or_else(|| opt(&v["entity"], "id")) {
        if db.query_row("SELECT EXISTS(SELECT 1 FROM collab_registry WHERE id=? AND data->>'$.scopeSessionId' IS NOT NULL)",[key],|r|r.get::<_,bool>(0))? {
            return fail("Manage this private executor through its owning conversation");
        }
    }
    match a {
        "registry.list" => Ok(
            json!({"registrations":json_rows(db,"SELECT data FROM collab_registry WHERE data->>'$.scopeSessionId' IS NULL ORDER BY id",[])?, "templates":super::templates::list(db)?}),
        ),
        "registry.resolve"
        | "registry.probe"
        | "registry.account.status"
        | "registry.account.login"
        | "registry.account.cancel"
        | "registry.account.usage"
        | "registry.account.logout" => registration(db, id(v, "id")?),
        "registry.remove.preview" => super::registry_removal::prepare(db, v, false),
        "registry.remove" => super::registry_removal::prepare(db, v, true),
        "registry.save" => {
            let e = &v["entity"];
            let key = id(e, "id")?;
            let kind = req(e, "kind")?;
            if !matches!(kind, "native" | "pi" | "dsh" | "codex" | "custom") {
                return fail("Unsupported Agent driver");
            }
            let old = read_json(db, "SELECT data FROM collab_registry WHERE id=?", [key])?;
            if old
                .as_ref()
                .is_some_and(|entry| entry["pendingRemoval"] == true)
            {
                return fail("Registration cleanup is pending");
            }
            if old.as_ref().is_some_and(|x| x["kind"] != kind) {
                return fail("Existing registration has a different driver");
            }
            let exe = opt(e, "executable").unwrap_or("");
            if kind != "native" && (exe.is_empty() || exe.chars().any(char::is_control)) {
                return fail("External Agent requires an executable");
            }
            let launch = opt(e, "launchMode").unwrap_or("managed");
            if !matches!(launch, "managed" | "manual")
                || (launch == "manual" && !matches!(kind, "pi" | "dsh" | "codex"))
            {
                return fail("Unsupported launch mode for this driver");
            }
            let transport = opt(e, "transport").unwrap_or("native-protocol");
            if (kind == "custom" && !matches!(transport, "oneshot-stdio" | "antigravity-headless"))
                || (kind != "custom" && transport != "native-protocol")
            {
                return fail("Unsupported driver transport");
            }
            let mut data = json!({"launchMode":launch,"transport":transport,"id":key,"name":req(e,"name")?,"kind":kind,"executable":exe,"model":e["model"].as_str().unwrap_or(""),"effort":e["effort"].as_str().unwrap_or(""),"networkAccess":bool_field(e,"networkAccess",false)?,"enabled":bool_field(e,"enabled",true)?,"revision":revision(v,old.as_ref())?});
            if let Some(mode) = opt(e, "executionMode")
                .or_else(|| old.as_ref().and_then(|x| opt(x, "executionMode")))
            {
                if !matches!(mode, "vendor" | "managed")
                    || !matches!(kind, "pi" | "dsh" | "codex")
                    || (mode == "vendor" && !cfg!(target_os = "macos"))
                {
                    return fail("Vendor execution requires a supported macOS CLI");
                }
                data["executionMode"] = json!(mode);
            } else if cfg!(target_os = "macos")
                && old.is_none()
                && matches!(kind, "pi" | "dsh" | "codex")
            {
                data["executionMode"] = json!("vendor");
            }
            if kind != "native" {
                if let Some(instance) = old.as_ref().and_then(|entry| opt(entry, "instanceId")) {
                    data["instanceId"] = json!(instance);
                } else if old.is_none() {
                    data["instanceId"] = json!(random_id(db)?);
                }
            }
            if let Some(profile) = opt(e, "providerProfile") {
                if !matches!(kind, "dsh" | "pi" | "codex")
                    || profile.len() > 128
                    || profile.chars().any(char::is_control)
                {
                    return fail("Unsupported registered provider profile");
                }
                data["providerProfile"] = json!(profile);
            }
            if let Some(endpoint) = opt(e, "expectedEndpoint") {
                let u = reqwest::Url::parse(endpoint)
                    .map_err(|_| Failure("Invalid provider endpoint URL".into()))?;
                if !matches!(kind, "pi" | "codex")
                    || data["providerProfile"].is_null()
                    || !matches!(u.scheme(), "https" | "http")
                    || u.host_str().is_none()
                    || !u.username().is_empty()
                    || u.password().is_some()
                    || u.fragment().is_some()
                    || u.query().is_some()
                {
                    return fail(
                        "Choose a configured provider and a credential-free HTTP(S) base URL",
                    );
                }
                data["expectedEndpoint"] = json!(u.as_str());
            }
            if let Some(policy) = opt(e, "officialSubagents") {
                if !crate::external_agent::supports_subagent_control(kind)
                    || !matches!(policy, "allowed" | "disabled")
                {
                    return fail("This driver has no verified official subagent control");
                }
                data["officialSubagents"] = json!(policy);
            }
            if matches!(kind, "dsh" | "codex") {
                let profile = match e.get("accountProfile") {
                    Some(v) => v
                        .as_str()
                        .ok_or_else(|| Failure("Invalid CLI account profile".into()))?,
                    None => old
                        .as_ref()
                        .and_then(|x| x["accountProfile"].as_str())
                        .unwrap_or("managed"),
                };
                if !matches!(profile, "managed" | "official") {
                    return fail("Invalid CLI account profile");
                }
                data["accountProfile"] = json!(profile);
            }
            if kind == "custom" {
                if !FsPath::new(exe).is_absolute() {
                    return fail("A one-shot executable must be an absolute path");
                }
                if ["model", "effort"]
                    .iter()
                    .any(|field| opt(e, field).is_some() && !appointment::accepts(e, field))
                {
                    return fail("One-shot stdio cannot negotiate models or reasoning effort");
                }
                let timeout = match e.get("timeoutMs") {
                    None => 300000,
                    Some(x) => x
                        .as_u64()
                        .filter(|n| (1..=900000).contains(n))
                        .ok_or_else(|| Failure("Invalid one-shot timeout".into()))?,
                };
                let args = match e.get("args") {
                    None => vec![],
                    Some(x) => x
                        .as_array()
                        .filter(|x| x.len() <= 128)
                        .ok_or_else(|| Failure("Invalid argument list".into()))?
                        .iter()
                        .map(|a| {
                            a.as_str()
                                .filter(|s| s.len() <= 8192 && !s.contains('\0'))
                                .ok_or_else(|| Failure("Invalid executable argument".into()))
                        })
                        .collect::<R<Vec<_>>>()?,
                };
                data["args"] = json!(args);
                data["timeoutMs"] = json!(timeout);
            }
            db.execute("INSERT INTO collab_registry VALUES(?,?) ON CONFLICT(id) DO UPDATE SET data=excluded.data",params![key,data.to_string()])?;
            Ok(data)
        }
        _ => fail("Unknown registration action"),
    }
}
pub(super) fn add_member(db: &Connection, p: &str, data: &Value) -> R<Value> {
    session_delete::guard_member_binding(db, opt(data, "sessionId"))?;
    let key = member_id(data)?;
    if let Some(root) = opt(data, "teamRootId") {
        let session = team::owner_session(db, p, root)?;
        session_delete::guard_member_binding(db, session.as_deref())?;
    }
    let old = read_json(
        db,
        "SELECT data FROM collab_members WHERE project=? AND id=?",
        params![p, key],
    )?;
    session_delete::guard_member_binding(db, old.as_ref().and_then(|m| opt(m, "sessionId")))?;
    let reappointed = old.as_ref().is_some_and(|prev| {
        prev["registrationId"] != data["registrationId"]
            || (opt(prev, "sessionId").is_some() && prev["sessionId"] != data["sessionId"])
    });
    // Names and prompts may change. A new appointment must not receive a previous
    // appointment's pending mail, even after switching back to the same executor.
    let mut saved = data.clone();
    if reappointed {
        saved["appointmentId"] = json!(random_id(db)?);
    } else if let Some(token) = old.as_ref().and_then(|prev| prev.get("appointmentId")) {
        saved["appointmentId"] = token.clone();
    }
    let data = &saved;
    db.execute(
        "INSERT INTO collab_members VALUES(?,?,?,?) ON CONFLICT(project,id) DO UPDATE
        SET session=excluded.session,data=excluded.data",
        params![p, key, opt(data, "sessionId"), data.to_string()],
    )?;
    if let Some(prev) = old.as_ref() {
        terminal::appointment_changed(db, p, key, reappointed, prev, data)?;
        if reappointed
            || [
                "enabled",
                "contacts",
                "managerId",
                "canBroadcast",
                "subscriptions",
                "sendTypes",
                "receiveTypes",
            ]
            .iter()
            .any(|field| prev[*field] != data[*field])
        {
            gate::recheck_member(db, p, key, reappointed)?;
        }
        let mut st=db.prepare("SELECT d.id,d.sender,d.recipient,json_extract(e.payload,'$.type') FROM collab_deliveries d
            JOIN collab_events e ON e.project=d.project AND e.seq=d.seq WHERE d.project=?1
            AND (sender=?2 OR recipient=?2) AND ack=0 AND NOT EXISTS(SELECT 1 FROM collab_withdrawals x
            WHERE x.project=d.project AND x.delivery=d.id)")?;
        let pending = st
            .query_map(params![p, key], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (id, sender, to, kind) in pending {
            let retire_return =
                kind == "task.result" && terminal::retired_delivery(db, p, &id, &sender, &to)?;
            if !retire_return
                && (reappointed
                    || !mail::visible(db, p, &sender, &member(db, p, &to)?, &kind, &id)?)
            {
                db.execute(
                    "INSERT OR IGNORE INTO collab_withdrawals VALUES(?,?,'member_mandate_changed')",
                    params![p, id],
                )?;
                append(
                    db,
                    p,
                    "message.undeliverable",
                    Some(&to),
                    None,
                    None,
                    &json!({"deliveryId":id,"reason":"member_mandate_changed"}),
                )?;
            }
        }
    }
    if opt(data, "sessionId").is_some()
        && opt(data, "sessionId") != old.as_ref().and_then(|m| opt(m, "sessionId"))
        && source::has_journal(db)?
    {
        let s = id(data, "sessionId")?;
        // Earlier facts can belong to another project or an earlier appointment.
        let through: i64 = db.query_row(
            "SELECT coalesce(max(sequence),0) FROM journal.session_events WHERE session_id=?",
            [s],
            |r| r.get(0),
        )?;
        db.execute("INSERT INTO collab_sources VALUES(?,?,?) ON CONFLICT(project,session) DO UPDATE SET through=excluded.through",params![p,s,through])?;
    }
    append(
        db,
        p,
        "member.updated",
        Some(key),
        None,
        None,
        &json!({"revision":data["revision"]}),
    )?;
    Ok(saved)
}
pub(super) const CENTER_NAME: &str = "中心Agent";

pub(super) fn coordinator(db: &Connection, p: &str, s: &str, run: Option<&str>) -> R<Value> {
    verify_session(db, p, s)?;
    scope_domain::attach(db, p, s)?;
    if let Ok(existing) = actor(db, p, s) {
        return team::initialize(db, p, existing, false);
    }
    let key = format!("coordinator-{s}");
    if read_json(
        db,
        "SELECT data FROM collab_members WHERE project=? AND id=?",
        params![p, key],
    )?
    .is_some()
    {
        return fail("Coordinator mandate revoked");
    }
    let granted = add_member(
        db,
        p,
        &json!({"id":key,"plannerMandate":true,"name":CENTER_NAME,"registrationId":"native","sessionId":s,"enabled":true,"canDelegate":true,"canBroadcast":false,"contacts":[],"subscriptions":[],"revision":1}),
    )?;
    if let Some(run) = run {
        db.execute("UPDATE collab_sources SET through=(SELECT sequence-1 FROM journal.session_events WHERE session_id=? AND run_id=? AND event_type='run.started' ORDER BY sequence LIMIT 1) WHERE project=? AND session=?",params![s,run,p,s])?;
    }
    team::initialize(db, p, granted, true)
}
pub(super) fn bind(db: &Connection, p: &str, v: &Value) -> R<Value> {
    let s = id(v, "sessionId")?;
    verify_session(db, p, s)?;
    let mut data = enabled_member(db, p, id(v, "memberId")?)?;
    if registration(db, id(&data, "registrationId")?)?["kind"] != "native" {
        return fail("External member cannot bind a native Session");
    }
    if let Some(current) = opt(&data, "sessionId") {
        return if current == s {
            Ok(data)
        } else {
            fail("Member already has a different Session")
        };
    }
    data["sessionId"] = json!(s);
    data["revision"] = json!(data["revision"].as_i64().unwrap_or(0) + 1);
    add_member(db, p, &data)
}
pub(super) fn related(a: &Value, b: &Value) -> bool {
    let aid = a["id"].as_str();
    let bid = b["id"].as_str();
    (opt(a, "teamRootId") == opt(b, "teamRootId"))
        && a["enabled"] == true
        && b["enabled"] == true
        && (opt(a, "managerId") == bid
            || opt(b, "managerId") == aid
            || (a["contacts"]
                .as_array()
                .is_some_and(|l| l.contains(&b["id"]))
                && b["contacts"]
                    .as_array()
                    .is_some_and(|l| l.contains(&a["id"]))))
}
pub(super) fn may_send(sender: &Value, recipient: &Value, kind: &str) -> bool {
    related(sender, recipient) && types_allow(sender, recipient, kind)
}
pub(super) fn types_allow(sender: &Value, recipient: &Value, kind: &str) -> bool {
    fn allows(member: &Value, key: &str, kind: &str) -> bool {
        member.get(key).is_none_or(|allowed| {
            allowed
                .as_array()
                .is_some_and(|list| list.iter().any(|v| v == kind || v == "*"))
        })
    }
    kind == "task.result"
        || (allows(sender, "sendTypes", kind) && allows(recipient, "receiveTypes", kind))
}
pub(super) fn may_delegate(a: &Value, b: &Value) -> bool {
    a["canDelegate"] == true && related(a, b)
}

/// Durable IDs stay valid for older callers. Resolve names only among contacts
/// permitted for this operation, so unrelated registrations cannot introduce ambiguity.
pub(super) fn resolve_recipient(
    db: &Connection,
    p: &str,
    address: &str,
    allowed: impl Fn(&Value) -> bool,
) -> R<Value> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_members WHERE project=? AND id=?)",
        params![p, address],
        |row| row.get::<_, bool>(0),
    )? {
        let target = enabled_member(db, p, address)?;
        return if allowed(&target) {
            Ok(target)
        } else {
            fail("Recipient is outside the current communication mandate")
        };
    }
    let matches = json_rows(db, "SELECT m.data FROM collab_members m
        JOIN collab_registry r ON r.id=json_extract(m.data,'$.registrationId')
        WHERE m.project=?1 AND json_extract(m.data,'$.name')=?2
        AND json_extract(m.data,'$.enabled') IS 1 AND json_extract(r.data,'$.enabled') IS 1
        AND (m.session IS NULL OR EXISTS(SELECT 1 FROM collab_session_identity c WHERE c.session_id=m.session AND c.project_id=m.project))",
        params![p,address])?;
    let scoped = matches
        .into_iter()
        .map(|m| team::with_root(db, p, m))
        .collect::<R<Vec<_>>>()?;
    let mut by_name: Vec<_> = scoped.into_iter().filter(allowed).collect();
    match by_name.len() {
        1 => Ok(by_name.pop().unwrap()),
        0 => fail("No eligible project contact matches this recipient"),
        _ => Err(Failure(format!(
            "Ambiguous recipient name {address:?}; choose one of these project contacts: {}",
            by_name
                .iter()
                .filter_map(|m| opt(m, "id"))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}
/// An address longer than a display name can only designate an exact stored
/// member ID. Both paths apply the caller's communication mandate.
pub(super) fn resolve_member_address(
    db: &Connection,
    project: &str,
    address: &Value,
    allowed: impl Fn(&Value) -> bool,
) -> R<Value> {
    let Some(address) = address.as_str().filter(|s| !s.trim().is_empty()) else {
        return fail("Invalid recipient");
    };
    if address.len() <= 65536 {
        return resolve_recipient(db, project, address, allowed);
    }
    let member = enabled_member(db, project, address)?;
    if !allowed(&member) {
        return fail("Recipient is outside the current communication mandate");
    }
    Ok(member)
}
// Queued work, checkpoints and renewable native claims still need their
// original executor. An already running external driver instead observes
// revocation at its next handshake (see external_inbox::offer).
fn needs_executor(db: &Connection, project: &str, member: &str) -> R<bool> {
    Ok(db.query_row(
        concat!(
            include_str!("attempt_lifetime.sql"),
            "SELECT EXISTS(
                SELECT 1 FROM outstanding_attempts a
                JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
                WHERE a.project=? AND t.member=?
                AND (a.status!='running' OR a.data->>'$.registration.kind'='native')
            )"
        ),
        params![project, member],
        |row| row.get(0),
    )?)
}

pub(super) fn project_action(db: &Connection, p: &str, a: &str, v: &Value) -> R<Value> {
    if a == "rule.preview" {
        let r = read_json(
            db,
            "SELECT data FROM collab_rules WHERE project=? AND id=?",
            params![p, id(v, "ruleId")?],
        )?
        .ok_or_else(|| Failure("Unknown project rule".into()))?;
        let target = id(&r, "targetId")?;
        team::require_target(db, p, v, target)?;
        let ok = enabled_member(db, p, target).is_ok();
        return Ok(
            json!({"eligible":ok,"targetId":target,"reason":if ok{"Eligible target"}else{"Member or registration unavailable"},"enabled":r["enabled"]}),
        );
    }
    let e = &v["entity"];
    // Members and user-defined rules have separate identifier contracts.
    let (key, table) = if a == "member.save" {
        (member_id(e)?, "collab_members")
    } else {
        (id(e, "id")?, "collab_rules")
    };
    let old = read_json(
        db,
        &format!("SELECT data FROM {table} WHERE project=? AND id=?"),
        params![p, key],
    )?;
    if a == "member.save"
        && old.as_ref().is_some_and(|m| {
            matches!(
                opt(m, "lifecycle"),
                Some("draining" | "stopping" | "retired")
            )
        })
    {
        return fail("Appointment is closing or retired");
    }
    let rev = revision(v, old.as_ref())?;
    let name = req(e, "name")?;
    let enabled = bool_field(e, "enabled", true)?;
    if a == "member.save" {
        let reg = registration(db, id(e, "registrationId")?)?;
        if old
            .as_ref()
            .is_some_and(|prev| prev["registrationId"] != reg["id"])
            && needs_executor(db, p, key)?
        {
            return fail(
                "Wait for this member's active assignments to finish before switching executors",
            );
        }
        if opt(&reg, "scopeSessionId").is_some_and(|s| Some(s) != opt(v, "scopeSessionId")) {
            return fail("Private executor belongs to another collaboration conversation");
        }
        let mut data = json!({"id":key,"name":name,"registrationId":reg["id"],"enabled":enabled,"revision":rev,
          "contacts":strings(e,"contacts")?,"subscriptions":strings(e,"subscriptions")?,"canDelegate":bool_field(e,"canDelegate",false)?,"canBroadcast":bool_field(e,"canBroadcast",false)?});
        if ["model", "effort"]
            .iter()
            .any(|field| opt(e, field).is_some() && !appointment::accepts(&reg, field))
        {
            return fail("One-shot stdio cannot negotiate models or reasoning effort");
        }
        if key.starts_with('@') {
            return fail("Reserved member identifier");
        }
        for field in ["sendTypes", "receiveTypes"] {
            if e.get(field).is_some() {
                data[field] = json!(strings(e, field)?);
            }
        }
        let adopt = bool_field(v, "adoptRegistration", false)?;
        let previous = old
            .as_ref()
            .filter(|member| member["registrationId"] == reg["id"]);
        let mut defaults = if !adopt {
            previous
                .and_then(|m| m.get("registrationDefaults"))
                .cloned()
                .unwrap_or(reg.clone())
        } else {
            reg.clone()
        };
        defaults.as_object_mut().unwrap().remove("probe");
        data["registrationRevision"] = defaults["revision"].clone();
        data["registrationDefaults"] = defaults;
        // Installation identity belongs to the role, even when its executor changes.
        if let Some(before) = &old {
            for field in ["templateId", "templateMemberKey", "templateRevision"] {
                if let Some(value) = before.get(field) {
                    data[field] = value.clone();
                }
            }
        }
        if let Some(before) = previous {
            for field in ["templateModel", "templateEffort"] {
                if let Some(value) = before.get(field) {
                    data[field] = value.clone();
                }
            }
        }
        if old.as_ref().is_some_and(|v| v["plannerMandate"] == true) {
            data["plannerMandate"] = json!(true);
            for field in [
                "failureReviewerId",
                "failureReviewerSource",
                "classicTeam",
                "classicPreviousCustomization",
            ] {
                if let Some(value) = old.as_ref().and_then(|m| m.get(field)) {
                    data[field] = value.clone();
                }
            }
            if let Some(policy) = old.as_ref().and_then(|m| m.get("allowCustomMembers")) {
                data["allowCustomMembers"] = policy.clone();
            }
            if let Some(owner) = old.as_ref().and_then(|m| opt(m, "ownerSessionId")) {
                data["ownerSessionId"] = json!(owner);
            }
            if old.as_ref().is_some_and(|m| m["teamInitialized"] == true) {
                data["teamInitialized"] = json!(true);
            }
            if old.as_ref().and_then(|m| opt(m, "sessionId")) != opt(e, "sessionId") {
                return fail("A coordinator is bound to its own conversation");
            }
            if opt(e, "managerId").is_some() {
                return fail("A conversation coordinator cannot report to another member");
            }
        }
        if let Some(s) = opt(e, "sessionId") {
            if reg["kind"] != "native" {
                return fail("External member cannot bind a native Session");
            }
            verify_session(db, p, s)?;
            data["sessionId"] = json!(s);
        }
        if let Some(manager) = opt(e, "managerId") {
            let mut next = Some(manager.to_string());
            let mut seen = std::collections::HashSet::from([key.to_string()]);
            while let Some(m) = next {
                if !seen.insert(m.clone()) {
                    return fail("Cyclic manager delegation");
                }
                next = opt(&member(db, p, &m)?, "managerId").map(str::to_string);
            }
            data["managerId"] = json!(manager);
        }
        for contact in strings(e, "contacts")? {
            if contact == key {
                return fail("Contact points to self");
            }
            member(db, p, &contact)?;
        }
        if let Some(first) = e
            .get("firstWork")
            .or_else(|| old.as_ref().and_then(|m| m.get("firstWork")))
        {
            if !matches!(first.as_str(), Some("assignment" | "inbox")) {
                return fail("Invalid first work policy");
            }
            data["firstWork"] = first.clone();
        }
        for k in ["model", "effort", "roleDescription"] {
            if let Some(x) = opt(e, k) {
                data[k] = json!(x);
            }
        }
        team::bind_edges(db, p, v, old.as_ref(), &mut data)?;
        let saved = add_member(db, p, &data)?;
        if let Some(changes) = v.get("reciprocalContacts") {
            id(v, "scopeSessionId")?;
            let peers = changes
                .as_array()
                .ok_or_else(|| Failure("Invalid contact changes".into()))?;
            let mut seen = std::collections::HashSet::new();
            for change in peers {
                let peer = member_id(change)?;
                if peer == key || !seen.insert(peer) {
                    return fail("Choose distinct contacts");
                }
                team::require_target(db, p, v, peer)?;
                let other = member(db, p, peer)?;
                retirement::admit(&other)?;
                if other["revision"] != change["revision"] {
                    return fail("Contact revision changed");
                }
                let connected = data["contacts"]
                    .as_array()
                    .is_some_and(|list| list.contains(&other["id"]));
                appointment::set_contact(db, p, other, key, connected)?;
            }
        }
        team::remember_edit(db, p, key, v)?;
        return Ok(saved);
    }
    let target = id(e, "targetId")?;
    team::require_target(db, p, v, target)?;
    if let Some(prior) = old.as_ref() {
        team::require_target(db, p, v, id(prior, "targetId")?)?;
    }
    member(db, p, target)?;
    let source = req(e, "source")?;
    let mut rule = json!({"id":key,"name":name,"source":source,"targetId":target,"enabled":enabled,"eventType":opt(e,"eventType").unwrap_or(""),"tag":opt(e,"tag").unwrap_or(""),"revision":rev});
    let mut interval = None;
    match source {
        "timer" => {
            let seconds = e["intervalSeconds"]
                .as_i64()
                .filter(|s| (1..=31_536_000).contains(s))
                .ok_or_else(|| Failure("Invalid timer interval".into()))?;
            rule["intervalSeconds"] = json!(seconds);
            interval = Some(seconds);
        }
        "event" => {
            let kind = req(e, "eventType")?;
            if !matches!(
                kind,
                "message.sent" | "run.settled" | "agent.task.completed" | "source.received"
            ) {
                return fail("Unsupported duty source event");
            }
        }
        _ => return fail("Unknown duty source"),
    }
    db.execute(
        "INSERT INTO collab_rules VALUES(?,?,?,unixepoch()+?) ON CONFLICT(project,id) DO UPDATE
        SET data=excluded.data,due=excluded.due",
        params![p, key, rule.to_string(), interval],
    )?;
    let newseq = append(
        db,
        p,
        "rule.updated",
        Some(target),
        None,
        None,
        &json!({"ruleId":key,"revision":rev}),
    )?;
    rule["lastSequence"] = json!(newseq); // Edits start observing new occurrences.
    db.execute(
        "UPDATE collab_rules SET data=? WHERE project=? AND id=?",
        params![rule.to_string(), p, key],
    )?;
    team::remember_edit(db, p, target, v)?;
    Ok(rule)
}
pub(super) fn members(db: &Connection, p: &str) -> R<Vec<Value>> {
    json_rows(
        db,
        "SELECT data FROM collab_members WHERE project=? ORDER BY id",
        [p],
    )?
    .into_iter()
    .map(|m| team::with_root(db, p, m))
    .collect()
}
pub(super) fn context(db: &Connection, s: &str, run: Option<&str>) -> R<Value> {
    let p = scope_domain::runtime_domain(db, s, run)?;
    let routing_address = p.as_deref().unwrap_or(s);
    let mut out = json!({"projectId":routing_address,"memberId":null,"members":[],"tasks":[],"throughSequence":0});
    let Some(p) = p else { return Ok(out) };
    source::catchup(db, &p)?;
    // An ordinary classified chat does not acquire member read access.
    let Ok(me) = actor(db, &p, s) else {
        return Ok(out);
    };
    if me["plannerMandate"] == true
        && !run.is_some_and(|r| source::require_planner(db, s, r).is_ok())
    {
        return Ok(out);
    }
    let peers = match team::root_for_member(db, &p, member_id(&me)?)? {
        Some(root) => team::members_for_root(db, &p, &root)?,
        None => members(db, &p)?,
    };
    let visible: Vec<_> = peers
        .into_iter()
        .filter(|m| {
            m["id"] == me["id"]
                || (related(&me, m)
                    && enabled_member(db, &p, m["id"].as_str().unwrap_or("")).is_ok())
        })
        .collect();
    let actor_id = member_id(&me)?;
    // Only the run owning a dependency can re-arm it after answering a question.
    // No observation of the team bus or another member's inbox is needed.
    if let Some(run) = run {
        let active = db.query_row(
            "SELECT t.data->>'$.classic.stage',t.data->>'$.inboxWake' FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
             WHERE a.project=? AND a.session=? AND a.run=? AND a.status='running' AND t.member=?",
            params![p,s,run,actor_id], |row| Ok((row.get::<_,Option<String>>(0)?, row.get::<_,Option<bool>>(1)?))).optional()?;
        if let Some((stage, inbox)) = active {
            if let Some(stage) = stage {
                out["activeClassicStage"] = json!(stage);
            }
            if inbox == Some(true) {
                out["inboxWake"] = json!(true);
            }
        }
        if me["plannerMandate"] == true {
            let ticket: Option<String> = db.query_row(
                "SELECT w.reply_to FROM collab_waits w JOIN collab_tasks t ON t.project=w.project AND t.id=w.reply_to
                 WHERE w.project=? AND w.run=? AND w.member=? AND t.data->>'$.classic.coordinatorId'=w.member
                 ORDER BY w.rowid DESC LIMIT 1", params![p,run,actor_id],|row|row.get(0)).optional()?;
            if let Some(ticket) = ticket {
                if let Some(question) = mail::blocking_classic_question(db, &p, actor_id, &ticket)?
                {
                    out["blockingClassicQuestion"] = json!(question);
                }
                out["waitingClassicOrder"] = json!(ticket);
            }
        }
    }
    let delegated: Vec<_> = visible
        .iter()
        .filter(|m| may_delegate(&me, m))
        .map(member_id)
        .collect::<R<_>>()?;
    let managed: Vec<_> = visible
        .iter()
        .filter(|m| may_delegate(&me, m) && opt(m, "managerId") == Some(actor_id))
        .map(member_id)
        .collect::<R<_>>()?;
    let mut tasks = scoped_view::task_summaries(
        db,
        "t.member=?2 OR t.member IN (SELECT value FROM json_each(?3)) OR
        (t.data->>'$.requestedBy'=?2 AND t.member IN (SELECT value FROM json_each(?4)))",
        params![
            p,
            actor_id,
            serde_json::to_string(&managed)?,
            serde_json::to_string(&delegated)?
        ],
    )?;
    for task in &mut tasks {
        model_view::task(task);
    }
    let reviewers: Vec<_> = visible
        .iter()
        .filter(|m| opinion::reviewer_allowed(db, &me, m).is_ok())
        .map(|m| &m["id"])
        .collect();
    appointment::capabilities(db, &me, &mut out)?;
    out["opinionReviewerIds"] = json!(reviewers);
    out["members"] = json!(visible
        .into_iter()
        .map(model_view::member)
        .collect::<Vec<_>>());
    out["memberId"] = me["id"].clone();
    out["tasks"] = Value::Array(tasks);
    out["throughSequence"] = json!(team_bus::head_for_member(db, &p, &me)?);
    Ok(out)
}
pub(super) fn snapshot(db: &Connection, p: &str) -> R<Value> {
    let last = seq(db, p)?;
    Ok(
        json!({"projectId":p,"throughSequence":last,"evidenceRequests":network::list(db,p)?,"reviewRoutes":gate::routes(db,p)?,"messageReviews":gate::records(db,p)?,"waiting":mail::waiting(db,p)?,"members":members(db,p)?,"tasks":work::tasks(db,p)?,"rules":json_rows(db,"SELECT data FROM collab_rules WHERE project=? ORDER BY id",[p])?,
    "events":source::event_page(db,p,(last-100).max(0))?["events"]}),
    )
}
