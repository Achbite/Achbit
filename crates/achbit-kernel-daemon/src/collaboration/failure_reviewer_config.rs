//! A chat owns its reviewer assignment. Templates point to roles, never another chat's member ID.
use super::*;

/// Applying a template as a user or changing the team in the GUI pins the assignment.
/// A planner can choose an existing team member, or install a template role if team creation is enabled.
pub(super) fn configure(db: &Connection, p: &str, v: &Value, actor: Option<&Value>) -> R<Value> {
    let center = match actor {
        Some(m) if m["plannerMandate"] == true && m["sessionId"] == m["ownerSessionId"] => {
            m.clone()
        }
        Some(_) => {
            return fail("Only the conversation coordinator can assign its failure reviewer")
        }
        None => {
            let root = team::command_root(db, p, v)?
                .ok_or_else(|| Failure("Choose the coordinator conversation".into()))?;
            member(db, p, &root)?
        }
    };
    if center["plannerMandate"] != true {
        return fail("Choose the coordinator conversation");
    }
    let scope = id(&center, "ownerSessionId")?;
    if actor.is_none() && opt(v, "scopeSessionId") != Some(scope) {
        return fail("Choose the coordinator conversation");
    }
    if actor.is_some()
        && center["failureReviewerId"].is_string()
        && center["failureReviewerSource"] != "coordinator"
    {
        return Ok(receipt(&center));
    }
    let selection = if let Some(key) = opt(v, "templateId") {
        if actor.is_none() || v.get("reviewerId").is_some() {
            return fail("Choose one reviewer or one template role");
        }
        let key = template_member(db, p, &center, key, id(v, "roleId")?)?;
        Some(key)
    } else if let Some(key) = opt(v, "reviewerId") {
        Some(key.to_owned())
    } else if actor.is_none()
        && v.get("reviewerId").is_some_and(Value::is_null)
        && v.get("roleId").is_none()
    {
        None
    } else {
        return fail("Choose a failure reviewer");
    };
    let source = if actor.is_some() {
        "coordinator"
    } else {
        "user"
    };
    set(db, p, &center, selection.as_deref(), source)
}

fn receipt(center: &Value) -> Value {
    json!({"scopeSessionId":center["ownerSessionId"],"reviewerId":center["failureReviewerId"],"source":center["failureReviewerSource"]})
}

pub(super) fn set(
    db: &Connection,
    p: &str,
    center: &Value,
    reviewer: Option<&str>,
    source: &str,
) -> R<Value> {
    if let Some(key) = reviewer {
        supervision::validate_reviewer(db, p, center, key)?;
    }
    let root = member_id(center)?;
    let mut updated = center.clone();
    let fields = updated.as_object_mut().unwrap();
    if let Some(key) = reviewer {
        fields.insert("failureReviewerId".into(), json!(key));
        fields.insert("failureReviewerSource".into(), json!(source));
    } else {
        fields.remove("failureReviewerId");
        fields.remove("failureReviewerSource");
    }
    if updated != *center {
        updated["revision"] = json!(center["revision"].as_i64().unwrap_or(0) + 1);
        db.execute(
            "UPDATE collab_members SET data=? WHERE project=? AND id=?",
            params![updated.to_string(), p, root],
        )?;
        append(
            db,
            p,
            "team.failureReviewer.updated",
            Some(root),
            None,
            None,
            &json!({"actorId":if source=="user" {"@user"} else {root},"reviewerId":reviewer}),
        )?;
    }
    Ok(receipt(&updated))
}

fn template_member(
    db: &Connection,
    p: &str,
    center: &Value,
    template_id: &str,
    role_id: &str,
) -> R<String> {
    let template = read_json(
        db,
        "SELECT data FROM collab_templates WHERE id=?",
        [template_id],
    )?
    .ok_or_else(|| Failure("Unknown team template".into()))?;
    let role = template["members"]
        .as_array()
        .and_then(|roles| roles.iter().find(|r| r["id"] == role_id))
        .ok_or_else(|| Failure("Unknown template role".into()))?;
    let root = member_id(center)?;
    let members = team::members_for_root(db, p, root)?;
    let installed = |key: &str| -> R<Option<&str>> {
        let mut found = members
            .iter()
            .filter(|m| m["templateId"] == template_id && m["templateMemberKey"] == key);
        let item = found.next().map(member_id).transpose()?;
        if found.next().is_some() {
            return fail("Ambiguous template role in this conversation");
        }
        Ok(item)
    };
    if let Some(existing) = installed(role_id)? {
        return Ok(existing.to_owned());
    }
    if center["allowCustomMembers"] != true {
        return fail("Enable custom members to install a reviewer from a template");
    }
    let resolve = |key: &str| -> R<String> {
        installed(key)?.map(str::to_owned).ok_or_else(|| {
            Failure("Apply the team's template to configure its linked roles".into())
        })
    };
    let mut entity = role.clone();
    let new_id = random_id(db)?;
    let template_model = entity
        .as_object_mut()
        .unwrap()
        .remove("model")
        .unwrap_or(Value::Null);
    let template_effort = entity
        .as_object_mut()
        .unwrap()
        .remove("effort")
        .unwrap_or(Value::Null);
    entity["id"] = json!(new_id);
    entity["managerId"] = json!(match opt(role, "managerId") {
        Some(k) => resolve(k)?,
        None => root.to_owned(),
    });
    entity["contacts"] = json!(strings(role, "contacts")?
        .iter()
        .map(|k| resolve(k))
        .collect::<R<Vec<_>>>()?);
    let saved = entities::project_action(
        db,
        p,
        "member.save",
        &json!({"scopeSessionId":center["ownerSessionId"],"expectedRevision":0,"rememberAsDefault":false,"entity":entity}),
    )?;
    db.execute("UPDATE collab_members SET data=json_set(data,'$.templateId',?,'$.templateMemberKey',?,'$.templateRevision',?,'$.templateModel',?,'$.templateEffort',?) WHERE project=? AND id=?",params![template_id,role_id,template["revision"].as_i64(),template_model.as_str(),template_effort.as_str(),p,member_id(&saved)?])?;
    Ok(new_id)
}
