use self::chat::{render_pending_agent_decisions, run_chat};
use self::conversation_input::new_id;
use self::plugin_selection::{
    plugin_binding_from_catalog, plugin_unavailable_reason, print_plugin_catalog,
    resolve_plugin_selections,
};
use self::session::{
    contextual_input_command, open_session, print_sessions, saved_mode_notice, submit_checked,
    submit_input_and_wait, wait_for_projection,
};
mod chat;
#[path = "../../shared/conversation_input.rs"]
mod conversation_input;
mod manage;
mod plugin_selection;
mod session;
mod settings;
// CLI retains its existing Chinese messages; TUI also uses the shared locale loader.
mod chat_editor;
mod chat_footer;
mod chat_markdown;
mod chat_style;
#[cfg(feature = "debug-control")]
mod debug;
mod gui_attach;
mod history;
#[allow(dead_code)]
#[path = "../../shared/i18n.rs"]
mod i18n;
mod member;
mod model_services;
mod path_env;
mod plugins;
mod regular;
mod render;
#[path = "../../shared/session_navigation.rs"]
mod session_navigation;
mod ssh;
#[path = "../../shared/storage.rs"]
mod storage;
#[path = "../../shared/terminal_approval.rs"]
mod terminal_approval;
#[path = "../../shared/terminal_brand.rs"]
mod terminal_brand;
#[path = "../../shared/terminal_editor.rs"]
mod terminal_editor;
#[path = "../../shared/terminal_mentions.rs"]
mod terminal_mentions;

use achbit_kernel_client::{
    cancel_command, is_terminal_run_status, plan_cancel_command, CreateConversationSessionRequest,
    FilesystemReference, FilesystemReferencePathInput, HttpKernelClient, KernelBootstrap,
    KernelBootstrapOptions, PluginCatalogItem, PluginCatalogProjection, PluginSelectionInput,
    SessionProjection,
};
use render::{
    render_action_required_if_any, render_projection, render_run_state, render_terminal_error,
    CliRenderState,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const EXIT_DAEMON_UNAVAILABLE: i32 = 3;
const EXIT_BAD_ARGS: i32 = 4;
const EXIT_ACTION_REQUIRED: i32 = 5;
const EXIT_RUN_FAILED: i32 = 6;
const EXIT_RUN_INDETERMINATE: i32 = 7;
const EXIT_RUN_CANCELLED: i32 = 8;
const EXIT_INTERRUPTED: i32 = 130;
const POLL_INTERVAL: Duration = Duration::from_millis(150);
static HOST_LANGUAGE: std::sync::OnceLock<i18n::Language> = std::sync::OnceLock::new();
static OFFLINE_LANGUAGE: std::sync::OnceLock<i18n::Language> = std::sync::OnceLock::new();
static RECOVERY_CLI: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

fn language() -> i18n::Language {
    HOST_LANGUAGE
        .get()
        .or_else(|| OFFLINE_LANGUAGE.get())
        .copied()
        .unwrap_or_default()
}

fn print_help() {
    println!(
        "{}\n\n{}\n\n{}",
        language().text("cli.help"),
        language().text("cli.collaborationUsage"),
        language().text("terminal.launchHelp")
    );
    command_help("plugins");
    for key in ["cli.manageUsage", "cli.configUsage", "cli.chatManagement"] {
        println!("{}", language().text(key));
    }
}

// Host selectors may precede a command. Help must work without opening the
// selected Host, reading a recipe or treating an ordinary message as a command.
fn offline_help_topic(args: &[String]) -> Option<&str> {
    let mut help = args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"));
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--api" | "--host-data-dir" => {
                words.next();
            }
            "--no-auto-start-kernel" => continue,
            "help" | "--help" | "-h" => help = true,
            topic => return help.then_some(topic),
        }
    }
    help.then_some("")
}

fn command_help(topic: &str) {
    let key = match topic.trim_start_matches('/') {
        "plugins" => return println!("{}", plugins::usage()),
        "auth" => "cli.authUsage",
        "config" | "settings" => "cli.configUsage",
        "session" | "sessions" | "list" | "new" | "resume" | "fork" | "rename" | "delete"
        | "move" | "status" => "cli.manageUsage",
        "chat" => {
            println!("{}", language().text("cli.chatHelp"));
            "cli.chatManagement"
        }
        "history" => "cli.historyUsage",
        "storage" => "terminal.storageUsage",
        "branch" => "cli.branchUsage",
        "read" => "cli.readUsage",
        _ => return print_help(),
    };
    println!("{}", language().text(key));
}

#[tokio::main]
async fn main() {
    if env::args().nth(1).as_deref() == Some("member") {
        if let Err(e) = member::run(env::args().skip(2).collect()).await {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| env::var(name).ok().filter(|value| !value.is_empty()));
    let primary = locale
        .as_deref()
        .unwrap_or("C")
        .split(['-', '_', '.', '@'])
        .next();
    let _ = OFFLINE_LANGUAGE.set(
        if primary.is_some_and(|name| name.eq_ignore_ascii_case("zh")) {
            i18n::Language::ZhCn
        } else {
            i18n::Language::EnUs
        },
    );
    let _installation = match achbit_host_connection::installation::Installation::current() {
        Ok(installation) => installation,
        Err(error) => {
            eprintln!(
                "{}",
                json!({
                    "ok":false,
                    "error":"cli_installation_lease_failed",
                    "message":error.to_string(),
                })
            );
            std::process::exit(EXIT_DAEMON_UNAVAILABLE);
        }
    };
    if std::env::var("ACHBIT_SSH_ASKPASS").as_deref() == Ok("1") {
        if let Err(error) = achbit_host_connection::ssh::run_askpass_helper() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    let values: Vec<String> = env::args().skip(1).collect();
    if matches!(values.as_slice(), [topic, action, ..] if topic=="plugins" && action=="preflight") {
        match plugins::preflight::run(&values[2..]) {
            Ok(report) => println!("{report}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(EXIT_BAD_ARGS);
            }
        }
        return;
    }
    if values.first().is_some_and(|s| s == "path") {
        if let Err(e) = path_env::run(&values[1..]) {
            eprintln!("{e}");
            std::process::exit(EXIT_BAD_ARGS)
        }
        return;
    }
    #[cfg(feature = "debug-control")]
    if values.first().map(String::as_str) == Some("debug") {
        match debug::run(&values[1..]).await {
            Ok(()) => return,
            Err(message) => {
                eprintln!(
                    "{}",
                    json!({"ok":false,"error":"debug_cli_failed","message":message})
                );
                std::process::exit(EXIT_BAD_ARGS);
            }
        }
    }
    if values.first().map(String::as_str) == Some("ssh") {
        std::process::exit(ssh::run(&values[1..]));
    }
    if matches!(values.as_slice(), [v] if matches!(v.as_str(), "--version"|"-V"|"version")) {
        println!("achbit-cli {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Some(topic) = offline_help_topic(&values) {
        command_help(topic);
        return;
    }
    let args = match Args::parse(values) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}\n{}", language().text("cli.help"));
            std::process::exit(EXIT_BAD_ARGS);
        }
    };
    if matches!(args.command, Command::Help) {
        print_help();
        return;
    }
    let _ = RECOVERY_CLI.set(args.recovery_cli());
    if matches!(args.command, Command::GuiAttach)
        && (args.api.is_some() || args.host_data_dir.is_some())
    {
        eprintln!("{}", language().text("cli.guiAttachSharedHost"));
        std::process::exit(EXIT_BAD_ARGS);
    }
    let bootstrap = match KernelBootstrap::connect(
        KernelBootstrapOptions::new(args.api.clone())
            .host_data_dir(args.host_data_dir.clone())
            .auto_start(!args.no_auto_start_kernel && !matches!(args.command, Command::StopHost))
            .for_shutdown(matches!(args.command, Command::StopHost))
            .persistent(matches!(
                args.command,
                Command::StartHost | Command::GuiAttach
            )),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => {
            eprintln!(
                "{}",
                crate::language().format("cli.daemonUnavailable", &[error.to_string()])
            );
            std::process::exit(EXIT_DAEMON_UNAVAILABLE);
        }
    };
    // Machine-readable commands and lifecycle probes do not need workbench settings.
    if matches!(
        args.command,
        Command::Sessions
            | Command::Manage(_)
            | Command::Chat
            | Command::Ask(_)
            | Command::Show
            | Command::CancelPlan
            | Command::Cancel { .. }
            | Command::AttachDirectory { .. }
            | Command::DetachDirectory { .. }
            | Command::AuthLogin { .. }
            | Command::AuthLogout { .. }
            | Command::Connections
    ) {
        if let Ok(settings) = bootstrap.client().user_settings().await {
            if let Ok(selected) = i18n::Language::from_settings(&settings) {
                let _ = HOST_LANGUAGE.set(selected);
            }
        }
    }
    let result = run(bootstrap.client(), args).await;
    drop(bootstrap);
    match result {
        Ok(Outcome::Done) => {}
        Ok(Outcome::ActionRequired) => std::process::exit(EXIT_ACTION_REQUIRED),
        Ok(Outcome::Failed) => std::process::exit(EXIT_RUN_FAILED),
        Ok(Outcome::Indeterminate) => std::process::exit(EXIT_RUN_INDETERMINATE),
        Ok(Outcome::Cancelled) => std::process::exit(EXIT_RUN_CANCELLED),
        Ok(Outcome::Interrupted) => std::process::exit(EXIT_INTERRUPTED),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(EXIT_DAEMON_UNAVAILABLE);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    Help,
    Connections,
    #[cfg(target_os = "linux")]
    AuthStorage(Option<achbit_host_connection::credential_mode::CredentialMode>),
    Configure(model_services::ConfigCommand),
    AuthLogin {
        selector: String,
        device_code: bool,
    },
    AuthLogout {
        connection_id: String,
    },
    Quota {
        connection_id: String,
    },
    Usage {
        connection_id: Option<String>,
        days: u64,
    },
    Status,
    StopHost,
    StartHost,
    GuiAttach,
    Diff {
        record_id: String,
        index: usize,
    },
    Ask(String),
    Chat,
    Sessions,
    ListJson,
    NewJson,
    Fork(String),
    Manage(manage::Change),
    Settings(settings::Setting),
    Storage(String),
    Show,
    History {
        query: Value,
    },
    Branch {
        message_id: String,
    },
    Read {
        query: Value,
    },
    CancelPlan,
    Cancel {
        run_id: String,
    },
    AttachDirectory {
        path: String,
    },
    DetachDirectory {
        workspace_id: String,
    },
    OpenResource {
        workspace_id: String,
        logical_path: String,
        start_byte: Option<u64>,
    },
}

#[derive(Debug)]
struct Args {
    api: Option<String>,
    host_data_dir: Option<PathBuf>,
    no_auto_start_kernel: bool,
    workspace: Option<PathBuf>,
    session_id: Option<String>,
    wait: session::ProjectionWait,
    profile_id: Option<String>,
    recipe: Option<Value>,
    plugins: Vec<String>,
    files: Vec<String>,
    directories: Vec<String>,
    minimal: bool,
    command: Command,
}

impl Args {
    // Only repeat the Host selectors. Never echo credentials, payloads or API query strings.
    fn recovery_cli(&self) -> Option<String> {
        let mut command = "achbit-cli".to_owned();
        if let Some(api) = &self.api {
            let url = reqwest::Url::parse(api).ok()?;
            if !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || !api
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":/._-[]".contains(&b))
            {
                return None;
            }
            command.push_str(&format!(" --api {api}"));
        }
        if let Some(path) = &self.host_data_dir {
            let path = path.to_str()?;
            if path.chars().any(char::is_control) {
                return None;
            }
            let escaped = path.replace('\'', if cfg!(windows) { "''" } else { "'\\''" });
            command.push_str(&format!(" --host-data-dir '{escaped}'"));
        }
        if self.no_auto_start_kernel {
            command.push_str(" --no-auto-start-kernel");
        }
        Some(command)
    }

    fn parse(values: Vec<String>) -> Result<Self, String> {
        let mut api = None;
        let mut host_data_dir = None;
        let mut config_input = None;
        let mut api_key_file = None;
        let mut no_auto_start_kernel = false;
        let mut workspace = None;
        let mut session_id = None;
        let mut plain = false;
        let mut profile_id = None;
        let mut recipe = None;
        let mut minimal = false;
        let mut yes = false;
        let mut json_output = false;
        let mut last = false;
        let mut plugins = Vec::new();
        let mut files = Vec::new();
        let mut directories = Vec::new();
        let mut read_query = serde_json::Map::new();
        let mut positional = Vec::new();
        let mut index = 0;
        while index < values.len() {
            match values[index].as_str() {
                "--api" => {
                    index += 1;
                    api = Some(required_arg(&values, index, "--api")?.to_string());
                }
                "--host-data-dir" => {
                    index += 1;
                    host_data_dir = Some(PathBuf::from(required_arg(
                        &values,
                        index,
                        "--host-data-dir",
                    )?));
                }
                "--input" => {
                    index += 1;
                    config_input = Some(required_arg(&values, index, "--input")?.to_owned());
                }
                "--api-key-file" => {
                    index += 1;
                    api_key_file = Some(required_arg(&values, index, "--api-key-file")?.to_owned());
                }
                "--recipe" => {
                    index += 1;
                    let path = required_arg(&values, index, "--recipe")?;
                    let text = std::fs::read_to_string(path).map_err(|error| {
                        crate::language()
                            .format("cli.readRecipe", &[path.to_string(), error.to_string()])
                    })?;
                    let value: Value = serde_json::from_str(&text).map_err(|error| {
                        crate::language().format("cli.invalidRecipeJson", &[error.to_string()])
                    })?;
                    if !value.is_object() {
                        return Err(crate::language().text("cli.recipeObject").into());
                    }
                    recipe = Some(value);
                }
                "--minimal" => minimal = true,
                "--model" => {
                    index += 1;
                    profile_id = Some(required_arg(&values, index, "--model")?.to_owned());
                }
                "--no-auto-start-kernel" => no_auto_start_kernel = true,
                "--workspace" | "-C" => {
                    index += 1;
                    workspace = Some(PathBuf::from(required_arg(&values, index, "--workspace")?));
                }
                "--session" => {
                    if session_id.is_some() {
                        return Err(language().text("cli.exactSession").into());
                    }
                    index += 1;
                    session_id = Some(required_arg(&values, index, "--session")?.to_string());
                }
                "--tag" | "--kind" | "--query" | "--revision" | "--offset" | "--limit" if matches!(positional.as_slice(), [group, command, ..] if group == "plugins" && command == "search") =>
                {
                    positional.push(values[index].clone());
                }
                "--view" | "--record" | "--request" | "--before" | "--limit" | "--offset" => {
                    let option = values[index].clone();
                    index += 1;
                    let value = required_arg(&values, index, &option)?;
                    let field = match option.as_str() {
                        "--view" => "view",
                        "--record" => "recordId",
                        "--request" => "providerRequestId",
                        "--before" => "before",
                        "--offset" => "offset",
                        _ => "limit",
                    };
                    let value = if matches!(field, "before" | "limit" | "offset") {
                        let number = value.parse::<u64>().map_err(|_| {
                            crate::language().format("cli.positiveInteger", &[option.to_string()])
                        })?;
                        if (number == 0 && field == "limit")
                            || (field == "limit" && number > 50)
                            || number > 9_007_199_254_740_991
                        {
                            return Err(
                                crate::language().format("cli.optionRange", &[option.to_string()])
                            );
                        }
                        json!(number)
                    } else {
                        json!(value)
                    };
                    read_query.insert(field.into(), value);
                }
                "--plain" => plain = true,
                "--yes" if !yes => yes = true,
                "--market" | "--version" | "--plan" | "--request-id" | "--async" | "--offline"
                | "--json"
                    if positional.first().map(String::as_str) == Some("plugins") =>
                {
                    if values[index] != "--json" {
                        positional.push(values[index].clone());
                    }
                }
                "--json" if !json_output => json_output = true,
                "--last" if !last => last = true,
                "--plugin" => {
                    index += 1;
                    plugins.push(required_arg(&values, index, "--plugin")?.to_string());
                }
                "--file" => {
                    index += 1;
                    files.push(required_arg(&values, index, "--file")?.to_string());
                }
                "--directory" => {
                    index += 1;
                    directories.push(required_arg(&values, index, "--directory")?.to_string());
                }
                "--help" | "-h" => positional.push("help".to_string()),
                value if value.starts_with('-') => {
                    return Err(crate::language().format("cli.unknownOption", &[value.to_string()]))
                }
                _ => positional.push(values[index].clone()),
            }
            index += 1;
        }
        if session_id.is_some() && workspace.is_some() {
            return Err(crate::language()
                .text("cli.sessionWorkspaceConflict")
                .to_string());
        }
        let verb = positional.first().map(String::as_str);
        if (yes && verb != Some("delete"))
            || (json_output && !matches!(verb, Some("new" | "sessions" | "list")))
            || (last && !matches!(verb, Some("resume" | "fork")))
        {
            return Err(language().text("cli.manageUsage").into());
        }
        let config_command =
            model_services::ConfigCommand::parse(&positional, config_input, api_key_file)?;
        let command = if let Some(command) = config_command {
            Command::Configure(command)
        } else {
            match positional.first().map(String::as_str) {
                None => Command::Chat,
                Some("config" | "settings") if session_id.is_none() && workspace.is_none() => {
                    Command::Settings(settings::Setting::parse(
                        &positional[1..]
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>(),
                    )?)
                }
                Some(name @ ("delete" | "rename" | "move")) if workspace.is_none() => {
                    Command::Manage(manage::Change::parse(
                        name,
                        &positional[1..],
                        session_id.as_deref(),
                        yes,
                    )?)
                }
                Some("help") => Command::Help,
                Some("status") if positional.len() == 1 => Command::Status,
                Some("connections" | "models") if positional.len() == 1 => Command::Connections,
                Some("auth") => match positional.get(1).map(String::as_str) {
                    Some("status") if positional.len() == 2 => Command::Connections,
                    #[cfg(target_os = "linux")]
                    Some("storage") if positional.len() <= 3 && api.is_none() => {
                        let mode = positional
                            .get(2)
                            .map(|name| name.parse())
                            .transpose()
                            .map_err(|_| crate::language().text("cli.authUsage"))?;
                        Command::AuthStorage(mode)
                    }
                    Some("login") if (3..=4).contains(&positional.len()) => {
                        let ssh = env::var_os("SSH_CONNECTION").is_some()
                            || env::var_os("SSH_CLIENT").is_some();
                        Command::AuthLogin {
                            selector: positional[2].clone(),
                            device_code: model_services::device_login(
                                positional.get(3).map(String::as_str),
                                ssh,
                            )?,
                        }
                    }
                    Some("logout") if positional.len() == 3 => Command::AuthLogout {
                        connection_id: positional[2].clone(),
                    },
                    _ => return Err(crate::language().text("cli.authUsage").into()),
                },
                Some("quota") if positional.len() == 2 => Command::Quota {
                    connection_id: positional[1].clone(),
                },
                Some("usage") if positional.len() <= 3 => {
                    let days: u64 = positional
                        .get(2)
                        .map(|v| v.parse())
                        .transpose()
                        .map_err(|_| crate::language().text("cli.daysInteger"))?
                        .unwrap_or(30);
                    if !(1..=366).contains(&days) {
                        return Err(crate::language().text("cli.daysRange").into());
                    }
                    Command::Usage {
                        connection_id: positional.get(1).filter(|v| v.as_str() != "all").cloned(),
                        days,
                    }
                }
                Some("stop-host") if positional.len() == 1 => Command::StopHost,
                Some("start-host") if positional.len() == 1 => Command::StartHost,
                Some("gui-attach") if positional.len() == 1 => Command::GuiAttach,
                Some("diff") if positional.len() == 3 => Command::Diff {
                    record_id: positional[1].clone(),
                    index: positional[2]
                        .parse()
                        .map_err(|_| "diff index must be a nonnegative integer")?,
                },
                Some("storage") => {
                    let filter = positional.get(1).map(String::as_str).unwrap_or("");
                    if positional.len() > 2
                        || session_id.is_some()
                        || workspace.is_some()
                        || !matches!(filter, "" | "all" | "archived" | "old" | "pending")
                    {
                        return Err(language().text("terminal.storageUsage").into());
                    }
                    Command::Storage(filter.to_owned())
                }
                Some("sessions" | "list")
                    if positional.len() == 1 && session_id.is_none() && workspace.is_none() =>
                {
                    if json_output {
                        Command::ListJson
                    } else {
                        Command::Sessions
                    }
                }
                Some("new") if positional.len() == 1 && session_id.is_none() => {
                    if json_output {
                        Command::NewJson
                    } else {
                        Command::Chat
                    }
                }
                Some("resume")
                    if positional.len() <= 2
                        && session_id.is_none()
                        && workspace.is_none()
                        && (!last || positional.len() == 1) =>
                {
                    let selector = positional.get(1).cloned().unwrap_or_else(|| {
                        if last {
                            "--last".into()
                        } else {
                            String::new()
                        }
                    });
                    if !last && positional.len() == 2 {
                        manage::check_selector(&selector)?;
                    }
                    session_id = Some(selector);
                    Command::Chat
                }
                Some("fork") if workspace.is_none() => {
                    let selector = match (last, session_id.as_deref(), &positional[1..]) {
                        (true, None, []) => "--last".into(),
                        (false, None, [selector]) => {
                            manage::check_selector(selector)?;
                            selector.clone()
                        }
                        (false, Some(id), []) if manage::valid_id(id) => id.into(),
                        _ => return Err(language().text("cli.manageUsage").into()),
                    };
                    Command::Fork(selector)
                }
                Some("sessions" | "new" | "resume") => {
                    return Err(crate::language().text("cli.sessionsUsage").into())
                }
                Some("chat") if positional.len() == 1 => Command::Chat,
                Some("show") => Command::Show,
                Some("branch") => {
                    if positional.len() != 2
                        || session_id.is_none()
                        || workspace.is_some()
                        || positional[1].trim().is_empty()
                    {
                        return Err(crate::language().text("cli.branchUsage").into());
                    }
                    Command::Branch {
                        message_id: positional[1].clone(),
                    }
                }
                Some("history") if session_id.is_none() && workspace.is_none() => {
                    Command::History {
                        query: history::parse(&positional[1..], &read_query)?,
                    }
                }
                Some("history") => return Err(language().text("cli.historyUsage").into()),
                Some("read") => {
                    if positional.len() != 1 || session_id.is_none() {
                        return Err(crate::language().text("cli.readUsage").into());
                    }
                    Command::Read {
                        query: Value::Object(read_query.clone()),
                    }
                }
                Some("ask") => {
                    let text = positional[1..].join(" ");
                    if text.trim().is_empty() {
                        return Err(crate::language().text("cli.askEmpty").to_string());
                    }
                    Command::Ask(text)
                }
                Some("cancel-plan") => {
                    if positional.len() != 1 {
                        return Err(crate::language().text("cli.cancelPlanUsage").to_string());
                    }
                    Command::CancelPlan
                }
                Some("cancel") => {
                    if positional.len() != 2 {
                        return Err(crate::language().text("cli.cancelUsage").to_string());
                    }
                    Command::Cancel {
                        run_id: positional[1].clone(),
                    }
                }
                Some("attach-directory") => {
                    if positional.len() != 2 {
                        return Err(crate::language().text("cli.attachUsage").to_string());
                    }
                    Command::AttachDirectory {
                        path: positional[1].clone(),
                    }
                }
                Some("detach-directory") => {
                    if positional.len() != 2 {
                        return Err(crate::language().text("cli.detachUsage").to_string());
                    }
                    Command::DetachDirectory {
                        workspace_id: positional[1].clone(),
                    }
                }
                Some("open-resource") => {
                    if positional.len() != 3 && positional.len() != 4 {
                        return Err(crate::language().text("cli.openResourceUsage").to_string());
                    }
                    Command::OpenResource {
                        workspace_id: positional[1].clone(),
                        logical_path: positional[2].clone(),
                        start_byte: positional
                            .get(3)
                            .map(|value| value.parse::<u64>().map_err(|_| "invalid startByte"))
                            .transpose()?,
                    }
                }
                Some(other) => {
                    return Err(crate::language().format("cli.unknownCommand", &[other.to_string()]))
                }
            }
        };
        if matches!(
            command,
            Command::Configure(
                model_services::ConfigCommand::Executors
                    | model_services::ConfigCommand::Collaboration { .. }
                    | model_services::ConfigCommand::RegisterExecutor { .. }
                    | model_services::ConfigCommand::VerifyExecutor(_)
            )
        ) && (workspace.is_some()
            || session_id.is_some()
            || !files.is_empty()
            || !directories.is_empty()
            || profile_id.is_some()
            || !plugins.is_empty()
            || plain)
        {
            let usage = if matches!(
                command,
                Command::Configure(model_services::ConfigCommand::Collaboration { .. })
            ) {
                "cli.collaborationUsage"
            } else {
                "cli.executorUsage"
            };
            return Err(language().text(usage).into());
        }
        if (profile_id.is_some() || plain)
            && matches!(
                command,
                Command::Manage(_) | Command::Settings(_) | Command::Fork(_)
            )
        {
            return Err(language().text("cli.manageUsage").into());
        }
        if minimal
            && (session_id.is_some()
                || recipe.is_some()
                || !matches!(command, Command::Chat | Command::NewJson | Command::Ask(_)))
        {
            return Err(language().text("terminal.minimalOptions").into());
        }
        // History's before is a context count. Read's before is a sequence.
        if matches!(command, Command::Read { .. }) && read_query.get("before") == Some(&json!(0)) {
            return Err(crate::language().format("cli.optionRange", &["--before".to_string()]));
        }
        if !read_query.is_empty()
            && !matches!(command, Command::Read { .. } | Command::History { .. })
        {
            return Err(crate::language().text("cli.readOptions").into());
        }
        if recipe.is_some()
            && (session_id.is_some()
                || !matches!(command, Command::Ask(_) | Command::Chat | Command::NewJson))
        {
            return Err(crate::language().text("cli.recipeOptions").into());
        }
        Ok(Self {
            api,
            host_data_dir,
            no_auto_start_kernel,
            workspace,
            session_id,
            wait: session::ProjectionWait {
                plain,
                timeout: session::run_timeout(&command, env::var("ACHBIT_CLI_RUN_TIMEOUT_MS"))?,
            },
            profile_id,
            recipe,
            minimal,
            plugins,
            files,
            directories,
            command,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Done,
    ActionRequired,
    Failed,
    Indeterminate,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone)]
struct PluginBinding {
    selections: Vec<PluginSelectionInput>,
}

async fn resolve_cli_filesystem_references(
    client: &HttpKernelClient,
    session_id: &str,
    files: &[String],
    directories: &[String],
) -> Result<Vec<FilesystemReference>, String> {
    if files.len() + directories.len() > achbit_kernel_abi::MAX_MESSAGE_FILESYSTEM_REFERENCES {
        return Err(crate::language().text("cli.attachmentLimit").to_string());
    }
    let references = files
        .iter()
        .map(|path| FilesystemReferencePathInput {
            path: path.clone(),
            kind: "file".to_string(),
        })
        .chain(directories.iter().map(|path| FilesystemReferencePathInput {
            path: path.clone(),
            kind: "directory".to_string(),
        }))
        .collect::<Vec<_>>();
    if references.is_empty() {
        return Ok(Vec::new());
    }
    client
        .resolve_conversation_filesystem_references(session_id, references)
        .await
        .map_err(|error| error.to_string())
}

async fn run(client: &HttpKernelClient, args: Args) -> Result<Outcome, String> {
    if !args.plugins.is_empty() && !matches!(&args.command, Command::Ask(_) | Command::Chat) {
        return Err(crate::language().text("cli.pluginOptions").to_string());
    }
    if (!args.files.is_empty() || !args.directories.is_empty())
        && !matches!(&args.command, Command::Ask(_))
    {
        return Err(crate::language().text("cli.fileOptions").to_string());
    }
    #[cfg(target_os = "linux")]
    model_services::verify_credential_write(client, &args).await?;
    match args.command {
        Command::Help => Ok(Outcome::Done),
        Command::Storage(filter) => {
            let result = storage::read(client, &filter, language()).await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
            );
            Ok(Outcome::Done)
        }
        Command::Manage(change) => manage::run(client, change).await.map(|()| Outcome::Done),
        Command::Settings(setting) => {
            println!("{}", setting.run(client).await?);
            Ok(Outcome::Done)
        }
        Command::NewJson => {
            let session = open_session(
                client,
                None,
                args.workspace.as_ref(),
                args.profile_id.as_deref(),
                args.recipe.as_ref(),
                args.minimal,
            )
            .await?;
            println!("{}", manage::status(&session));
            Ok(Outcome::Done)
        }
        Command::Fork(selector) => {
            let id = manage::resolve(client, &selector).await?;
            let source = client
                .conversation_projection(&id)
                .await
                .map_err(|e| e.to_string())?;
            let result = session_navigation::branch(language(), client, &source, "").await?;
            println!(
                "{}",
                json!({"sessionId":result.session_id,"sourceSessionId":id})
            );
            Ok(Outcome::Done)
        }
        Command::Sessions | Command::ListJson => {
            let items = manage::sessions(client).await?;
            if matches!(args.command, Command::ListJson) {
                println!(
                    "{}",
                    json!(items.iter().map(manage::summary).collect::<Vec<_>>())
                );
            } else {
                print_sessions(&items, None);
            }
            Ok(Outcome::Done)
        }
        Command::Connections => model_services::connections(client).await,
        #[cfg(target_os = "linux")]
        Command::AuthStorage(mode) => {
            model_services::storage(client, args.host_data_dir, mode).await
        }
        Command::Configure(command) => model_services::configure(client, command).await,
        Command::AuthLogin {
            selector,
            device_code,
        } => model_services::login(client, &selector, device_code).await,
        Command::AuthLogout { connection_id } => {
            client
                .logout_model_connection(&connection_id)
                .await
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                crate::language().format("cli.loggedOut", &[connection_id.to_string()])
            );
            Ok(Outcome::Done)
        }
        Command::Quota { connection_id } => {
            let value = client
                .model_quota(&connection_id)
                .await
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
            );
            Ok(Outcome::Done)
        }
        Command::Usage {
            connection_id,
            days,
        } => {
            model_services::usage(
                client,
                connection_id.as_deref(),
                days,
                args.session_id.as_deref(),
            )
            .await
        }
        Command::GuiAttach => gui_attach::serve().await.map(|()| Outcome::Done),
        Command::StartHost => {
            println!("{}", crate::language().text("cli.hostStarted"));
            Ok(Outcome::Done)
        }
        Command::StopHost => {
            client
                .stop_host()
                .await
                .map_err(|error| error.to_string())?;
            println!("{}", crate::language().text("cli.hostStopping"));
            Ok(Outcome::Done)
        }
        Command::Diff { record_id, index } => {
            let session_id = require_session(args.session_id.as_deref())?;
            let change = client
                .conversation_change_read(session_id, &record_id, index)
                .await
                .map_err(|error| error.to_string())?;
            print!("{}", change.unified_diff());
            Ok(Outcome::Done)
        }
        Command::Status => {
            if let Some(id) = args.session_id.as_deref() {
                if !manage::valid_id(id) {
                    return Err(language().text("cli.exactSession").into());
                }
                let session = client
                    .conversation_projection(id)
                    .await
                    .map_err(|e| e.to_string())?;
                println!("{}", manage::status(&session));
                return Ok(Outcome::Done);
            }
            let status = client
                .daemon_status()
                .await
                .map_err(|error| error.to_string())?;
            println!(
                "{}: {}",
                status.service,
                if status.ok { "ready" } else { "not ready" }
            );
            Ok(Outcome::Done)
        }
        Command::Ask(text) => {
            let projection = open_session(
                client,
                args.session_id.as_deref(),
                args.workspace.as_ref(),
                args.profile_id.as_deref(),
                args.recipe.as_ref(),
                args.minimal,
            )
            .await?;
            let filesystem_references = resolve_cli_filesystem_references(
                client,
                &projection.session_id,
                &args.files,
                &args.directories,
            )
            .await?;
            let plugin_binding = resolve_plugin_selections(client, &args.plugins).await?;
            if !args.wait.plain {
                eprintln!("session: {}", projection.session_id);
            }
            submit_input_and_wait(
                client,
                &projection,
                &text,
                args.profile_id.as_deref(),
                &filesystem_references,
                plugin_binding.as_ref(),
                args.wait,
            )
            .await
        }
        Command::Chat => {
            let session = match args.session_id.as_deref() {
                Some("") => match manage::pick(client).await? {
                    Some(id) => Some(id),
                    None => return Ok(Outcome::Done),
                },
                Some(selector) => Some(manage::resolve(client, selector).await?),
                None => None,
            };
            run_chat(
                client,
                session.as_deref(),
                args.workspace.as_ref(),
                &args.plugins,
                args.profile_id.as_deref(),
                args.recipe.as_ref(),
                args.minimal,
            )
            .await
        }
        Command::History { query } => {
            let result = client
                .conversation_history(&query)
                .await
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
            );
            Ok(Outcome::Done)
        }
        Command::Branch { message_id } => {
            let session_id = require_session(args.session_id.as_deref())?;
            let projection = client
                .branch_conversation(session_id, &message_id)
                .await
                .map_err(|error| error.to_string())?;
            println!(
                "{}",
                json!({"sessionId": projection.session_id, "sourceSessionId": session_id, "messageId": message_id})
            );
            Ok(Outcome::Done)
        }
        Command::Read { query } => {
            let session_id = require_session(args.session_id.as_deref())?;
            let result = client
                .conversation_read(session_id, &query)
                .await
                .map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&result).map_err(|error| error.to_string())?
            );
            Ok(Outcome::Done)
        }
        Command::Show => {
            let session_id = require_session(args.session_id.as_deref())?;
            let projection = client
                .conversation_projection(session_id)
                .await
                .map_err(|error| error.to_string())?;
            render_projection(&mut io::stdout().lock(), &projection)
                .map_err(|error| error.to_string())?;
            if render_pending_agent_decisions(client, &projection).await? {
                return Ok(Outcome::ActionRequired);
            }
            Ok(outcome_for_projection(&projection).unwrap_or(Outcome::Done))
        }
        Command::CancelPlan => {
            let session_id = require_session(args.session_id.as_deref())?;
            let before = client
                .conversation_projection(session_id)
                .await
                .map_err(|error| error.to_string())?;
            let plan = before
                .pending_plan
                .as_ref()
                .ok_or_else(|| crate::language().text("cli.noPlan").to_string())?;
            let command = plan_cancel_command(session_id, &new_id("command"), plan);
            submit_checked(client, session_id, &command).await?;
            wait_for_projection(client, &before, args.wait).await
        }
        Command::Cancel { run_id } => {
            let session_id = require_session(args.session_id.as_deref())?;
            let command = cancel_command(session_id, &new_id("command"), &run_id);
            submit_checked(client, session_id, &command).await?;
            let projection = client
                .conversation_projection(session_id)
                .await
                .map_err(|error| error.to_string())?;
            render_run_state(&mut io::stdout().lock(), &projection)
                .map_err(|error| error.to_string())?;
            Ok(outcome_for_projection(&projection).unwrap_or(Outcome::Done))
        }
        Command::AttachDirectory { path } => {
            let session_id = require_session(args.session_id.as_deref())?;
            let before = client
                .conversation_projection(session_id)
                .await
                .map_err(|error| error.to_string())?;
            let projection = client
                .attach_conversation_directory_index(session_id, &path)
                .await
                .map_err(|error| error.to_string())?;
            let added = projection
                .session_directory_indexes
                .iter()
                .filter(|binding| {
                    before
                        .session_directory_indexes
                        .iter()
                        .all(|existing| existing.workspace_id != binding.workspace_id)
                })
                .collect::<Vec<_>>();
            if let [binding] = added.as_slice() {
                println!(
                    "{}",
                    crate::language().format(
                        "cli.attached",
                        &[
                            binding.display_name.to_string(),
                            binding.workspace_id.to_string()
                        ]
                    )
                );
            } else {
                println!("{}", crate::language().text("cli.directoriesUpdated"));
            }
            Ok(Outcome::Done)
        }
        Command::DetachDirectory { workspace_id } => {
            let session_id = require_session(args.session_id.as_deref())?;
            client
                .detach_conversation_directory_index(session_id, &workspace_id)
                .await
                .map_err(|error| error.to_string())?;
            println!(
                "{}",
                crate::language().format("cli.detached", &[workspace_id.to_string()])
            );
            Ok(Outcome::Done)
        }
        Command::OpenResource {
            workspace_id,
            logical_path,
            start_byte,
        } => {
            let session_id = require_session(args.session_id.as_deref())?;
            let resource = client
                .conversation_resource_read_range(
                    session_id,
                    &workspace_id,
                    &logical_path,
                    start_byte,
                )
                .await
                .map_err(|error| error.to_string())?;
            if let Some(next) = resource.next_byte {
                eprintln!(
                    "{}",
                    crate::language().format(
                        "cli.resourceContinue",
                        &[
                            session_id.to_string(),
                            workspace_id.to_string(),
                            format!("{:?}", logical_path),
                            next.to_string()
                        ]
                    )
                );
            }
            print!("{}", resource.content);
            if !resource.content.ends_with('\n') {
                println!();
            }
            Ok(Outcome::Done)
        }
    }
}

fn model_only_approval_wait(projection: &SessionProjection) -> bool {
    projection
        .run
        .as_ref()
        .is_some_and(|r| r.status == "waiting" && r.waiting_reason.as_deref() == Some("approval"))
        && projection.current_approvals().next().is_some()
        && projection.human_approvals().next().is_none()
        && projection.pending_plan.is_none()
        && projection.pending_interaction.is_none()
}

fn approval_action_required(projection: &SessionProjection) -> bool {
    projection.approval_recovery().is_some() || projection.human_approvals().next().is_some()
}

fn outcome_for_projection(projection: &SessionProjection) -> Option<Outcome> {
    if approval_action_required(projection)
        || projection
            .pending_agent_decisions
            .iter()
            .flatten()
            .next()
            .is_some()
    {
        return Some(Outcome::ActionRequired);
    }
    if model_only_approval_wait(projection) {
        return None;
    }
    outcome_for_status(&projection.run.as_ref()?.status)
}

fn outcome_for_status(status: &str) -> Option<Outcome> {
    match status {
        "failed" | "releaseFailed" => Some(Outcome::Failed),
        "indeterminate" => Some(Outcome::Indeterminate),
        "completed" => Some(Outcome::Done),
        "cancelled" => Some(Outcome::Cancelled),
        "waiting" => Some(Outcome::ActionRequired),
        _ => None,
    }
}

fn require_session(session_id: Option<&str>) -> Result<&str, String> {
    session_id.ok_or_else(|| crate::language().text("cli.sessionRequired").to_string())
}

fn required_arg<'a>(values: &'a [String], index: usize, option: &str) -> Result<&'a str, String> {
    values
        .get(index)
        .map(String::as_str)
        .ok_or_else(|| crate::language().format("cli.missingArgument", &[option.to_string()]))
}

#[cfg(test)]
mod tests;
