//! A project reuses configuration. Runtime member identities belong to one chat.
use super::*;
use std::collections::{HashMap, HashSet};

pub(super) fn root_for_member(db: &Connection, p: &str, member_id: &str) -> R<Option<String>> {
    Ok(db.query_row("WITH RECURSIVE ancestors(id,data) AS (
        SELECT id,data FROM collab_members WHERE project=?1 AND id=?2
        UNION SELECT m.id,m.data FROM collab_members m JOIN ancestors a
          ON m.project=?1 AND m.id=json_extract(a.data,'$.managerId')
          WHERE json_extract(a.data,'$.teamRootId') IS NULL AND coalesce(json_extract(a.data,'$.plannerMandate'),0)=0
    ) SELECT coalesce(json_extract(data,'$.teamRootId'),id) FROM ancestors
        WHERE json_extract(data,'$.teamRootId') IS NOT NULL OR json_extract(data,'$.plannerMandate') IS 1 LIMIT 1",
        params![p,member_id], |r| r.get(0)).optional()?)
}

pub(super) fn owner_session(db: &Connection, p: &str, member_id: &str) -> R<Option<String>> {
    let Some(root) = root_for_member(db, p, member_id)? else {
        return Ok(None);
    };
    Ok(db.query_row("SELECT json_extract(data,'$.ownerSessionId') FROM collab_members WHERE project=? AND id=?",params![p,root],|r|r.get(0)).optional()?.flatten())
}

pub(super) fn with_root(db: &Connection, p: &str, mut value: Value) -> R<Value> {
    if value["teamRootId"].is_null() {
        if let Some(root) = root_for_member(db, p, member_id(&value)?)? {
            value["teamRootId"] = json!(root);
        }
    }
    Ok(value)
}

pub(super) fn members_for_root(db: &Connection, p: &str, root: &str) -> R<Vec<Value>> {
    json_rows(db,"WITH RECURSIVE team(id,data) AS (
        SELECT id,data FROM collab_members WHERE project=?1 AND (id=?2 OR json_extract(data,'$.teamRootId')=?2)
        UNION SELECT m.id,m.data FROM collab_members m JOIN team t ON m.project=?1 AND json_extract(m.data,'$.managerId')=t.id
            WHERE json_extract(m.data,'$.teamRootId') IS NULL AND coalesce(json_extract(m.data,'$.plannerMandate'),0)=0
         ) SELECT json_set(data,'$.teamRootId',?2) FROM team WHERE coalesce(json_extract(data,'$.lifecycle'),'active')!='retired' ORDER BY id",params![p,root])
}

// Resolve legacy managers without changing their stable runtime IDs. Write the
// binding on edits so later changes to a reporting line cannot move an identity.
pub(super) fn command_root(db: &Connection, p: &str, v: &Value) -> R<Option<String>> {
    if v.get("scopeSessionId").is_none() {
        return Ok(None);
    }
    let session = id(v, "scopeSessionId")?;
    verify_session(db, p, session)?;
    session_delete::guard_member_binding(db, Some(session))?;
    let owner = actor(db, p, session)?;
    root_for_member(db, p, member_id(&owner)?)?
        .map(Some)
        .ok_or_else(|| Failure("Session has no collaboration team".into()))
}
pub(super) fn require_target(db: &Connection, p: &str, v: &Value, target: &str) -> R<()> {
    if let Some(root) = command_root(db, p, v)? {
        if root_for_member(db, p, target)?.as_deref() != Some(root.as_str()) {
            return fail("Target belongs to another collaboration conversation");
        }
    }
    Ok(())
}
pub(super) fn bind_edges(
    db: &Connection,
    p: &str,
    v: &Value,
    old: Option<&Value>,
    data: &mut Value,
) -> R<()> {
    let mut root = command_root(db, p, v)?;
    let mut edges = Vec::new();
    if let Some(old) = old {
        edges.push(member_id(old)?.to_owned());
    }
    if let Some(m) = opt(data, "managerId") {
        edges.push(m.to_owned());
    }
    edges.extend(strings(data, "contacts")?);
    let roots: HashSet<_> = edges
        .iter()
        .map(|m| root_for_member(db, p, m))
        .collect::<R<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    if roots.len() > 1
        || root
            .as_ref()
            .is_some_and(|r| roots.iter().any(|other| other != r))
    {
        return fail("Member relationships must belong to one collaboration conversation");
    }
    if root.is_none() {
        root = roots.into_iter().next();
    }
    if let Some(r) = root {
        // An unscoped legacy member may acquire its first team via its manager.
        // Never retarget an identity appointed to a different conversation.
        for edge in edges
            .iter()
            .filter(|edge| old.is_none_or(|o| o["id"] != edge.as_str()))
        {
            if root_for_member(db, p, edge)?.as_deref() != Some(&r) {
                return fail("Relationship target is outside this team");
            }
        }
        data["teamRootId"] = json!(r);
    }
    Ok(())
}

fn fields(value: &Value, names: &[&str]) -> Value {
    let mut copy = json!({});
    for name in names {
        if let Some(v) = value.get(name) {
            copy[*name] = v.clone();
        }
    }
    copy
}
fn configuration(db: &Connection, p: &str, root: &str) -> R<Value> {
    let members: Vec<_> = members_for_root(db, p, root)?
        .into_iter()
        .filter(|m| !m["registrationDefaults"]["scopeSessionId"].is_string())
        .collect();
    let mut keys = HashMap::new();
    for (i, m) in members.iter().enumerate() {
        let id = member_id(m)?;
        keys.insert(
            id,
            if id == root {
                "root".into()
            } else {
                format!("m{i}")
            },
        );
    }
    let mut roles = Vec::new();
    for m in &members {
        let mut role = fields(
            m,
            &[
                "name",
                "enabled",
                "roleDescription",
                "firstWork",
                "registrationId",
                "registrationRevision",
                "registrationDefaults",
                "model",
                "effort",
                "templateId",
                "templateMemberKey",
                "templateRevision",
                "templateModel",
                "templateEffort",
                "canDelegate",
                "canBroadcast",
                "sendTypes",
                "receiveTypes",
                "subscriptions",
            ],
        );
        role["key"] = json!(keys[member_id(m)?]);
        if let Some(manager) = opt(m, "managerId").and_then(|v| keys.get(v)) {
            role["manager"] = json!(manager);
        }
        role["contacts"] = json!(strings(m, "contacts")?
            .iter()
            .filter_map(|k| keys.get(k.as_str()))
            .collect::<Vec<_>>());
        if let Some(reviewer) = opt(m, "failureReviewerId").and_then(|k| keys.get(k)) {
            if m["failureReviewerSource"] != "coordinator" {
                role["failureReviewerRole"] = json!(reviewer);
            }
        }
        roles.push(role);
    }
    let mut rules = Vec::new();
    for rule in json_rows(
        db,
        "SELECT data FROM collab_rules WHERE project=? ORDER BY id",
        [p],
    )? {
        if let Some(key) = opt(&rule, "targetId").and_then(|v| keys.get(v)) {
            let mut d = fields(
                &rule,
                &[
                    "name",
                    "source",
                    "enabled",
                    "eventType",
                    "tag",
                    "intervalSeconds",
                ],
            );
            d["target"] = json!(key);
            rules.push(d);
        }
    }
    let mut routes = Vec::new();
    for route in gate::routes(db, p)? {
        if let Some(key) = opt(&route, "reviewerId").and_then(|v| keys.get(v)) {
            let mut d = fields(&route, &["messageType", "enabled", "timeoutSeconds"]);
            d["reviewer"] = json!(key);
            routes.push(d);
        }
    }
    Ok(json!({"members":roles,"rules":rules,"routes":routes}))
}
/// Older editors omitted the scope flag and published project defaults.
/// Current callers, including template materialization, choose it explicitly.
pub(super) fn remember_edit(db: &Connection, p: &str, target: &str, v: &Value) -> R<()> {
    if bool_field(v, "rememberAsDefault", true)? {
        remember(db, p, target)?;
    }
    Ok(())
}

pub(super) fn remember(db: &Connection, p: &str, target: &str) -> R<()> {
    let Some(root) = root_for_member(db, p, target)? else {
        return Ok(());
    };
    let config = configuration(db, p, &root)?;
    let Some(owner) = owner_session(db, p, target)? else {
        return Ok(());
    };
    let Some(default_project) = scope_domain::placement(db, &owner)? else {
        return Ok(());
    };
    db.execute("INSERT INTO collab_team_defaults(project,data) VALUES(?,?) ON CONFLICT(project) DO UPDATE SET data=excluded.data",params![default_project,config.to_string()])?;
    Ok(())
}

/// Activation is serialized with configuration edits by the Host transaction.
/// Older appointments remain in their original tree; only newly created roots
/// materialize the last explicitly saved project configuration.
pub(super) fn initialize(db: &Connection, p: &str, owner: Value, fresh: bool) -> R<Value> {
    if owner["plannerMandate"] != true || owner["teamInitialized"] == true || !fresh {
        return Ok(owner);
    }
    let root = member_id(&owner)?.to_owned();
    let default_project = scope_domain::placement(db, id(&owner, "sessionId")?)?;
    let config = read_json(
        db,
        "SELECT data FROM collab_team_defaults WHERE project=?",
        [&default_project],
    )?;
    db.execute("UPDATE collab_members SET data=json_set(data,'$.teamRootId',?,'$.teamInitialized',json('true'),'$.ownerSessionId',session) WHERE project=? AND id=?",params![root,p,root])?;
    let Some(config) = config else {
        return member(db, p, &root);
    };
    let roles = config["members"]
        .as_array()
        .ok_or_else(|| Failure("Invalid saved collaboration team".into()))?;
    let mut ids = HashMap::new();
    for role in roles {
        let key = id(role, "key")?;
        if ids.contains_key(key) {
            return fail("Duplicate role in saved collaboration team");
        }
        ids.insert(
            key,
            if key == "root" {
                root.clone()
            } else {
                random_id(db)?
            },
        );
    }
    let resolve = |key: &str| {
        ids.get(key)
            .ok_or_else(|| Failure(format!("Unknown saved collaboration role: {key}")))
    };
    resolve("root")?;
    for role in roles {
        let key = id(role, "key")?;
        let mut m = role.clone();
        let obj = m.as_object_mut().unwrap();
        obj.remove("key");
        obj.remove("manager");
        m["id"] = json!(resolve(key)?);
        m["teamRootId"] = json!(root);
        m["revision"] = json!(1);
        if let Some(manager) = opt(role, "manager") {
            m["managerId"] = json!(resolve(manager)?);
        }
        m["contacts"] = json!(strings(role, "contacts")?
            .iter()
            .map(|k| resolve(k))
            .collect::<R<Vec<_>>>()?);
        if key == "root" {
            if let Some(key) = opt(role, "failureReviewerRole") {
                m["failureReviewerId"] = json!(resolve(key)?);
                m["failureReviewerSource"] = json!("user");
                m.as_object_mut().unwrap().remove("failureReviewerRole");
            }
            m["teamInitialized"] = json!(true);
            m["sessionId"] = owner["sessionId"].clone();
            m["ownerSessionId"] = owner["sessionId"].clone();
            m["plannerMandate"] = json!(true);
            m["enabled"] = json!(true);
            m["registrationId"] = json!("native");
            // Initial root already exists. Update the fresh appointment in place.
            db.execute(
                "UPDATE collab_members SET data=? WHERE project=? AND id=?",
                params![m.to_string(), p, root],
            )?;
        } else {
            entities::add_member(db, p, &m)?;
        }
    }
    for d in config["rules"].as_array().into_iter().flatten() {
        let mut rule = d.clone();
        rule["id"] = json!(random_id(db)?);
        rule["targetId"] = json!(resolve(id(d, "target")?)?);
        rule.as_object_mut().unwrap().remove("target");
        entities::project_action(
            db,
            p,
            "rule.save",
            &json!({"entity":rule,"expectedRevision":0,"rememberAsDefault":false}),
        )?;
    }
    for d in config["routes"].as_array().into_iter().flatten() {
        let mut route = d.clone();
        route["reviewerId"] = json!(resolve(id(d, "reviewer")?)?);
        route.as_object_mut().unwrap().remove("reviewer");
        gate::store_route(
            db,
            p,
            &json!({"entity":route,"expectedRevision":0,"rememberAsDefault":false}),
        )?;
    }
    member(db, p, &root)
}
