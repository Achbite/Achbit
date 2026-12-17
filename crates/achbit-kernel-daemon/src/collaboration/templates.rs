use super::*;
use std::collections::{HashMap, HashSet};

pub(super) fn seed(db: &Connection) -> R<()> {
    let template = json!({"id":"native-executor","name":"原生执行员","revision":1,"members":[{
        "id":"executor","name":"执行员","registrationId":"native","roleDescription":"处理项目经理分配的执行任务。"
    }]});
    db.execute(
        "INSERT OR IGNORE INTO collab_templates SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM collab_template_removals WHERE id=?1)",
        params!["native-executor", template.to_string()],
    )?;
    Ok(())
}
pub(super) fn list(db: &Connection) -> R<Vec<Value>> {
    json_rows(db, "SELECT data FROM collab_templates ORDER BY id", [])
}
// Install managers first so reversing a valid reporting edge does not form a
// temporary cycle through an old edge. The caller still sees template order.
fn reporting_order(roles: &[Value]) -> R<Vec<usize>> {
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut ordered = Vec::with_capacity(roles.len());
    let mut ids = HashSet::with_capacity(roles.len());
    for (index, role) in roles.iter().enumerate() {
        ids.insert(id(role, "id")?);
        if let Some(manager) = opt(role, "managerId") {
            children.entry(manager).or_default().push(index);
        } else {
            ordered.push(index);
        }
    }
    if children.keys().any(|manager| !ids.contains(manager)) {
        return fail("Unknown template manager");
    }
    let mut next = 0;
    while next < ordered.len() {
        let manager = id(&roles[ordered[next]], "id")?;
        if let Some(reports) = children.remove(manager) {
            ordered.extend(reports);
        }
        next += 1;
    }
    if ordered.len() != roles.len() {
        return fail("Cyclic template delegation");
    }
    Ok(ordered)
}
pub(super) fn save(
    db: &Connection,
    command: &Value,
    profiles: model_config::Profiles<'_>,
) -> R<Value> {
    let entity = &command["entity"];
    let key = id(entity, "id")?;
    let old = read_json(db, "SELECT data FROM collab_templates WHERE id=?", [key])?;
    if old.is_none()
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_template_removals WHERE id=?)",
            [key],
            |r| r.get::<_, bool>(0),
        )?
    {
        return fail("Use a new identity for a new template");
    }
    let revision = entities::revision(command, old.as_ref())?;
    let raw = entity["members"]
        .as_array()
        .filter(|list| !list.is_empty() && list.len() <= 128)
        .ok_or_else(|| Failure("Template requires one to 128 member definitions".into()))?;
    let mut keys = HashSet::new();
    let mut definitions = Vec::new();
    for input in raw {
        let member = id(input, "id")?;
        if !keys.insert(member) {
            return fail("Duplicate template member key");
        }
        let mut value = json!({"id":member,"name":req(input,"name")?,
            "contacts":strings(input,"contacts")?,"subscriptions":strings(input,"subscriptions")?,
            "canDelegate":bool_field(input,"canDelegate",false)?,"canBroadcast":bool_field(input,"canBroadcast",false)?});
        if input.get("registrationId").is_some() {
            let reg = shared_executor(db, input)?;
            value["registrationId"] = reg["id"].clone();
        } else if opt(input, "model").is_some() || opt(input, "effort").is_some() {
            return fail("Select an executor before setting a default model or effort");
        }
        for field in ["sendTypes", "receiveTypes"] {
            if input.get(field).is_some() {
                value[field] = json!(strings(input, field)?);
            }
        }
        for field in ["roleDescription", "model", "effort", "managerId"] {
            if let Some(s) = opt(input, field) {
                value[field] = json!(s);
            }
        }
        model_config::normalize_member(db, &mut value, profiles)?;
        definitions.push(value);
    }
    for input in &definitions {
        if strings(input, "contacts")?
            .iter()
            .any(|to| !keys.contains(to.as_str()) || input["id"] == to.as_str())
        {
            return fail("Invalid template contact");
        }
    }
    reporting_order(&definitions)?;
    let mut template =
        json!({"id":key,"name":req(entity,"name")?,"revision":revision,"members":definitions});
    if let Some(role) = opt(entity, "failureReviewerRoleId") {
        let definition = definitions
            .iter()
            .find(|d| d["id"] == role)
            .ok_or_else(|| Failure("Unknown failure reviewer role".into()))?;
        if definition.get("registrationId").is_some() {
            check_reviewer(&shared_executor(db, definition)?)?;
        }
        template["failureReviewerRoleId"] = json!(role);
    }
    db.execute(
        "INSERT INTO collab_templates VALUES(?,?) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
        params![key, template.to_string()],
    )?;
    Ok(template)
}
pub(super) fn delete(db: &Connection, v: &Value) -> R<Value> {
    let key = id(v, "templateId")?;
    let request = id(v, "requestId")?;
    let revision = v["expectedRevision"]
        .as_i64()
        .ok_or_else(|| Failure("Template revision required".into()))?;
    let done = json!({"templateId":key,"revision":revision,"state":"deleted"});
    if let Some((old_request, old_rev)) = db
        .query_row(
            "SELECT request,revision FROM collab_template_removals WHERE id=?",
            [key],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
    {
        if old_request == request && revision == old_rev {
            return Ok(done);
        }
        return fail("Template already removed");
    }
    let current = read_json(db, "SELECT data FROM collab_templates WHERE id=?", [key])?
        .ok_or_else(|| Failure("Unknown template".into()))?;
    entities::revision(v, Some(&current))?;
    db.execute("DELETE FROM collab_installations WHERE template=?", [key])?;
    db.execute("DELETE FROM collab_templates WHERE id=?", [key])?;
    db.execute(
        "INSERT INTO collab_template_removals VALUES(?,?,?)",
        params![key, request, revision],
    )?;
    Ok(done)
}

fn shared_executor(db: &Connection, role: &Value) -> R<Value> {
    let reg = registration(db, id(role, "registrationId")?)?;
    if reg["scopeSessionId"].is_string() {
        return fail("A reusable template requires a shared executor");
    }
    if ["model", "effort"]
        .iter()
        .any(|field| opt(role, field).is_some() && !appointment::accepts(&reg, field))
    {
        return fail("One-shot stdio cannot negotiate models or reasoning effort");
    }
    Ok(reg)
}

fn check_reviewer(reg: &Value) -> R<()> {
    if !matches!(opt(reg, "kind"), Some("native" | "pi" | "dsh" | "codex"))
        || reg["launchMode"] == "manual"
        || reg["enabled"] != true
        || reg["pendingRemoval"] == true
    {
        return fail(
            "Failure reviewer requires an enabled automatic executor with attempt inspection",
        );
    }
    Ok(())
}

pub(super) fn apply(
    db: &Connection,
    project: &str,
    command: &Value,
    profiles: model_config::Profiles<'_>,
) -> R<Value> {
    install(
        db,
        project,
        command,
        bool_field(command, "rememberAsDefault", true)?,
        profiles,
    )
}

// The workflow uses the same role bindings, contacts and revision checks as Settings.
// Its installation is local to the selected conversation.
pub(super) fn install(
    db: &Connection,
    project: &str,
    command: &Value,
    remember: bool,
    profiles: model_config::Profiles<'_>,
) -> R<Value> {
    let key = id(command, "templateId")?;
    let mut template = read_json(db, "SELECT data FROM collab_templates WHERE id=?", [key])?
        .ok_or_else(|| Failure("Unknown template".into()))?;
    if template["revision"] != command["templateRevision"] {
        return fail("Template revision changed");
    }
    let root = team::command_root(db, project, command)?;
    let manager = opt(command, "managerId").or(root.as_deref());
    if let Some(manager) = manager {
        team::require_target(db, project, command, manager)?;
        enabled_member(db, project, manager)?;
    }
    let reviewer = opt(&template, "failureReviewerRoleId").map(str::to_owned);
    let mut members = template["members"].take();
    let definitions = members
        .as_array_mut()
        .ok_or_else(|| Failure("Invalid template".into()))?;
    // Resolve every slot on a private copy before writing identities or edges.
    let overrides = bindings::read(command)?;
    let mut matched = 0;
    for role in definitions.iter_mut() {
        let key = id(role, "id")?.to_owned();
        if let Some(binding) = overrides.get(key.as_str()) {
            matched += 1;
            bindings::merge(role, binding)?;
        }
        if role.get("registrationId").is_none() {
            return fail(&format!("Select an executor for template role {key}"));
        }
        let reg = shared_executor(db, role)?;
        if reg["kind"] == "native" {
            model_config::normalize(role, profiles)?;
        }
        if reg["enabled"] != true || reg["pendingRemoval"] == true {
            return fail(&format!("Executor unavailable for template role {key}"));
        }
        if reviewer.as_deref() == Some(&key) {
            check_reviewer(&reg)?;
        }
    }
    if matched != overrides.len() {
        return fail("Unknown template role binding");
    }
    let definitions = definitions.as_slice();
    let root = match manager {
        Some(m) => team::root_for_member(db, project, m)?,
        None => None,
    };
    let mut ids = HashMap::new();
    for definition in definitions {
        let local = id(definition, "id")?;
        let existing: Option<String> = db
            .query_row(
                "SELECT member FROM collab_installations
            WHERE project=? AND template=? AND local_key=?",
                params![project, key, local],
                |row| row.get(0),
            )
            .optional()?;
        let existing = match root.as_deref() {
            None => existing,
            Some(root) => {
                // Cloned teams already contain template metadata. Old installations
                // keep their original mapping only in the conversation that owns them.
                let mut matching = team::members_for_root(db, project, root)?
                    .into_iter()
                    .filter(|m| {
                        (m["templateId"] == key && m["templateMemberKey"] == local)
                            || existing
                                .as_ref()
                                .is_some_and(|legacy| m["id"] == legacy.as_str())
                    });
                let found = matching
                    .next()
                    .map(|m| member_id(&m).map(str::to_owned))
                    .transpose()?;
                if matching.next().is_some() {
                    return fail("Ambiguous template installation in this conversation");
                }
                found
            }
        };
        let target = if let Some(target) = existing {
            target
        } else {
            let target = random_id(db)?;
            if root.is_none() {
                db.execute(
                    "INSERT INTO collab_installations VALUES(?,?,?,?)",
                    params![project, key, local, target],
                )?;
            }
            target
        };
        ids.insert(local, target);
    }
    if manager.is_some_and(|m| ids.values().any(|id| id == m)) {
        return fail("Template manager must be outside the installed team");
    }
    let mut applied = vec![Value::Null; definitions.len()];
    // Persist identities before edges so a template may safely use forward
    // references or reciprocal contacts within a single transaction.
    for definition in definitions {
        let target = &ids[id(definition, "id")?];
        if read_json(
            db,
            "SELECT data FROM collab_members WHERE project=? AND id=?",
            params![project, target],
        )?
        .is_none()
        {
            let mut stub = json!({"id":target,"name":definition["name"],"registrationId":definition["registrationId"],"enabled":true,"revision":0,"contacts":[],"subscriptions":[]});
            if let Some(root) = root.as_ref() {
                stub["teamRootId"] = json!(root);
            }
            db.execute(
                "INSERT INTO collab_members(project,id,data) VALUES(?,?,?)",
                params![project, target, stub.to_string()],
            )?;
        }
    }
    for index in reporting_order(definitions)? {
        let definition = &definitions[index];
        let target = &ids[id(definition, "id")?];
        let mut entity = member(db, project, target)?;
        let previous = entity["revision"].clone();
        if entity["registrationId"] != definition["registrationId"] {
            bindings::clear_executor(&mut entity);
        }
        if let Some(binding) = overrides.get(id(definition, "id")?) {
            for field in ["model", "effort"] {
                if binding.get(field).is_some() {
                    entity.as_object_mut().unwrap().remove(field);
                }
            }
        }
        entity["name"] = definition["name"].clone();
        entity["registrationId"] = definition["registrationId"].clone();
        entity["roleDescription"] = definition["roleDescription"].clone();
        for field in ["canDelegate", "canBroadcast", "subscriptions"] {
            if let Some(value) = definition.get(field) {
                entity[field] = value.clone();
            }
        }
        for field in ["sendTypes", "receiveTypes"] {
            if let Some(value) = definition.get(field) {
                entity[field] = value.clone();
            } else {
                entity.as_object_mut().unwrap().remove(field);
            }
        }
        entity["contacts"] = json!(strings(definition, "contacts")?
            .iter()
            .map(|k| &ids[k.as_str()])
            .collect::<Vec<_>>());
        entity["managerId"] = json!(opt(definition, "managerId")
            .map(|k| ids[k].as_str())
            .or(manager));
        let mut saved = entities::project_action(
            db,
            project,
            "member.save",
            &json!({
                "entity":entity,"expectedRevision":previous,"adoptRegistration":true,"rememberAsDefault":false
            }),
        )?;
        saved["templateId"] = json!(key);
        saved["templateMemberKey"] = json!(id(definition, "id")?);
        saved["templateRevision"] = template["revision"].clone();
        saved["templateModel"] = json!(opt(definition, "model").unwrap_or(""));
        saved["templateEffort"] = json!(opt(definition, "effort").unwrap_or(""));
        db.execute(
            "UPDATE collab_members SET data=? WHERE project=? AND id=?",
            params![saved.to_string(), project, target],
        )?;
        applied[index] = saved;
    }
    if let Some(root) = root {
        if let Some(role) = opt(&template, "failureReviewerRoleId") {
            let center = member(db, project, &root)?;
            // An explicit selection already made in this conversation takes precedence.
            if center["failureReviewerId"].is_null()
                || center["failureReviewerSource"] == "coordinator"
            {
                failure_reviewer_config::set(db, project, &center, Some(&ids[role]), "user")?;
            }
        }
        if remember {
            team::remember(db, project, &root)?;
        }
    }
    append(
        db,
        project,
        "template.applied",
        manager,
        None,
        None,
        &json!({"templateId":key,"revision":template["revision"]}),
    )?;
    Ok(json!({"members":applied}))
}
