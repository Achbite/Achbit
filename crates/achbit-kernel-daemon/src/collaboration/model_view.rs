//! Only the native history reader needs vendor launch configuration and transcript locators.
use super::*;

fn registration(value: &mut Value) {
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|key, _| {
            matches!(
                key.as_str(),
                "id" | "kind"
                    | "name"
                    | "model"
                    | "effort"
                    | "transport"
                    | "revision"
                    | "officialSubagents"
                    | "scopeSessionId"
            )
        });
    }
}

pub(super) fn member(mut member: Value) -> Value {
    if let Some(defaults) = member.get_mut("registrationDefaults") {
        registration(defaults);
    }
    member
}

pub(super) fn attempt(attempt: &mut Value) {
    let Some(fields) = attempt.as_object_mut() else {
        return;
    };
    fields.remove("workspaceSnapshot");
    fields.remove("executionBackend");
    if let Some(reg) = fields.get_mut("registration") {
        registration(reg);
    }
    if let Some(source) = fields
        .get_mut("historySource")
        .and_then(Value::as_object_mut)
    {
        source.retain(|key, _| {
            matches!(
                key.as_str(),
                "kind" | "driver" | "sessionId" | "turnId" | "reason" | "followupTurnIds"
            )
        });
    }
}

pub(super) fn task(task: &mut Value) {
    if let Some(attempts) = task.get_mut("attempts").and_then(Value::as_array_mut) {
        attempts.iter_mut().for_each(attempt);
    }
}
