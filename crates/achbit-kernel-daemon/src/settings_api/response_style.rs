use serde_json::{json, Value};

pub(super) const PREFIX: &str = "agent.responseStyle.";
const OPTIONS: &[(&str, &[&str])] = &[
    ("tone", &["professional", "conversational", "direct"]),
    ("warmth", &["less", "more"]),
    ("enthusiasm", &["less", "more"]),
    ("emoji", &["less", "off", "more"]),
    ("visuals", &["less", "more"]),
    ("structure", &["less", "more"]),
    ("detail", &["less", "more"]),
    ("emphasis", &["less", "more"]),
];

pub(super) fn add_defaults(settings: &mut Value) {
    for (field, _) in OPTIONS {
        settings[format!("{PREFIX}{field}")] = json!("default");
    }
}

/// Only selected enum values cross the preparation boundary. Session owns the wording.
pub(crate) fn response_style(settings: &Value) -> Result<Option<Value>, String> {
    let mut selected = serde_json::Map::new();
    let entries = settings
        .as_object()
        .ok_or("Expected an object of user settings.")?;
    for (key, value) in entries {
        let Some(field) = key.strip_prefix(PREFIX) else {
            continue;
        };
        let (_, choices) = OPTIONS
            .iter()
            .find(|(name, _)| *name == field)
            .ok_or_else(|| format!("Unknown response style setting {key}."))?;
        match value.as_str() {
            Some("default") => {}
            Some(choice) if choices.contains(&choice) => {
                selected.insert(field.to_owned(), value.clone());
            }
            _ => return Err(format!("Invalid response style value for {key}.")),
        }
    }
    Ok((!selected.is_empty()).then_some(Value::Object(selected)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_api::{
        default_user_settings, setting_activates_at_next_run, validate_agent_runtime_settings,
    };

    #[test]
    fn response_style_defaults_are_empty_and_only_explicit_choices_reach_the_next_run() {
        let mut settings = default_user_settings();
        assert_eq!(response_style(&settings).unwrap(), None);
        assert_eq!(response_style(&json!({})).unwrap(), None);
        assert!(!setting_activates_at_next_run("agent.responseLanguage"));
        for (field, choices) in OPTIONS {
            let key = format!("{PREFIX}{field}");
            assert_eq!(settings[&key], "default");
            assert!(setting_activates_at_next_run(&key));
            for choice in *choices {
                settings[&key] = json!(choice);
                assert_eq!(
                    response_style(&settings).unwrap(),
                    Some(json!({(*field): choice}))
                );
            }
            settings[&key] = json!("default");
        }
        for invalid in [json!(false), json!(null), json!("professional"), json!({})] {
            settings["agent.responseStyle.emoji"] = invalid;
            assert!(validate_agent_runtime_settings(&settings).is_err());
        }
        assert!(
            validate_agent_runtime_settings(&json!({"agent.responseStyle.unknown":"default"}))
                .is_err()
        );
    }
}
