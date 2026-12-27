//! Plugin management uses the same authenticated Host operations as Settings.
mod pilot;
pub(crate) mod preflight;
use crate::Outcome;
use achbit_kernel_client::HttpKernelClient;

use serde_json::{json, Value};

pub(crate) fn usage() -> String {
    format!(
        "{}\n{}",
        crate::language().text("cli.pluginsUsage"),
        pilot::USAGE
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginCommand {
    Pilot(pilot::Command),
    List(Option<String>),
    Github(String),
    Capabilities,
    Guide(String),
    Template(String),
    Inspect(String),
    Install(String),
    Update { target: String, path: String },
    Enable(String),
    Disable(String),
    Remove(String),
}
impl PluginCommand {
    pub fn parse(words: &[&str]) -> Result<Self, String> {
        if let Some(command) = pilot::parse(words)? {
            return Ok(Self::Pilot(command));
        }
        match words {
            [] | ["list"] | ["status"] => Ok(Self::List(None)),
            ["status", target] => Ok(Self::List(Some((*target).into()))),
            ["github", action @ ("login" | "link" | "cancel")] => {
                Ok(Self::Github((*action).into()))
            }
            ["capabilities"] => Ok(Self::Capabilities),
            ["guide", topic @ ("plugins" | "ui")] => Ok(Self::Guide((*topic).into())),
            ["template", kind @ ("cli" | "service" | "ui" | "guidance")] => {
                Ok(Self::Template((*kind).into()))
            }
            ["inspect", path] => Ok(Self::Inspect(absolute_path(path)?)),
            ["install", path] => Ok(Self::Install(absolute_path(path)?)),
            ["update", target, path] => Ok(Self::Update {
                target: (*target).into(),
                path: absolute_path(path)?,
            }),
            ["enable", target] => Ok(Self::Enable((*target).into())),
            ["disable", target] => Ok(Self::Disable((*target).into())),
            ["remove", target] => Ok(Self::Remove((*target).into())),
            _ => Err(usage()),
        }
    }
}
fn absolute_path(value: &str) -> Result<String, String> {
    let path = std::path::Path::new(value);
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(path)
    }
    .to_string_lossy()
    .into_owned())
}
// The device code belongs only to the user's interactive terminal, never to a
// tool response, session history or the JSON plugin inventory.
async fn github(client: &HttpKernelClient, action: &str) -> Result<Outcome, String> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Err("Use GitHub account management from an interactive terminal.".into());
    }
    let mut state = client
        .github_account(action)
        .await
        .map_err(|e| e.to_string())?;
    if action == "cancel" {
        return Ok(Outcome::Done);
    }
    if state["started"] != true {
        return Err(
            "This command did not start the GitHub connection. Check the Host and retry.".into(),
        );
    }
    // Older Hosts only return the generation for the login this command started.
    fn login_id(status: &Value) -> &Value {
        status.get("connectionId").unwrap_or(&status["generation"])
    }
    let connection_id = login_id(&state).clone();
    let mut shown = false;
    while state["pending"] == true {
        if let Some(code) = state["code"].as_str().filter(|_| !shown) {
            eprintln!("https://github.com/login/device  {code}");
            shown = true;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        state = client
            .github_account("status")
            .await
            .map_err(|e| e.to_string())?;
        if login_id(&state) != &connection_id {
            return Err("GitHub connection cancelled or replaced.".into());
        }
    }
    if state["connected"] != true {
        return Err(state["error"]
            .as_str()
            .unwrap_or("GitHub connection failed")
            .into());
    }
    eprintln!(
        "GitHub: @{}",
        state["account"].as_str().ok_or("Missing GitHub login")?
    );
    Ok(Outcome::Done)
}

pub async fn run(client: &HttpKernelClient, command: PluginCommand) -> Result<Outcome, String> {
    let mut value = match command {
        PluginCommand::Pilot(command) => return pilot::run(client, command).await,
        PluginCommand::Github(action) => return github(client, &action).await,
        PluginCommand::List(target) => {
            let mut inventory = client
                .installed_plugins()
                .await
                .map_err(|error| error.to_string())?;
            if let Some(target) = target {
                if let Some(plugin) = achbit_host_connection::plugin_artifact::NativePlugin::ALL
                    .into_iter()
                    .find(|p| p.slug() == target || p.id() == target)
                {
                    let status=client.plugin_pilot("status", None).await.map_err(|e|format!(
                        "Unable to disambiguate {target}. Use an exact registrationId from plugins list. {e}"
                    ))?;
                    if pilot::status_for(&status, plugin)?["state"] != "bundled" {
                        return Err(format!(
                            "Use {} or an exact registrationId from plugins list.",
                            plugin.registration_id()
                        ));
                    }
                }
                let items = inventory["plugins"]
                    .as_array()
                    .ok_or("Invalid plugin inventory")?;
                let qualified = items
                    .iter()
                    .any(|item| item["registrationId"].as_str() == Some(&target));
                let matches: Vec<Value> = items
                    .iter()
                    .filter(|item| {
                        if qualified {
                            item["registrationId"].as_str() == Some(&target)
                        } else {
                            item["id"].as_str() == Some(&target)
                                || item["path"].as_str() == Some(&target)
                        }
                    })
                    .cloned()
                    .collect();
                if matches.len() != 1 {
                    return Err("Choose one registrationId, unique plugin ID or exact installed path from plugins list.".into());
                }
                inventory["plugins"] = json!(matches);
            }
            inventory
        }
        PluginCommand::Capabilities => client
            .plugin_development(None)
            .await
            .map_err(|error| error.to_string())?,
        PluginCommand::Guide(topic) => client
            .plugin_development(Some(&format!("guides/{topic}")))
            .await
            .map_err(|error| error.to_string())?,
        PluginCommand::Template(kind) => client
            .plugin_development(Some(&format!("templates/{kind}")))
            .await
            .map_err(|error| error.to_string())?,
        PluginCommand::Inspect(path) => client
            .inspect_plugin(&path)
            .await
            .map_err(|error| error.to_string())?,
        PluginCommand::Install(path) => client
            .install_plugin(&path)
            .await
            .map_err(|error| error.to_string())?,
        PluginCommand::Update { target, path } => client
            .manage_plugin(&json!({"action":"update","target":target,"path":path}))
            .await
            .map_err(|error| error.to_string())?,
        PluginCommand::Enable(target) => client
            .manage_plugin(&json!({"action":"enable","target":target}))
            .await
            .map_err(|error| error.to_string())?,
        PluginCommand::Disable(target) => client
            .manage_plugin(&json!({"action":"disable","target":target}))
            .await
            .map_err(|error| error.to_string())?,
        PluginCommand::Remove(target) => client
            .manage_plugin(&json!({"action":"remove","target":target}))
            .await
            .map_err(|error| error.to_string())?,
    };
    // The CLI returns the operation receipt, not the entire settings document.
    if let Some(object) = value.as_object_mut() {
        object.remove("settings");
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
    );
    Ok(if value["application"]["status"] == "failed" {
        Outcome::Failed
    } else {
        Outcome::Done
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn management_commands_require_explicit_operations_and_update_target() {
        assert_eq!(
            PluginCommand::parse(&["enable", "sample"]).unwrap(),
            PluginCommand::Enable("sample".into())
        );
        assert!(PluginCommand::parse(&["update", "sample"]).is_err());
        assert!(PluginCommand::parse(&["remove"]).is_err());
        assert!(PluginCommand::parse(&["template", "unknown"]).is_err());
        assert_eq!(
            PluginCommand::parse(&["status", "/installed/plugin"]).unwrap(),
            PluginCommand::List(Some("/installed/plugin".into()))
        );
    }
}
