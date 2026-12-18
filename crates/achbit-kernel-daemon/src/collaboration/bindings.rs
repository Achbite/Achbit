//! A slot is stable within a template. Its executable and optional defaults are local
//! to an installation. Changing either must never give a member new contacts.
use super::*;
use std::collections::HashMap;

pub(super) fn read(input: &Value) -> R<HashMap<&str, &Value>> {
    let mut result = HashMap::new();
    let Some(rows) = input.get("bindings") else {
        return Ok(result);
    };
    let rows = rows
        .as_array()
        .filter(|rows| !rows.is_empty() && rows.len() <= 514)
        .ok_or_else(|| Failure("Select at least one team role to bind".into()))?;
    for row in rows {
        let key = id(row, "id")?;
        id(row, "registrationId")?;
        for (field, value) in row.as_object().unwrap() {
            if !matches!(
                field.as_str(),
                "id" | "registrationId" | "model" | "effort" | "roleDescription"
            ) || !value.is_string()
                || value.as_str().is_some_and(|v| v.len() > 65536)
            {
                return fail("Invalid executor binding field");
            }
        }
        if result.insert(key, row).is_some() {
            return fail("Duplicate role binding");
        }
    }
    Ok(result)
}

pub(super) fn clear_executor(entity: &mut Value) {
    for key in ["model", "effort", "sessionId"] {
        entity.as_object_mut().unwrap().remove(key);
    }
}

pub(super) fn merge(role: &mut Value, binding: &Value) -> R<()> {
    if role["registrationId"] != binding["registrationId"] {
        clear_executor(role);
        role["registrationId"] = binding["registrationId"].clone();
    }
    for key in ["model", "effort", "roleDescription"] {
        if let Some(value) = binding.get(key) {
            let text = value.as_str().unwrap();
            if key != "roleDescription" && text.trim() != text {
                return fail("Invalid executor setting");
            }
            if text.is_empty() {
                role.as_object_mut().unwrap().remove(key);
            } else {
                role[key] = value.clone();
            }
        }
    }
    Ok(())
}

pub(super) fn classic(
    db: &Connection,
    p: &str,
    scope: &str,
    owner: &str,
    team: &Value,
    input: &Value,
    profiles: model_config::Profiles<'_>,
) -> R<()> {
    let mut bindings = read(input)?;
    let mut apply = |slot: &str, key: &str| -> R<()> {
        let Some(binding) = bindings.remove(slot) else {
            return Ok(());
        };
        if key == owner {
            return fail("The center model belongs to the main conversation");
        }
        let mut entity = enabled_member(db, p, key)?;
        let before = entity.clone();
        merge(&mut entity, binding)?;
        model_config::normalize_member(db, &mut entity, profiles)?;
        if before == entity {
            return Ok(());
        }
        let executor = registration(db, id(&entity, "registrationId")?)?;
        if executor["enabled"] != true
            || executor["pendingRemoval"] == true
            || executor["launchMode"] == "manual"
        {
            return fail("Classic teams require automatic executors");
        }
        entities::project_action(
            db,
            p,
            "member.save",
            &json!({
                "scopeSessionId":scope,"rememberAsDefault":false,
                "expectedRevision":before["revision"],"entity":entity
            }),
        )?;
        Ok(())
    };
    apply("planner", identity_field(team, "plannerId")?)?;
    apply("reviewer", identity_field(team, "reviewerId")?)?;
    for (index, worker) in strings(team, "workerIds")?.iter().enumerate() {
        let slot = if index == 0 {
            "worker".into()
        } else {
            format!("worker-{}", index + 1)
        };
        apply(&slot, worker)?;
    }
    if !bindings.is_empty() {
        return fail("Unknown classic role binding");
    }
    Ok(())
}
