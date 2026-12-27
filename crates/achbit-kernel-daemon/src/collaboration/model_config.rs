use super::*;

pub(super) type Profiles<'a> = Result<&'a [Value], &'a str>;

/// Resolve against the Host snapshot only. Exact identities win over display and wire aliases.
fn resolve<'a>(profiles: &'a [Value], value: &str) -> R<&'a Value> {
    if let Some(profile) = profiles.iter().find(|p| opt(p, "profileId") == Some(value)) {
        return Ok(profile);
    }
    let mut matches = profiles
        .iter()
        .filter(|p| [opt(p, "model"), opt(p, "name")].contains(&Some(value)));
    let first = matches.next().ok_or_else(|| Failure(format!(
        "llm_profile_unavailable: Unknown or disabled native model {value}. Choose an enabled profile ID from projectMembers."
    )))?;
    if matches.next().is_some() {
        return fail("Model name is ambiguous; use the profile ID");
    }
    Ok(first)
}

pub(super) fn normalize(entity: &mut Value, profiles: Profiles<'_>) -> R<()> {
    if let Some(name) = opt(entity, "model") {
        let profiles =
            profiles.map_err(|err| Failure(format!("llm_profile_store_invalid: {err}")))?;
        entity["model"] = resolve(profiles, name)?["profileId"].clone();
    }
    Ok(())
}

pub(super) fn normalize_member(
    db: &Connection,
    entity: &mut Value,
    profiles: Profiles<'_>,
) -> R<()> {
    if opt(entity, "model").is_some()
        && registration(db, id(entity, "registrationId")?)?["kind"] == "native"
    {
        normalize(entity, profiles)?;
    }
    Ok(())
}

/// Only a fresh human instruction in the active planner run can authorize persistent defaults.
fn human_instruction(db: &Connection, p: &str, session: &str, run: &str) -> R<(Value, String)> {
    source::require_planner(db, session, run)?;
    let origin=read_json(db,"SELECT json_object('sessionId',s.session_id,'runId',s.run_id,'messageId',json_extract(i.payload_json,'$.messageId'))
        FROM journal.session_events s JOIN collab_session_identity c ON c.session_id=s.session_id AND c.project_id=?
        JOIN journal.session_events i ON i.session_id=s.session_id AND i.event_type='message.committed' AND json_extract(i.payload_json,'$.role')='user'
        AND ((i.run_id=s.run_id AND i.sequence>s.sequence) OR
             (json_type(s.payload_json,'$.continuation') IS NULL AND json_type(s.payload_json,'$.reassessedRunId') IS NULL
              AND json_extract(i.payload_json,'$.messageId')=json_extract(s.payload_json,'$.inputMessageId')))
        WHERE s.session_id=? AND s.run_id=? AND s.event_type='run.started' AND coalesce(json_extract(s.payload_json,'$.runtimeSnapshot.projectAssignment'),0)=0
        AND NOT EXISTS(SELECT 1 FROM journal.session_events q WHERE q.session_id=s.session_id AND q.run_id=s.run_id
        AND q.event_type='input.queued' AND q.sequence>i.sequence)
        AND NOT EXISTS(SELECT 1 FROM journal.session_events child WHERE child.session_id=s.session_id AND child.event_type='session.created'
        AND json_type(child.payload_json,'$.agentContext')='object')
        ORDER BY i.sequence DESC LIMIT 1",params![p,session,run])?.ok_or_else(||Failure("A direct human model instruction in the current planner run is required".into()))?;
    let text = review::request_text(db, p, &origin)?
        .ok_or_else(|| Failure("The user instruction is unavailable".into()))?;
    Ok((origin, text))
}

fn field_pattern(field: &str, values: &[String], cn: bool) -> String {
    let name = match (field, cn) {
        ("model", true) => "(?:默认)?模型",
        ("effort", true) => "(?:默认)?(?:推理|思考)强度",
        ("model", false) => "(?:default +)?model",
        _ => "(?:default +)?(?:reasoning +)?effort",
    };
    let value = values
        .iter()
        .map(|value| regex::escape(value))
        .collect::<Vec<_>>()
        .join("|");
    if cn {
        format!(
            r#"{name}\s*(?:切换为|切换成|改用|切换到|切到|设为|设置为|调整为|改为|换成|恢复为|恢复到|=)\s*[「“"]?(?:{value})[」”"]?"#
        )
    } else {
        format!(r#"{name}\s*(?:to\s+|=\s*)["']?(?:{value})["']?"#)
    }
}
fn authorizes(text: &str, member: &str, model: &[String], effort: &[String]) -> bool {
    let member = regex::escape(member);
    let text = text
        .trim()
        .trim_end_matches(['。', '！', '!', '.'])
        .trim_end();
    let pattern = |cn| {
        let mut fields: Vec<String> = Vec::new();
        if !model.is_empty() {
            fields.push(field_pattern("model", model, cn));
        }
        if !effort.is_empty() {
            fields.push(field_pattern("effort", effort, cn));
        }
        let settings = if fields.len() == 2 {
            let join = if cn {
                r"\s*(?:[、，,]|并(?:将|把)?|和)\s*"
            } else {
                r"(?:\s+and\s+|,\s*)"
            };
            format!(
                "(?:{}{join}{}|{}{join}{})",
                fields[0], fields[1], fields[1], fields[0]
            )
        } else {
            fields.join("")
        };
        if cn {
            format!(r#"^(?:请\s*)?(?:把|将|给)?\s*[「“"]?{member}[」”"]?\s*(?:的)?\s*{settings}$"#)
        } else {
            format!(
                r#"^(?i:please +)?(?i:set|switch|change|reset|restore) +["']?{member}["']?(?:'s|’s)?\s+{settings}$"#
            )
        }
    };
    [true, false]
        .into_iter()
        .any(|cn| regex::Regex::new(&pattern(cn)).is_ok_and(|re| re.is_match(text)))
}

fn override_value<'a>(command: &'a Value, field: &str) -> R<Option<&'a str>> {
    if command.get(field).is_none() {
        return Ok(None);
    }
    let value = req(command, field)?;
    if value.len() > 180 || value.chars().any(char::is_control) {
        return fail("Invalid model setting value");
    }
    Ok(Some(value))
}

pub(super) fn configure(
    db: &Connection,
    p: &str,
    v: &Value,
    owner: &Value,
    catalog: Result<&[Value], &str>,
) -> R<Value> {
    let allowed = [
        "action",
        "projectId",
        "sessionId",
        "runId",
        "requestId",
        "member",
        "model",
        "effort",
    ];
    if v.as_object()
        .is_none_or(|o| o.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        return fail("Unsupported member model configuration field");
    }
    if owner["plannerMandate"] != true {
        return fail("Only the project coordinator can change member model defaults");
    }
    let (origin, text) = human_instruction(db, p, id(v, "sessionId")?, id(v, "runId")?)?;
    let allowed_target = |t: &Value| {
        owner["canDelegate"] == true && (owner["id"] == t["id"] || entities::may_delegate(owner, t))
    };
    let mut m = entities::resolve_member_address(db, p, &v["member"], allowed_target)?;
    let target = member_id(&m)?.to_owned();
    let reg = registration(db, id(&m, "registrationId")?)?;
    let models = if reg["kind"] == "native" {
        catalog.map_err(|error| Failure(error.into()))?
    } else {
        &[]
    };
    let (desired_model, desired_effort) =
        (override_value(v, "model")?, override_value(v, "effort")?);
    if desired_model.is_none() && desired_effort.is_none() {
        return fail("Choose a model or a reasoning effort");
    }
    if reg["kind"] == "custom" {
        return fail("This executor manages its own model settings");
    }
    let inherit = [
        "继承",
        "默认",
        "执行器默认",
        "执行器默认模型",
        "默认模型",
        "inherit",
        "default",
        "inherited default",
    ];
    let mut model_aliases = Vec::new();
    let mut effort_aliases = Vec::new();
    let before = json!({"model":m.get("model"),"effort":m.get("effort"),"revision":m["revision"]});
    if let Some(value) = desired_model {
        if value == "inherit" {
            model_aliases = inherit.iter().map(|s| s.to_string()).collect();
            m.as_object_mut().unwrap().remove("model");
        } else if reg["kind"] == "native" {
            let selected = resolve(models, value)?;
            // A unique request spelling is required. A duplicated display name cannot authorize a particular profile.
            for k in ["profileId", "name", "model"] {
                if let Some(alias) = opt(selected, k) {
                    if k == "profileId"
                        || models
                            .iter()
                            .filter(|e| {
                                [opt(e, "profileId"), opt(e, "name"), opt(e, "model")]
                                    .contains(&Some(alias))
                            })
                            .count()
                            == 1
                    {
                        model_aliases.push(alias.to_owned());
                    }
                }
            }
            m["model"] = selected["profileId"].clone();
        } else {
            if !value
                .chars()
                .all(|c| c.is_alphanumeric() || "._-/+:@".contains(c))
            {
                return fail("Use the executor model ID");
            }
            model_aliases.push(value.to_owned());
            m["model"] = json!(value);
        }
    }
    if let Some(value) = desired_effort {
        if value == "inherit" {
            effort_aliases = inherit.iter().map(|s| s.to_string()).collect();
            m.as_object_mut().unwrap().remove("effort");
        } else {
            let aliases: &[&str] = match value {
                "low" => &["低"],
                "medium" => &["中", "中等"],
                "high" => &["高"],
                "xhigh" => &["超高"],
                "max" => &["最高", "最大"],
                _ => return fail("Unsupported reasoning effort"),
            };
            effort_aliases = aliases.iter().map(|s| s.to_string()).collect();
            effort_aliases.push(value.to_owned());
            m["effort"] = json!(value);
        }
    }
    let name = req(&m, "name")?;
    let named = authorizes(&text, name, &model_aliases, &effort_aliases);
    if named
        && !entities::resolve_recipient(db, p, name, allowed_target)
            .is_ok_and(|found| found["id"] == m["id"])
    {
        return fail("Ambiguous member name in user instruction; specify its project member ID");
    }
    if !named && !authorizes(&text, &target, &model_aliases, &effort_aliases) {
        return fail("The current user input does not explicitly authorize these settings. Example: Set Member model to model-id and effort to high. Use default to inherit.");
    }
    let defaults = m.get("registrationDefaults").unwrap_or(&reg);
    if reg["kind"] == "native" {
        let selected = opt(&m, "model")
            .or_else(|| opt(&m, "templateModel"))
            .or_else(|| opt(defaults, "model"));
        let effort = opt(&m, "effort")
            .or_else(|| opt(&m, "templateEffort"))
            .or_else(|| opt(defaults, "effort"));
        if let (Some(model), Some(level)) = (selected, effort) {
            if !models.iter().any(|e| {
                e["profileId"] == model
                    && e["reasoningEfforts"]
                        .as_array()
                        .is_some_and(|list| list.iter().any(|s| s == level))
            }) {
                return fail("Reasoning effort is unavailable for this native model profile");
            }
        }
    }
    let old = before["revision"]
        .as_i64()
        .ok_or_else(|| Failure("Member revision missing".into()))?;
    // One human authorization per member and input, including repeated provider calls with a new transport ID.
    if let Some(record)=read_json(db,"SELECT payload FROM collab_events WHERE project=? AND member=? AND type='member.model.updated' AND
        json_extract(payload,'$.source.messageId')=? AND json_extract(payload,'$.source.sessionId')=? ORDER BY seq DESC LIMIT 1",
        params![p,target,id(&origin,"messageId")?,id(&origin,"sessionId")?])? { return Ok(record); }
    m["revision"] = json!(old + 1);
    db.execute(
        "UPDATE collab_members SET data=? WHERE project=? AND id=?",
        params![m.to_string(), p, target],
    )?;
    let result = json!({"memberId":target,"name":m["name"],"actorId":owner["id"],"source":origin,"instruction":text,"before":before,
        "after":{"model":m.get("model"),"effort":m.get("effort"),"revision":old+1}});
    append(
        db,
        p,
        "member.model.updated",
        Some(&target),
        None,
        None,
        &result,
    )?;
    // The user's instruction authorizes this member's next assignments only.
    // Publishing a whole team requires a separate project-default edit.
    Ok(result)
}
