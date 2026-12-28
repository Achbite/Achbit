//! Explicit market commands never reinterpret a v1 path as a network request.
use crate::Outcome;
use achbit_host_connection::plugin_artifact::NativePlugin;
use achbit_kernel_client::HttpKernelClient;
use serde_json::{json, Value};
use std::io::{self, IsTerminal, Write};

pub(crate) const USAGE: &str = "plugins preflight --previous-dir <old package directory> | search <plugin-id> | search --market [--tag <id> ...] [--kind <kind>] [--query <text>] [--limit <n>] [--offset <n>] [--revision <revision>] | status <native-registration-id> | install --market <plugin-id> [--version X.Y.Z] [--plan] | install [registrationId] --offline <zip> [--plan] | update <registrationId> --market [--version X.Y.Z] [--plan] | repair|rollback|remove|restore|enable|disable <registrationId> [--plan] | apply <planId> --request-id <id> [--async] | operation|cancel <operationId>";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Status(NativePlugin),
    Market(NativePlugin),
    Browse(Value),
    Plan {
        plugin: NativePlugin,
        action: String,
        version: Option<String>,
        offline: Option<String>,
        preview: bool,
    },
    Apply {
        plan: String,
        request: String,
        wait: bool,
    },
    Operation {
        operation: String,
        cancel: bool,
    },
}

fn browse(options: &[&str]) -> Result<Command, String> {
    let mut args = json!({});
    let mut tags = Vec::new();
    let mut rest = options.strip_prefix(&["--market"]).unwrap_or(options);
    while let [flag, value, more @ ..] = rest {
        if value.starts_with("--") || value.trim().is_empty() {
            return Err(USAGE.into());
        }
        let key = flag.strip_prefix("--").ok_or(USAGE)?;
        if args.get(key).is_some() {
            return Err(USAGE.into());
        }
        match key {
            "tag" => tags.push(*value),
            "query" | "kind" | "revision" => args[key] = json!(value),
            "offset" | "limit" => args[key] = json!(value.parse::<u64>().map_err(|_| USAGE)?),
            _ => return Err(USAGE.into()),
        }
        rest = more;
    }
    if !rest.is_empty() {
        return Err(USAGE.into());
    }
    args["tags"] = json!(tags);
    Ok(Command::Browse(args))
}

pub(super) fn parse(words: &[&str]) -> Result<Option<Command>, String> {
    let (plugin, action, options, source) = match words {
        ["search", flag, ..] if flag.starts_with("--") => return browse(&words[1..]).map(Some),
        ["search", term] => {
            let plugin = NativePlugin::ALL
                .into_iter()
                .find(|p| p.slug() == *term || p.id() == *term)
                .ok_or(USAGE)?;
            return Ok(Some(Command::Market(plugin)));
        }
        ["status", target] if target.starts_with("native:") => {
            return Ok(Some(Command::Status(
                NativePlugin::from_registration(target).ok_or(USAGE)?,
            )))
        }
        ["apply", plan, "--request-id", request, rest @ ..] if matches!(rest, [] | ["--async"]) => {
            return Ok(Some(Command::Apply {
                plan: plan.to_string(),
                request: request.to_string(),
                wait: rest.is_empty(),
            }))
        }
        [operation @ ("operation" | "cancel"), id] => {
            return Ok(Some(Command::Operation {
                operation: id.to_string(),
                cancel: *operation == "cancel",
            }))
        }
        ["install", "--market", id, rest @ ..] => (
            NativePlugin::from_id(id).ok_or(USAGE)?,
            "install",
            rest,
            None,
        ),
        // The v2 PDF pilot accepted an unqualified ZIP. A different contract
        // must always be named explicitly, even if its filename seems obvious.
        ["install", "--offline", path, rest @ ..] => (
            NativePlugin::Pdf,
            "install",
            rest,
            Some(super::absolute_path(path)?),
        ),
        ["update", id, "--market", rest @ ..] => (
            NativePlugin::from_registration(id).ok_or(USAGE)?,
            "update",
            rest,
            None,
        ),
        [action @ ("install" | "update" | "repair"), id, "--offline", path, rest @ ..] => (
            NativePlugin::from_registration(id).ok_or(USAGE)?,
            *action,
            rest,
            Some(super::absolute_path(path)?),
        ),
        [action @ ("remove" | "rollback" | "repair" | "restore" | "enable" | "disable"), id, rest @ ..]
            if id.starts_with("native:") =>
        {
            (
                NativePlugin::from_registration(id).ok_or(USAGE)?,
                *action,
                rest,
                None,
            )
        }
        ["install" | "update", id, ..] if id.starts_with("native:") => return Err(USAGE.into()),
        ["apply" | "operation" | "cancel" | "rollback" | "restore" | "repair" | "search", ..]
        | ["install", "--market" | "--offline", ..] => return Err(USAGE.into()),
        _ => return Ok(None),
    };
    let (options, preview) = match options {
        [rest @ .., "--plan"] => (rest, true),
        _ => (options, false),
    };
    let version = match options {
        [] => None,
        ["--version", version]
            if matches!(action, "install" | "update" | "rollback" | "repair") =>
        {
            Some(version.to_string())
        }
        _ => return Err(USAGE.into()),
    };
    Ok(Some(Command::Plan {
        plugin,
        action: action.into(),
        version,
        offline: source,
        preview,
    }))
}

async fn call(
    client: &HttpKernelClient,
    operation: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    client
        .plugin_pilot(operation, body.as_ref())
        .await
        .map_err(|error| error.to_string())
}

async fn apply(
    client: &HttpKernelClient,
    plan: &str,
    request: &str,
    wait: bool,
) -> Result<Value, String> {
    let mut op = call(
        client,
        "apply",
        Some(json!({"planId":plan,"requestId":request})),
    )
    .await?;
    let mut last_stage = String::new();
    while wait && matches!(op["status"].as_str(), Some("running" | "pending")) {
        let id = op["operationId"]
            .as_str()
            .ok_or("Invalid installation receipt")?;
        let stage = op["stage"].as_str().unwrap_or("working");
        if last_stage != stage {
            eprintln!("Plugin {id} {stage}");
            last_stage = stage.into();
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        op = call(client, "operation", Some(json!({"operationId":id}))).await?;
    }
    Ok(op)
}

pub(super) fn status_for(status: &Value, plugin: NativePlugin) -> Result<&Value, String> {
    let entry = if !status["plugins"].is_object() && plugin == NativePlugin::Pdf {
        &status["pdf"]
    } else {
        &status["plugins"][plugin.registration_id()]
    };
    if entry["registrationId"] != plugin.registration_id() {
        return Err("The executing Host does not support this native plugin.".into());
    }
    Ok(entry)
}

pub(super) async fn run(client: &HttpKernelClient, command: Command) -> Result<Outcome, String> {
    let result = match command {
        Command::Status(plugin) => {
            let status = call(client, "status", None).await?;
            status_for(&status, plugin)?;
            status
        }
        Command::Browse(query) => call(client, "market/search", Some(query)).await?,
        Command::Market(plugin) => {
            let mut market = call(client, "market", None).await?;
            if let Some(entry) = market["plugins"].get(plugin.registration_id()) {
                market["versions"] = entry["versions"].clone();
            } else if plugin != NativePlugin::Pdf {
                return Err("The executing Host does not support this native plugin.".into());
            }
            market
        }
        Command::Apply {
            plan,
            request,
            wait,
        } => apply(client, &plan, &request, wait).await?,
        Command::Operation { operation, cancel } => {
            call(
                client,
                if cancel { "cancel" } else { "operation" },
                Some(json!({"operationId":operation})),
            )
            .await?
        }
        Command::Plan {
            plugin,
            action,
            version,
            offline,
            preview,
        } => {
            let status = call(client, "status", None).await?;
            let entry = status_for(&status, plugin)?;
            if !entry["revision"].is_u64() {
                return Err(entry["error"]
                    .as_str()
                    .unwrap_or("Invalid native plugin status.")
                    .to_owned());
            }
            let mut body = json!({"action":action,"version":version,"offline":offline,
                "target":status["target"],"revision":entry["revision"]});
            if status["plugins"].is_object() {
                body["registrationId"] = json!(plugin.registration_id());
            }
            let plan = call(client, "plan", Some(body)).await?;
            if plan["registrationId"] != plugin.registration_id()
                || plan["target"] != status["target"]
                || plan["action"] != action
                || plan["effect"] != plugin.descriptor().effect
                || plan["revision"] != entry["revision"]
            {
                return Err(
                    "The Host returned a different plugin plan. Refresh and try again.".into(),
                );
            }
            if preview {
                plan
            } else {
                if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
                    return Err(
                        "Review with --plan, then use plugins apply <planId> --request-id <id>."
                            .into(),
                    );
                }
                eprintln!(
                    "{}",
                    serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?
                );
                if action == "remove" {
                    if entry["bundledAvailable"] == false {
                        eprintln!(
                            "This Host has no bundled copy. Reinstall {} to use it again.",
                            plugin.name()
                        );
                    } else {
                        eprintln!(
                            "This also withdraws the bundled copy until explicitly restored."
                        );
                    }
                }
                eprint!(
                    "Confirm {action} of {} on the selected Host? [y/N] ",
                    plugin.name()
                );
                io::stderr().flush().map_err(|e| e.to_string())?;
                let mut input = String::new();
                io::stdin()
                    .read_line(&mut input)
                    .map_err(|e| e.to_string())?;
                if !matches!(input.trim(), "y" | "Y" | "yes") {
                    return Err("Cancelled".into());
                }
                let id = plan["planId"].as_str().ok_or("Invalid installation plan")?;
                apply(client, id, id, true).await?
            }
        }
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
    );
    Ok(
        if matches!(result["status"].as_str(), Some("failed" | "cancelled")) {
            Outcome::Failed
        } else {
            Outcome::Done
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn market_search_is_explicit_and_never_selects_an_installation() {
        assert!(matches!(
            parse(&["search", "pdf"]).unwrap(),
            Some(Command::Market(NativePlugin::Pdf))
        ));
        assert!(parse(&["search", "--market"]).is_ok());
        let cli = |args: &[&str]| crate::Args::parse(args.iter().map(|s| s.to_string()).collect());
        assert!(cli(&[
            "plugins",
            "search",
            "--tag",
            "reading",
            "--tag",
            "research",
            "--kind",
            "cli",
            "--revision",
            "v2:1",
            "--query",
            "科研",
            "--limit",
            "100",
            "--offset",
            "1"
        ])
        .is_ok());
        assert!(cli(&["plugins", "install", "--tag", "reading"]).is_err());
        assert!(cli(&["plugins", "search", "--tag", "reading", "--offset"]).is_err());
        assert!(parse(&[
            "search",
            "--tag",
            "reading",
            "--tag",
            "pdf",
            "--kind",
            "cli",
            "--query",
            "PDF",
            "--limit",
            "1",
            "--offset",
            "0",
            "--revision",
            "v2:1"
        ])
        .is_ok());
        for invalid in [
            vec!["search"],
            vec!["search", "--tag"],
            vec!["search", "--limit", "-1"],
            vec!["search", "--query", "a", "--query", "b"],
            vec!["search", "--url", "https://example.org"],
            vec!["search", "pdf", "--tag", "reading"],
            vec!["search", "--market", "--install"],
        ] {
            assert!(parse(&invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn explicit_source_and_confirmation() {
        assert_eq!(parse(&["install", "pdf"]).unwrap(), None);
        assert!(parse(&["install", "--market", "unknown"]).is_err());
        assert!(parse(&["apply", "id"]).is_err());
        assert!(matches!(
            parse(&[
                "install",
                "--market",
                "achbit-pdf",
                "--version",
                "1.0.1",
                "--plan"
            ])
            .unwrap(),
            Some(Command::Plan { preview: true, .. })
        ));
        assert!(parse(&["remove", "native:achbit-pdf", "extra"]).is_err());
    }

    #[test]
    fn arxiv_is_explicit_and_an_old_reader_host_cannot_stand_in_for_it() {
        assert!(matches!(
            parse(&["install", "--market", "achbit-arxiv", "--plan"]).unwrap(),
            Some(Command::Plan {
                plugin: NativePlugin::Arxiv,
                preview: true,
                ..
            })
        ));
        assert!(matches!(
            parse(&[
                "install",
                "native:achbit-arxiv",
                "--offline",
                "plugin.zip",
                "--plan"
            ])
            .unwrap(),
            Some(Command::Plan {
                plugin: NativePlugin::Arxiv,
                preview: true,
                ..
            })
        ));
        assert!(matches!(
            parse(&["install", "--offline", "plugin.zip", "--plan"]).unwrap(),
            Some(Command::Plan {
                plugin: NativePlugin::Pdf,
                preview: true,
                ..
            })
        ));
        assert!(parse(&[
            "install",
            "native:achbit-unknown",
            "--offline",
            "plugin.zip"
        ])
        .is_err());
        let legacy = json!({"pdf":{"registrationId":"native:achbit-pdf"}});
        assert!(status_for(&legacy, NativePlugin::Pdf).is_ok());
        assert!(status_for(&legacy, NativePlugin::Arxiv).is_err());
        let mismatched =
            json!({"plugins":{"native:achbit-arxiv":{"registrationId":"native:achbit-pdf"}}});
        assert!(status_for(&mismatched, NativePlugin::Arxiv).is_err());
    }

    #[test]
    fn every_native_identity_uses_its_own_host_registration() {
        for plugin in NativePlugin::ALL {
            let id = plugin.registration_id();
            let host = json!({"plugins":{id:{"registrationId":id,"state":"bundled"}}});
            assert_eq!(status_for(&host, plugin).unwrap()["state"], "bundled");
            assert_eq!(
                parse(&["search", plugin.slug()]).unwrap(),
                Some(Command::Market(plugin))
            );
            assert_eq!(
                parse(&["status", id]).unwrap(),
                Some(Command::Status(plugin))
            );
            for other in NativePlugin::ALL {
                if other != plugin {
                    assert!(status_for(&host, other).is_err());
                }
            }
        }
    }
}
