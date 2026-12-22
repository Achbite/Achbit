use crate::{language, HttpKernelClient};
use serde_json::{json, Value};

// The settings envelope can also contain service credentials, paths, rules and
// arbitrary user text. Only expose these scalar preferences in terminal output.
const KEYS: &[&str] = &[
    "workbench.language",
    "agent.responseLanguage",
    "agent.minimalMode",
    "agent.windows.shell",
    "agent.windows.sandbox",
    "agent.permissions.workspaceMutation",
    "agent.permissions.engineeringDecisions",
    "agent.permissions.shell",
    "agent.permissions.shellAccess",
    "agent.permissions.networkRead",
    "agent.permissions.external",
    "agent.contextManagement.enabled",
    "agent.contextManagement.thresholdTokens",
    "agent.subagents.enabled",
    "agent.subagents.maxConcurrent",
    "agent.subagents.maxCallsPerRun",
    "agent.subagents.maxMembersPerSession",
    "agent.subagents.allowMemberAnalysis",
    "agent.subagents.allowFullConfiguration",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setting {
    List,
    Get(String),
    Set(String, String),
}

impl Setting {
    pub fn parse(words: &[&str]) -> Result<Self, String> {
        let action = match words {
            [] | ["list"] => return Ok(Self::List),
            ["get", key] => Self::Get(key.to_string()),
            ["set", pair] if pair.contains('=') => {
                let (key, value) = pair.split_once('=').unwrap();
                Self::Set(key.into(), value.into())
            }
            ["set", key, value] => Self::Set(key.to_string(), value.to_string()),
            _ => return Err(language().text("cli.configUsage").into()),
        };
        if let Self::Get(key) | Self::Set(key, _) = &action {
            if !KEYS.contains(&key.as_str()) {
                return Err(language().text("cli.configKey").into());
            }
        }
        Ok(action)
    }

    pub fn slash(argument: &str) -> Result<Self, String> {
        let args = argument.split_whitespace().collect::<Vec<_>>();
        Self::parse(&args)
    }

    pub async fn run(self, client: &HttpKernelClient) -> Result<Value, String> {
        let data = client.user_settings().await.map_err(|e| e.to_string())?;
        let saved = data
            .get("settings")
            .filter(|v| v.is_object())
            .ok_or(language().text("cli.configKey"))?;
        match self {
            Self::List => Ok(visible(saved)),
            Self::Get(key) => Ok(json!({"key":key,"value":scalar(saved,&key)?})),
            Self::Set(key, value) => {
                let patch = typed_value(scalar(saved, &key)?, &value)?;
                let result = client
                    .patch_user_settings(&json!({(key.clone()):patch}))
                    .await
                    .map_err(|e| e.to_string())?;
                let value = scalar(&result["settings"], &key)?;
                Ok(json!({"key":key,"value":value,"activation":result["activation"]}))
            }
        }
    }
}

fn visible(settings: &Value) -> Value {
    Value::Object(
        KEYS.iter()
            .filter_map(|&k| scalar(settings, k).ok().map(|v| (k.to_owned(), v.clone())))
            .collect(),
    )
}

fn scalar<'a>(settings: &'a Value, key: &str) -> Result<&'a Value, String> {
    settings
        .get(key)
        .filter(|v| v.is_string() || v.is_boolean() || v.is_number())
        .ok_or_else(|| language().text("cli.configKey").into())
}

fn typed_value(saved: &Value, input: &str) -> Result<Value, String> {
    let invalid = || language().text("cli.configType").to_string();
    match saved {
        Value::String(_) if !input.trim().is_empty() && !input.chars().any(char::is_control) => {
            Ok(json!(input))
        }
        Value::Bool(_) => input
            .parse::<bool>()
            .map(Value::Bool)
            .map_err(|_| invalid()),
        Value::Number(_) => input.parse::<u64>().map(Value::from).map_err(|_| invalid()),
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_do_not_echo_free_text_or_credential_containers() {
        let data = json!({"agent.windows.shell":"auto","agent.systemPrompt":"private","mcp.servers":"secret","agent.web.search.authSecretRef":"key","newKey":"hidden"});
        assert_eq!(visible(&data), json!({"agent.windows.shell":"auto"}));
        assert!(Setting::slash("get mcp.servers").is_err());
        assert!(Setting::slash("set agent.systemPrompt=oops").is_err());
        assert_eq!(
            Setting::slash("set agent.windows.shell auto"),
            Setting::slash("set agent.windows.shell=auto")
        );
    }
    #[test]
    fn scalar_types_are_not_coerced_from_unrelated_json() {
        assert_eq!(typed_value(&json!(true), "false").unwrap(), false);
        assert_eq!(typed_value(&json!(2), "4").unwrap(), 4);
        assert_eq!(typed_value(&json!(""), "false").unwrap(), "false");
        for invalid in ["", "1", "{}", "True", "null"] {
            assert!(typed_value(&json!(true), invalid).is_err());
        }
    }
}
