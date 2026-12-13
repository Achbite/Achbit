#[path = "../../shared/conversation_input.rs"]
mod conversation_input;
// CLI retains its existing Chinese messages; TUI also uses the shared locale loader.
mod chat_editor;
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
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const EXIT_DAEMON_UNAVAILABLE: i32 = 3;
const EXIT_BAD_ARGS: i32 = 4;
const EXIT_ACTION_REQUIRED: i32 = 5;
const EXIT_RUN_FAILED: i32 = 6;
const EXIT_RUN_INDETERMINATE: i32 = 7;
const EXIT_RUN_CANCELLED: i32 = 8;
const EXIT_INTERRUPTED: i32 = 130;
const POLL_INTERVAL: Duration = Duration::from_millis(150);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

static HOST_LANGUAGE: std::sync::OnceLock<i18n::Language> = std::sync::OnceLock::new();
static OFFLINE_LANGUAGE: std::sync::OnceLock<i18n::Language> = std::sync::OnceLock::new();

fn language() -> i18n::Language {
    HOST_LANGUAGE
        .get()
        .or_else(|| OFFLINE_LANGUAGE.get())
        .copied()
        .unwrap_or_default()
}

fn print_help() {
    println!(
        "{}\n\n{}",
        language().text("cli.help"),
        language().text("terminal.launchHelp")
    );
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
    if values
        .iter()
        .any(|value| matches!(value.as_str(), "--help" | "-h"))
    {
        print_help();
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

#[derive(Debug, Clone)]
struct Args {
    api: Option<String>,
    host_data_dir: Option<PathBuf>,
    no_auto_start_kernel: bool,
    workspace: Option<PathBuf>,
    session_id: Option<String>,
    plain: bool,
    profile_id: Option<String>,
    recipe: Option<Value>,
    plugins: Vec<String>,
    files: Vec<String>,
    directories: Vec<String>,
    minimal: bool,
    command: Command,
}

impl Args {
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
                    index += 1;
                    session_id = Some(required_arg(&values, index, "--session")?.to_string());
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
                        if (number == 0 && field != "offset")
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
        let config_command =
            model_services::ConfigCommand::parse(&positional, config_input, api_key_file)?;
        let command = if let Some(command) = config_command {
            Command::Configure(command)
        } else {
            match positional.first().map(String::as_str) {
                None => Command::Chat,
                Some("help") => Command::Help,
                Some("status") => Command::Status,
                Some("connections" | "models") if positional.len() == 1 => Command::Connections,
                Some("auth") => match positional.get(1).map(String::as_str) {
                    Some("status") if positional.len() == 2 => Command::Connections,
                    Some("login") if (3..=4).contains(&positional.len()) => {
                        let method = positional.get(3).map(String::as_str).unwrap_or("browser");
                        if !matches!(method, "browser" | "device") {
                            return Err(crate::language().text("cli.loginMethod").into());
                        }
                        Command::AuthLogin {
                            selector: positional[2].clone(),
                            device_code: method == "device",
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
                Some("sessions")
                    if positional.len() == 1 && session_id.is_none() && workspace.is_none() =>
                {
                    Command::Sessions
                }
                Some("new") if positional.len() == 1 && session_id.is_none() => Command::Chat,
                Some("resume")
                    if positional.len() == 2 && session_id.is_none() && workspace.is_none() =>
                {
                    session_id = Some(session_navigation::resolve_selector(
                        language(),
                        &positional[1],
                        None,
                    )?);
                    Command::Chat
                }
                Some("sessions" | "new" | "resume") => {
                    return Err(crate::language().text("cli.sessionsUsage").into())
                }
                Some("chat") => Command::Chat,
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
            return Err(language().text("cli.executorUsage").into());
        }
        if minimal
            && (session_id.is_some()
                || recipe.is_some()
                || !matches!(command, Command::Chat | Command::Ask(_)))
        {
            return Err(language().text("terminal.minimalOptions").into());
        }
        if !read_query.is_empty()
            && !matches!(command, Command::Read { .. } | Command::History { .. })
        {
            return Err(crate::language().text("cli.readOptions").into());
        }
        if recipe.is_some()
            && (session_id.is_some() || !matches!(command, Command::Ask(_) | Command::Chat))
        {
            return Err(crate::language().text("cli.recipeOptions").into());
        }
        Ok(Self {
            api,
            host_data_dir,
            no_auto_start_kernel,
            workspace,
            session_id,
            plain,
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

async fn resolve_plugin_selections(
    client: &HttpKernelClient,
    plugin_uris: &[String],
    filesystem_references: &[FilesystemReference],
) -> Result<Option<PluginBinding>, String> {
    if plugin_uris.is_empty() && filesystem_references.is_empty() {
        return Ok(None);
    }
    let catalog = client
        .conversation_plugin_catalog()
        .await
        .map_err(|error| error.to_string())?;
    let mut effective_uris = plugin_uris.to_vec();
    for reference in filesystem_references {
        if reference.kind != "file" {
            continue;
        }
        let Some(media_type) = reference.media_type.as_deref() else {
            return Err(crate::language().text("cli.fileMediaType").to_string());
        };
        let matches = catalog
            .plugins
            .iter()
            .filter(|plugin| {
                plugin
                    .activation_media_types
                    .iter()
                    .any(|candidate| candidate == media_type)
            })
            .collect::<Vec<_>>();
        if media_type == "application/pdf" && matches.len() != 1 {
            return Err("plugin_selection_unavailable:application/pdf".to_string());
        }
        if let [plugin] = matches.as_slice() {
            effective_uris.push(plugin.uri.clone());
        }
    }
    if effective_uris.is_empty() {
        return Ok(None);
    }
    plugin_binding_from_catalog(catalog, &effective_uris).map(Some)
}

async fn resolve_cli_filesystem_references(
    client: &HttpKernelClient,
    session_id: &str,
    files: &[String],
    directories: &[String],
) -> Result<Vec<FilesystemReference>, String> {
    if files.len() + directories.len() > 8 {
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

fn plugin_binding_from_catalog(
    catalog: PluginCatalogProjection,
    plugin_uris: &[String],
) -> Result<PluginBinding, String> {
    let mut seen = HashSet::new();
    let mut selections = Vec::with_capacity(plugin_uris.len());
    for uri in plugin_uris {
        if !seen.insert(uri.as_str()) {
            continue;
        }
        let plugin = catalog
            .plugins
            .iter()
            .find(|plugin| plugin.uri == *uri)
            .ok_or_else(|| crate::language().format("cli.pluginMissing", &[uri.to_string()]))?;
        if let Some(error) = plugin_unavailable_reason(plugin) {
            return Err(error);
        }
        selections.push(PluginSelectionInput {
            selection_id: new_id("plugin-selection"),
            uri: plugin.uri.clone(),
            label: plugin.display_name.clone(),
        });
    }
    Ok(PluginBinding { selections })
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
        Command::Sessions => {
            let catalog = client
                .conversation_catalog()
                .await
                .map_err(|error| error.to_string())?;
            print_sessions(&session_navigation::ordered_sessions(catalog), None);
            Ok(Outcome::Done)
        }
        Command::Connections => model_services::connections(client).await,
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
            let plugin_binding =
                resolve_plugin_selections(client, &args.plugins, &filesystem_references).await?;
            if !args.plain {
                eprintln!("session: {}", projection.session_id);
            }
            submit_input_and_wait(
                client,
                &projection,
                &text,
                args.profile_id.as_deref(),
                &filesystem_references,
                plugin_binding.as_ref(),
                args.plain,
            )
            .await
        }
        Command::Chat => {
            run_chat(
                client,
                args.session_id.as_deref(),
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
            wait_for_projection(client, &before, args.plain).await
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

async fn open_session(
    client: &HttpKernelClient,
    session_id: Option<&str>,
    workspace: Option<&PathBuf>,
    profile_id: Option<&str>,
    recipe: Option<&Value>,
    minimal: bool,
) -> Result<SessionProjection, String> {
    if let Some(session_id) = session_id {
        if recipe.is_some() {
            return Err(crate::language().text("cli.recipeExisting").into());
        }
        return client
            .conversation_projection(session_id)
            .await
            .map_err(|error| error.to_string());
    }
    let workspace_paths = match workspace {
        Some(path) => Some(vec![path
            .canonicalize()
            .map_err(|error| {
                crate::language().format(
                    "cli.workspaceUnavailable",
                    &[(path.display()).to_string(), error.to_string()],
                )
            })?
            .to_string_lossy()
            .to_string()]),
        None => None,
    };
    let created = client
        .create_conversation_session(&CreateConversationSessionRequest {
            subagent_settings: None,
            recipe: recipe.cloned(),
            session_id: None,
            workspace_paths,
            project_id: None,
            profile_id: profile_id.map(str::to_owned),
        })
        .await
        .map_err(|error| error.to_string())?;
    if minimal {
        let id = new_id("command");
        conversation_input::start_minimal(language(), client, &created, &id)
            .await
            .map_err(|e| format!("{}: {e}", created.session_id))
    } else {
        Ok(created)
    }
}

async fn submit_input_and_wait(
    client: &HttpKernelClient,
    before: &SessionProjection,
    text: &str,
    profile_id: Option<&str>,
    filesystem_references: &[FilesystemReference],
    plugin_binding: Option<&PluginBinding>,
    plain: bool,
) -> Result<Outcome, String> {
    let child =
        conversation_input::child_reply_projection(language(), client, before, text).await?;
    let target = child.as_ref().unwrap_or(before);
    let command = contextual_input_command(
        target,
        text,
        profile_id,
        filesystem_references,
        plugin_binding,
    )?;
    submit_checked(client, &target.session_id, &command).await?;
    if let Some(notice) = saved_mode_notice(&command) {
        println!("{notice}");
        return Ok(Outcome::Done);
    }
    if matches!(
        command["type"].as_str(),
        Some("session.permissions.set" | "approval.revoke")
    ) {
        println!("{}", crate::language().text("cli.permissionsSaved"));
        return Ok(Outcome::Done);
    }
    wait_for_projection(client, before, plain).await
}

fn saved_mode_notice(command: &Value) -> Option<String> {
    if command["type"] != "session.mode.set" {
        return None;
    }
    Some(language().format("cli.nextMode", &[command["mode"].as_str()?.into()]))
}

fn contextual_input_command(
    projection: &SessionProjection,
    text: &str,
    profile_id: Option<&str>,
    filesystem_references: &[FilesystemReference],
    plugin_binding: Option<&PluginBinding>,
) -> Result<serde_json::Value, String> {
    conversation_input::contextual_input_command(
        language(),
        projection,
        text,
        &new_id("command"),
        profile_id,
        filesystem_references,
        plugin_binding.map_or(&[], |binding| binding.selections.as_slice()),
    )
}

async fn submit_checked(
    client: &HttpKernelClient,
    session_id: &str,
    command: &serde_json::Value,
) -> Result<(), String> {
    let reply = client
        .submit_conversation_command(session_id, command)
        .await
        .map_err(|error| error.to_string())?;
    if reply.status == "rejected" {
        let error = reply
            .error
            .map(|value| format!("{}: {}", value.code, value.message))
            .unwrap_or_else(|| crate::language().text("cli.commandRejected").to_string());
        return Err(error);
    }
    Ok(())
}

async fn wait_for_projection(
    client: &HttpKernelClient,
    before: &SessionProjection,
    plain: bool,
) -> Result<Outcome, String> {
    let deadline = env::var("ACHBIT_CLI_RUN_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(|milliseconds| Instant::now() + Duration::from_millis(milliseconds));
    let session_id = &before.session_id;
    let mut output = if plain {
        CliRenderState::default()
    } else {
        CliRenderState::after(before)
    };
    loop {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            output
                .finish_text(&mut io::stdout().lock())
                .map_err(|error| error.to_string())?;
            return Err(crate::language().text("cli.runTimeout").to_string());
        }
        let projection = match client.conversation_projection(session_id).await {
            Ok(projection) => projection,
            Err(error) => {
                output
                    .finish_text(&mut io::stdout().lock())
                    .map_err(|error| error.to_string())?;
                return Err(error.to_string());
            }
        };
        if !plain {
            output
                .render(&mut io::stdout().lock(), &projection)
                .map_err(|error| error.to_string())?;
        }
        if projection
            .pending_agent_decisions
            .iter()
            .flatten()
            .next()
            .is_some()
        {
            output
                .finish_text(&mut io::stdout().lock())
                .map_err(|error| error.to_string())?;
            if render_pending_agent_decisions(client, &projection).await? {
                return Ok(Outcome::ActionRequired);
            }
        }
        if let Some(run) = projection.run.as_ref() {
            if projection.human_approvals().next().is_some()
                || (run.status == "waiting" && !model_only_approval_wait(&projection))
            {
                output
                    .render_action_required(&mut io::stdout().lock(), &projection)
                    .map_err(|error| error.to_string())?;
                return Ok(Outcome::ActionRequired);
            }
            if is_terminal_run_status(&run.status) {
                if plain && run.status == "completed" {
                    render::render_final_message(
                        &mut io::stdout().lock(),
                        &projection,
                        before.messages.len(),
                    )
                    .map_err(|error| error.to_string())?;
                } else if !plain {
                    let mut stdout = io::stdout().lock();
                    output
                        .finish_run(&mut stdout, &projection)
                        .map_err(|error| error.to_string())?;
                    render_run_state(&mut stdout, &projection)
                        .map_err(|error| error.to_string())?;
                    stdout.flush().map_err(|error| error.to_string())?;
                }
                render_terminal_error(&mut io::stderr().lock(), &projection)
                    .map_err(|error| error.to_string())?;
                return Ok(outcome_for_projection(&projection).unwrap_or(Outcome::Done));
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(POLL_INTERVAL) => {}
            interrupted = tokio::signal::ctrl_c() => {
                interrupted.map_err(|error| error.to_string())?;
                output.finish_text(&mut io::stdout().lock()).map_err(|error| error.to_string())?;
                if let Some(run) = projection.run.as_ref() {
                    let command = cancel_command(session_id, &new_id("command"), &run.run_id);
                    submit_checked(client, session_id, &command).await?;
                    eprintln!("{}", crate::language().format("cli.cancelRequested", &[run.run_id.to_string()]));
                }
                return Ok(Outcome::Interrupted);
            }
        }
    }
}

fn print_sessions(
    sessions: &[achbit_kernel_client::ConversationSessionSummary],
    current: Option<&str>,
) {
    let language = language();
    println!("{}", language.text("tui.sessionsTitle"));
    if sessions.is_empty() {
        println!("{}", language.text("tui.sessionsEmpty"));
    }
    for (index, session) in sessions.iter().enumerate() {
        println!(
            "{}",
            session_navigation::session_label(index + 1, session, current)
        );
    }
    println!("{}", language.text("tui.sessionsHint"));
}

async fn run_chat(
    client: &HttpKernelClient,
    session_id: Option<&str>,
    workspace: Option<&PathBuf>,
    initial_plugin_uris: &[String],
    initial_profile_id: Option<&str>,
    recipe: Option<&Value>,
    minimal: bool,
) -> Result<Outcome, String> {
    if !io::stdin().is_terminal() {
        return Err(crate::language().text("cli.chatTerminal").to_string());
    }
    let mut projection = open_session(
        client,
        session_id,
        workspace,
        initial_profile_id,
        recipe,
        minimal,
    )
    .await?;
    let mut plugin_catalog = client
        .conversation_plugin_catalog()
        .await
        .map_err(|error| error.to_string())?;
    let mut selected_plugins = if initial_plugin_uris.is_empty() {
        Vec::new()
    } else {
        plugin_binding_from_catalog(plugin_catalog.clone(), initial_plugin_uris)?.selections
    };
    println!("session: {}", projection.session_id);
    if projection.mode.as_deref() == Some("minimal") {
        println!("{}", language().format("cli.nextMode", &["minimal".into()]))
    }
    render_projection(&mut io::stdout().lock(), &projection).map_err(|error| error.to_string())?;
    println!("{}", crate::language().text("cli.navigationHelp"));
    println!("{}", crate::language().text("cli.chatHelp"));
    render_action_required_if_any(&mut io::stdout().lock(), &projection)
        .map_err(|error| error.to_string())?;
    render_pending_agent_decisions(client, &projection).await?;
    let rich = io::stdout().is_terminal();
    let mut editor = chat_editor::ChatEditor::default();
    editor.editor.draft.extra_plugins = std::mem::take(&mut selected_plugins);
    let (mut screen, mut keys, mut lines) = if rich {
        println!("{}", language().text("terminal.keys"));
        let (s, rx) = regular::Regular::enter().map_err(|e| e.to_string())?;
        (Some(s), Some(rx), None)
    } else {
        (None, None, Some(chat_input_lines()?))
    };
    let mut refresh = tokio::time::interval(POLL_INTERVAL);
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut output = CliRenderState::after(&projection);
    let mut rendered_revision = projection.revision;
    let mut rendered_agent_decisions = projection.pending_agent_decisions.clone();
    let mut session_list: Option<Vec<achbit_kernel_client::ConversationSessionSummary>> = None;
    let mut next_message_profile_id: Option<String> = initial_profile_id.map(str::to_owned);
    let mut prompt_needed = true;
    loop {
        if prompt_needed {
            if let Some(s) = screen.as_mut() {
                s.draw(
                    &editor.editor,
                    &editor.rows(&plugin_catalog),
                    &editor.notice,
                )
                .map_err(|e| e.to_string())?
            } else {
                print!("achbit> ");
                io::stdout().flush().map_err(|error| error.to_string())?;
            }
            prompt_needed = false;
        }
        let line = tokio::select! {
            line = async { lines.as_mut().unwrap().recv().await }, if !rich => line,
            event = async { keys.as_mut().unwrap().recv().await }, if rich => {
                match event.transpose().map_err(|e| e.to_string())? {
                    None => None,
                    Some(event) => match editor.key(event, client, &projection, &plugin_catalog).await {
                        chat_editor::Action::Redraw => { prompt_needed = true; continue; }
                        chat_editor::Action::Quit => return Ok(Outcome::Done),
                        chat_editor::Action::Submit(text) => {
                            screen.as_mut().unwrap().finish_tail().map_err(|e| e.to_string())?;
                            if !text.trim().is_empty() { println!("achbit> {text}"); }
                            Some(Ok(text))
                        }
                    },
                }
            },
            _ = refresh.tick() => {
                let updated = refresh_projection(client, &projection.session_id).await?;
                let mut live=Vec::new();let mut errors=Vec::new();
                output.render(&mut live, &updated).map_err(|error| error.to_string())?;
                if updated.revision != rendered_revision {
                    if updated.run.as_ref().is_some_and(|run| is_terminal_run_status(&run.status)) {
                        output.finish_run(&mut live, &updated).map_err(|error| error.to_string())?;
                        render_run_state(&mut live, &updated).map_err(|error| error.to_string())?;
                        render_terminal_error(&mut errors, &updated).map_err(|error| error.to_string())?;
                    } else {
                        output.render_action_required(&mut live, &updated).map_err(|error| error.to_string())?;
                    }
                }
                if let Some(screen) = screen.as_mut() {
                    if !live.is_empty() || !errors.is_empty() {
                        screen.output(&live).map_err(|e| e.to_string())?;
                        prompt_needed = true;
                    }
                    prompt_needed |= editor.tick().await;
                } else {
                    let mut out = io::stdout().lock();
                    out.write_all(&live).and_then(|_| out.flush()).map_err(|e| e.to_string())?;
                }
                if !errors.is_empty() {
                    if let Some(screen) = screen.as_mut() { screen.finish_tail().map_err(|e| e.to_string())?; }
                    io::stderr().write_all(&errors).map_err(|e| e.to_string())?;
                }
                if updated.pending_agent_decisions != rendered_agent_decisions {
                    if let Some(s)=screen.as_mut(){s.finish_tail().map_err(|e|e.to_string())?;prompt_needed=true;}
                    output.finish_text(&mut io::stdout().lock()).map_err(|error| error.to_string())?;
                    render_pending_agent_decisions(client, &updated).await?;
                    rendered_agent_decisions = updated.pending_agent_decisions.clone();
                }
                rendered_revision = updated.revision;
                projection = updated;
                continue;
            }
            interrupted = tokio::signal::ctrl_c() => {
                interrupted.map_err(|error| error.to_string())?;
                if let Some(run) = projection.run.as_ref().filter(|run| !is_terminal_run_status(&run.status)) {
                    submit_checked(client, &projection.session_id, &cancel_command(&projection.session_id, &new_id("command"), &run.run_id)).await?;
                }
                output.finish_text(&mut io::stdout().lock()).map_err(|error| error.to_string())?;
                return Ok(Outcome::Interrupted);
            }
        };
        let Some(line) = line else {
            return Ok(
                if projection
                    .pending_plan
                    .as_ref()
                    .is_some_and(|plan| !plan.is_model_reviewing(projection.run.as_ref()))
                    || projection.pending_interaction.is_some()
                    || projection
                        .pending_agent_decisions
                        .iter()
                        .flatten()
                        .next()
                        .is_some()
                    || projection.human_approvals().next().is_some()
                {
                    Outcome::ActionRequired
                } else {
                    Outcome::Done
                },
            );
        };
        let line = line.map_err(|error| error.to_string())?;
        prompt_needed = true;
        let input = line.trim();
        if input.is_empty() {
            continue;
        }
        // Only an unescaped registered command can claim this input.
        match if line.starts_with('/') { input } else { "" } {
            "/quit" | "/exit" => return Ok(Outcome::Done),
            "/help" => println!(
                "{}\n{}",
                language().text("cli.chatHelp"),
                language().text("terminal.keys")
            ),
            value if value == "/storage" || value.starts_with("/storage ") => {
                match storage::display(client, value, language()).await {
                    Ok(output) => println!("{output}"),
                    Err(error) => eprintln!("{error}"),
                }
            }
            "/decision" => {
                render_action_required_if_any(&mut io::stdout().lock(), &projection)
                    .map_err(|e| e.to_string())?;
                render_pending_agent_decisions(client, &projection).await?;
            }
            "/sessions" | "/resume" => {
                session_list = None;
                match client.conversation_catalog().await {
                    Ok(catalog) => {
                        let sessions = session_navigation::ordered_sessions(catalog);
                        print_sessions(&sessions, Some(&projection.session_id));
                        session_list = Some(sessions);
                    }
                    Err(error) => eprintln!("{error}"),
                }
            }
            value
                if value == "/new"
                    || value.starts_with("/resume ")
                    || value == "/branch"
                    || value.starts_with("/branch ") =>
            {
                let target = if let Some(argument) = value.strip_prefix("/branch") {
                    let mut id = argument.trim();
                    if id.is_empty() {
                        let Some(last) = projection.last_assistant_message(0) else {
                            eprintln!("{}", language().text("cli.branchUsage"));
                            continue;
                        };
                        id = &last.message_id;
                    }
                    match client.branch_conversation(&projection.session_id, id).await {
                        Ok(destination) => Some(destination.session_id),
                        Err(error) => {
                            eprintln!("{error}");
                            continue;
                        }
                    }
                } else if value == "/new" {
                    None
                } else {
                    match session_navigation::resolve_selector(
                        language(),
                        value.trim_start_matches("/resume ").trim(),
                        session_list.as_deref(),
                    ) {
                        Ok(id) => Some(id),
                        Err(error) => {
                            eprintln!("{error}");
                            continue;
                        }
                    }
                };
                if target.as_deref() == Some(projection.session_id.as_str()) {
                    continue;
                }
                match open_session(
                    client,
                    target.as_deref(),
                    if target.is_none() { workspace } else { None },
                    None,
                    if target.is_none() { recipe } else { None },
                    minimal && target.is_none(),
                )
                .await
                {
                    Ok(next) => {
                        output
                            .finish_text(&mut io::stdout().lock())
                            .map_err(|error| error.to_string())?;
                        if let Some(notice) =
                            session_navigation::background_notice(language(), Some(&projection))
                        {
                            println!("{notice}");
                        }
                        projection = next;
                        editor = chat_editor::ChatEditor::default();
                        next_message_profile_id = None;
                        output = CliRenderState::after(&projection);
                        rendered_revision = projection.revision;
                        rendered_agent_decisions = projection.pending_agent_decisions.clone();
                        println!("session: {}", projection.session_id);
                        render_projection(&mut io::stdout().lock(), &projection)
                            .map_err(|error| error.to_string())?;
                        render_pending_agent_decisions(client, &projection).await?;
                    }
                    Err(error) => eprintln!("{}: {error}", target.as_deref().unwrap_or("/new")),
                }
            }
            "/show" => render_projection(&mut io::stdout().lock(), &projection)
                .map_err(|error| error.to_string())?,
            "/cancel-plan" => {
                let plan = projection
                    .pending_plan
                    .as_ref()
                    .ok_or_else(|| crate::language().text("cli.noPlan").to_string())?;
                let command = plan_cancel_command(&projection.session_id, &new_id("command"), plan);
                submit_checked(client, &projection.session_id, &command).await?;
                projection = refresh_projection(client, &projection.session_id).await?;
            }
            "/cancel" => {
                if let Some(run) = projection
                    .run
                    .as_ref()
                    .filter(|run| achbit_kernel_client::can_cancel_run(&run.status))
                {
                    let command =
                        cancel_command(&projection.session_id, &new_id("command"), &run.run_id);
                    submit_checked(client, &projection.session_id, &command).await?;
                    projection = refresh_projection(client, &projection.session_id).await?;
                    render_run_state(&mut io::stdout().lock(), &projection)
                        .map_err(|error| error.to_string())?;
                }
            }
            "/model" | "/connections" => {
                model_services::connections(client).await?;
            }
            value if value.starts_with("/model ") => {
                let profile_id = value.trim_start_matches("/model ").trim();
                if profile_id.is_empty() {
                    println!("{}", crate::language().text("cli.modelUsage"));
                    continue;
                }
                next_message_profile_id = Some(profile_id.to_string());
                println!(
                    "{}",
                    crate::language().format("cli.nextModel", &[profile_id.to_string()])
                );
            }
            value if value.starts_with("/attach ") => {
                let path = value.trim_start_matches("/attach ").trim();
                if path.is_empty() {
                    println!("{}", crate::language().text("cli.chatAttachUsage"));
                    continue;
                }
                projection = client
                    .attach_conversation_directory_index(&projection.session_id, path)
                    .await
                    .map_err(|error| error.to_string())?;
                println!("{}", crate::language().text("cli.chatAttached"));
            }
            value if value.starts_with("/detach ") => {
                let workspace_id = value.trim_start_matches("/detach ").trim();
                if workspace_id.is_empty() {
                    println!("{}", crate::language().text("cli.chatDetachUsage"));
                    continue;
                }
                projection = client
                    .detach_conversation_directory_index(&projection.session_id, workspace_id)
                    .await
                    .map_err(|error| error.to_string())?;
                println!("{}", crate::language().text("cli.chatDetached"));
            }
            _ if input.starts_with('@')
                && editor.editor.draft.marks.is_empty()
                && (!rich
                    || input == "@"
                    || plugin_catalog.plugins.iter().any(|p| {
                        p.uri == input[1..].trim()
                            || p.display_name.eq_ignore_ascii_case(input[1..].trim())
                    })) =>
            {
                let query = input.trim_start_matches('@').trim();
                if query.is_empty() {
                    plugin_catalog = client
                        .conversation_plugin_catalog()
                        .await
                        .map_err(|error| error.to_string())?;
                    print_plugin_catalog(&plugin_catalog, &editor.editor.draft.extra_plugins, "");
                    editor.editor.reset_text();
                    continue;
                }
                let exact = plugin_catalog.plugins.iter().find(|plugin| {
                    plugin.uri == query || plugin.display_name.eq_ignore_ascii_case(query)
                });
                if let Some(plugin) = exact {
                    if let Some(error) = plugin_unavailable_reason(plugin) {
                        println!("{error}");
                        continue;
                    }
                    if editor
                        .editor
                        .draft
                        .plugins()
                        .any(|selection| selection.uri == plugin.uri)
                    {
                        println!(
                            "{}",
                            crate::language()
                                .format("cli.nextPlugin", &[plugin.display_name.to_string()])
                        );
                    } else {
                        editor
                            .editor
                            .draft
                            .extra_plugins
                            .push(PluginSelectionInput {
                                selection_id: new_id("plugin-selection"),
                                uri: plugin.uri.clone(),
                                label: plugin.display_name.clone(),
                            });
                        println!(
                            "{}",
                            crate::language()
                                .format("cli.pluginSelected", &[plugin.display_name.to_string()])
                        );
                    }
                } else {
                    print_plugin_catalog(
                        &plugin_catalog,
                        &editor.editor.draft.extra_plugins,
                        query,
                    );
                }
            }
            _ => {
                // Polling may still show a run that settled before this input arrived.
                let current = refresh_projection(client, &projection.session_id).await?;
                let text = line.trim_end_matches(['\r', '\n']);
                let check = conversation_input::check_reply_refresh(
                    language(),
                    &projection,
                    &current,
                    text,
                );
                projection = current;
                if let Err(error) = check {
                    eprintln!("{error}");
                    continue;
                }
                let consumes_plugins = conversation_input::consumes_plugin_selections(text);
                let selected_plugins: Vec<_> = editor.editor.draft.plugins().cloned().collect();
                let plugin_binding = if selected_plugins.is_empty() || !consumes_plugins {
                    None
                } else {
                    Some(PluginBinding {
                        selections: selected_plugins.clone(),
                    })
                };
                let child = match conversation_input::child_reply_projection(
                    language(),
                    client,
                    &projection,
                    text,
                )
                .await
                {
                    Ok(child) => child,
                    Err(error) => {
                        eprintln!("{error}");
                        continue;
                    }
                };
                let target = child.as_ref().unwrap_or(&projection);
                let mut command = match contextual_input_command(
                    target,
                    line.trim_end_matches(['\r', '\n']),
                    next_message_profile_id.as_deref(),
                    &[],
                    plugin_binding.as_ref(),
                ) {
                    Ok(command) => command,
                    Err(error) => {
                        eprintln!("{error}");
                        continue;
                    }
                };
                let task = matches!(
                    command["type"].as_str(),
                    Some("message.submit" | "context.focus")
                );
                if task && editor.editor.draft.files().next().is_some() {
                    if let Err(e) = terminal_mentions::attach(
                        client,
                        target,
                        &editor.editor.draft,
                        &mut command,
                    )
                    .await
                    {
                        eprintln!("{e}");
                        continue;
                    }
                }
                if let Err(error) = submit_checked(client, &target.session_id, &command).await {
                    eprintln!("{error}");
                    continue;
                }
                if task {
                    if rich {
                        editor.editor.remember(editor.editor.draft.clone())
                    }
                    editor.editor.draft.extra_plugins.clear();
                }
                if let Some(notice) = saved_mode_notice(&command) {
                    println!("{notice}");
                }
                projection = refresh_projection(client, &projection.session_id).await?;
            }
        }
        if rich {
            editor.editor.reset_text();
        }
    }
}

fn chat_input_lines() -> Result<tokio::sync::mpsc::Receiver<io::Result<String>>, String> {
    let (sender, receiver) = tokio::sync::mpsc::channel(16);
    // The chat process owns this blocking reader; process exit releases stdin.
    std::thread::Builder::new()
        .name("chat-stdin".into())
        .spawn(move || loop {
            let mut line = String::new();
            match io::stdin().read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if sender.blocking_send(Ok(line)).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = sender.blocking_send(Err(error));
                    break;
                }
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(receiver)
}

fn plugin_unavailable_reason(plugin: &PluginCatalogItem) -> Option<String> {
    if plugin.available && plugin.enabled {
        return None;
    }
    Some(match &plugin.error {
        Some(error) => format!(
            "{}：{} ({})",
            plugin.display_name, error.message, error.code
        ),
        None => {
            crate::language().format("cli.pluginUnavailable", &[plugin.display_name.to_string()])
        }
    })
}

fn print_plugin_catalog(
    catalog: &PluginCatalogProjection,
    selected: &[PluginSelectionInput],
    query: &str,
) {
    let query = query.to_lowercase();
    let matches = catalog.plugins.iter().filter(|plugin| {
        (query.is_empty() && plugin.discovery == "default")
            || (!query.is_empty()
                && (plugin.display_name.to_lowercase().contains(&query)
                    || plugin.uri.to_lowercase().contains(&query)
                    || plugin.short_description.to_lowercase().contains(&query)))
    });
    let mut found = false;
    for plugin in matches {
        found = true;
        let marker = if selected.iter().any(|selection| selection.uri == plugin.uri) {
            "*"
        } else {
            " "
        };
        println!(
            "{marker} {}\n    {}\n    {}",
            plugin.display_name, plugin.uri, plugin.short_description
        );
        if let Some(error) = plugin_unavailable_reason(plugin) {
            println!("    {error}");
        }
    }
    if !found {
        println!("{}", crate::language().text("cli.noPluginMatch"));
    } else {
        println!("{}", crate::language().text("cli.pluginHint"));
    }
}

async fn refresh_projection(
    client: &HttpKernelClient,
    session_id: &str,
) -> Result<SessionProjection, String> {
    client
        .conversation_projection(session_id)
        .await
        .map_err(|error| error.to_string())
}

/// Management contains identities only. Read the selected child decision from its own Session.
async fn render_pending_agent_decisions(
    client: &HttpKernelClient,
    parent: &SessionProjection,
) -> Result<bool, String> {
    let mut waiting = false;
    for decision in parent.pending_decision_children() {
        let child = refresh_projection(client, &decision.agent_session_id).await?;
        if !conversation_input::child_decisions_match(parent, decision, &child, false)
            || (child.human_approvals().next().is_none()
                && child.pending_plan.is_none()
                && child.pending_interaction.is_none())
        {
            continue;
        }
        waiting = true;
        let mut stdout = io::stdout().lock();
        writeln!(
            stdout,
            "{}",
            crate::language().format(
                "cli.childWaiting",
                &[
                    decision.display_name.to_string(),
                    child.session_id.to_string()
                ]
            )
        )
        .map_err(|error| error.to_string())?;
        CliRenderState::default()
            .render_human_decisions(&mut stdout, &child)
            .map_err(|error| error.to_string())?;
        let mut approvals = child.human_approvals();
        let reply = match (approvals.next(), approvals.next()) {
            (Some(item), None) => {
                crate::language().format("cli.selectedApproval", &[item.approval_id.to_string()])
            }
            (Some(_), Some(_)) => crate::language().text("cli.chooseApproval").into(),
            _ => crate::language().text("cli.answerHint").into(),
        };
        writeln!(
            stdout,
            "{}",
            crate::language().format(
                "cli.replyChild",
                &[child.session_id.to_string(), reply.to_string()]
            )
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(waiting)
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

fn outcome_for_projection(projection: &SessionProjection) -> Option<Outcome> {
    if projection.human_approvals().next().is_some()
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

fn new_id(kind: &str) -> String {
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("{kind}:{}:{clock:x}:{sequence:x}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation_input::fixtures::{pending_decisions, waiting_projection};

    #[test]
    fn branch_requires_session_and_reply_and_never_rebinds() {
        let parse = |args: &[&str]| Args::parse(args.iter().map(|s| s.to_string()).collect());
        assert_eq!(
            parse(&["branch", "--session", "session:a", "message:1"])
                .unwrap()
                .command,
            Command::Branch {
                message_id: "message:1".into()
            }
        );
        assert!(parse(&["branch", "message:1"]).is_err());
        assert!(parse(&["branch", "--session", "session:a"]).is_err());
        assert!(parse(&[
            "branch",
            "-C",
            "/tmp",
            "--session",
            "session:a",
            "message:1"
        ])
        .is_err());
    }

    #[test]
    fn session_commands_parse_without_rebinding_existing_workspaces() {
        let parse =
            |args: &[&str]| Args::parse(args.iter().map(|value| value.to_string()).collect());
        assert_eq!(parse(&["sessions"]).unwrap().command, Command::Sessions);
        let new = parse(&["new", "-C", "/project"]).unwrap();
        assert_eq!(new.command, Command::Chat);
        assert!(new.session_id.is_none());
        assert_eq!(
            parse(&["resume", "session:known"])
                .unwrap()
                .session_id
                .as_deref(),
            Some("session:known")
        );
        for args in [
            &["resume", "1"][..],
            &["resume", "session:x", "-C", "/other"],
            &["new", "--session", "session:x"],
            &["sessions", "--session", "session:x"],
        ] {
            assert!(parse(args).is_err());
        }
    }

    #[tokio::test]
    async fn long_focus_upload_preserves_the_task_and_existing_references() {
        use achbit_kernel_client::KernelClientConfig;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = HttpKernelClient::new(
            KernelClientConfig::new(format!("http://{}", listener.local_addr().unwrap()))
                .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
        )
        .unwrap();
        let task = "完整保留中文任务🙂\n".repeat(2000);
        assert!(task.len() > 32 * 1024);
        let existing = json!({
            "referenceId":"reference:existing", "workspaceId":"workspace:existing",
            "logicalPath":"notes.txt", "displayName":"notes.txt", "kind":"file",
            "mediaType":"text/plain", "byteLength":12,
        });
        let uploaded = json!({
            "referenceId":"reference:uploaded", "workspaceId":"workspace:uploaded",
            "logicalPath":"user-input.txt", "displayName":"完整任务", "kind":"file",
            "mediaType":"text/plain", "byteLength":task.len(), "source":"pastedText",
        });
        let mut command = achbit_kernel_client::focus_command(
            "session:focus",
            "command:focus",
            &task,
            None,
            &[],
            &[],
        );
        command["filesystemReferences"] = json!([existing.clone()]);
        let server = async {
            for operation in ["input-resources/command:focus", "commands"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buffer = [0_u8; 4096];
                let (start, length) = loop {
                    let count = socket.read(&mut buffer).await.unwrap();
                    assert_ne!(count, 0);
                    request.extend_from_slice(&buffer[..count]);
                    if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]);
                        assert!(headers.starts_with(&format!(
                            "POST /api/conversation/sessions/session:focus/{operation} HTTP/1.1"
                        )));
                        let length: usize = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse().unwrap())
                            })
                            .unwrap();
                        break (end + 4, length);
                    }
                };
                while request.len() < start + length {
                    let count = socket.read(&mut buffer).await.unwrap();
                    assert_ne!(count, 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                let body = &request[start..start + length];
                let response = if operation != "commands" {
                    assert_eq!(body, task.as_bytes(), "upload keeps the complete original task");
                    json!({"ok":true, "data":{"text":"", "reference":uploaded}})
                } else {
                    let submitted: Value = serde_json::from_slice(body).unwrap();
                    assert_eq!(submitted["type"], "context.focus");
                    assert_eq!(submitted["commandId"], "command:focus");
                    assert_eq!(submitted["sessionId"], "session:focus");
                    assert_eq!(submitted["filesystemReferences"], json!([existing, uploaded]));
                    let accepted = submitted["task"].as_str().is_some_and(|task| !task.trim().is_empty());
                    json!({"ok":true, "data":{
                        "schemaVersion":"achbit.command-reply.v3", "commandId":"command:focus",
                        "sessionId":"session:focus", "revision":1,
                        "status":if accepted { "accepted" } else { "rejected" },
                        "error":if accepted { Value::Null } else {
                            json!({"code":"conversation_command_invalid", "message":"Focus task must not be empty."})
                        },
                    }})
                }.to_string();
                socket.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len(),
                ).as_bytes()).await.unwrap();
            }
        };
        let (_, reply) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                server,
                client.submit_conversation_command("session:focus", &command)
            )
        })
        .await
        .expect("owned upload and command exchange finishes");
        let reply = reply.unwrap();
        assert_eq!(reply.status, "accepted");
        assert!(reply.error.is_none());
    }

    #[test]
    fn pending_plain_input_queues_while_explicit_reply_keeps_decision_semantics() {
        for (field, decision, command_type, response_field, expected) in pending_decisions() {
            let projection = waiting_projection(field, decision);
            let ordinary =
                contextual_input_command(&projection, "1", Some("profile:next"), &[], None)
                    .unwrap();
            assert_eq!(ordinary["type"], "message.submit");
            assert_eq!(ordinary["runId"], "run:test");
            assert_eq!(ordinary["text"], "1");
            assert!(ordinary.get("profileId").is_none());
            let reply = contextual_input_command(&projection, "/reply 1", None, &[], None).unwrap();
            assert_eq!(reply["type"], command_type);
            assert_eq!(reply[response_field], expected);
            if field == "pendingPlan" {
                let revision =
                    contextual_input_command(&projection, "/reply clarify scope", None, &[], None)
                        .unwrap();
                assert_eq!(
                    revision["response"],
                    json!({"kind":"requestRevision","text":"clarify scope"})
                );
            }
        }
    }

    #[test]
    fn unavailable_plugin_selection_preserves_the_catalog_error() {
        let catalog: PluginCatalogProjection = serde_json::from_value(json!({"revision":"catalog:test", "plugins":[{
            "source":"mounted","category":"functional","contributionKind":"mcp","discovery":"default",
            "uri":"plugin://broken@mcp", "displayName":"Broken", "shortDescription":"Broken entry", "activationMediaTypes":[],
            "enabled":false,"available":false,"error":{"code":"plugin_manifest_invalid","message":"manifest parse failed"}
        }]})).unwrap();
        let error = plugin_binding_from_catalog(catalog, &["plugin://broken@mcp".into()])
            .err()
            .unwrap();
        assert!(error.contains("plugin_manifest_invalid"));
        assert!(error.contains("manifest parse failed"));
    }

    #[test]
    fn explicit_host_commands_parse_without_starting_a_conversation() {
        assert_eq!(
            Args::parse(vec!["start-host".into()]).unwrap().command,
            Command::StartHost
        );
        assert_eq!(
            Args::parse(vec!["stop-host".into()]).unwrap().command,
            Command::StopHost
        );
    }

    #[test]
    fn ask_parser_keeps_explicit_workspace_and_message() {
        let args = Args::parse(vec![
            "ask".into(),
            "-C".into(),
            "/tmp/project".into(),
            "解释".into(),
            "代码".into(),
        ])
        .expect("ask parses");
        assert_eq!(args.workspace, Some(PathBuf::from("/tmp/project")));
        assert_eq!(args.command, Command::Ask("解释 代码".to_string()));
    }

    #[test]
    fn ask_parser_keeps_repeatable_filesystem_references() {
        let args = Args::parse(vec![
            "ask".into(),
            "--file".into(),
            "/tmp/report.pdf".into(),
            "--file".into(),
            "/tmp/notes.txt".into(),
            "--directory".into(),
            "/tmp/project".into(),
            "检查引用".into(),
        ])
        .expect("ask references parse");
        assert_eq!(args.files, ["/tmp/report.pdf", "/tmp/notes.txt"]);
        assert_eq!(args.directories, ["/tmp/project"]);
        assert_eq!(args.command, Command::Ask("检查引用".to_string()));
    }

    #[test]
    fn minimal_startup_is_explicit_and_never_rebinds_an_existing_session() {
        assert!(Args::parse(vec!["--minimal".into(), "ask".into(), "explain".into()]).is_ok());
        assert!(Args::parse(vec![
            "--minimal".into(),
            "--session".into(),
            "session:test".into()
        ])
        .is_err());
        assert!(Args::parse(vec![
            "--minimal".into(),
            "read".into(),
            "--session".into(),
            "session:test".into()
        ])
        .is_err());
    }

    #[test]
    fn no_workspace_is_implicit() {
        let args = Args::parse(vec!["ask".into(), "解释".into()]).expect("ask parses");
        assert_eq!(args.workspace, None);
    }

    #[test]
    fn existing_session_rejects_workspace_rebinding() {
        assert!(Args::parse(vec![
            "ask".into(),
            "--session".into(),
            "s".into(),
            "-C".into(),
            "/tmp/project".into(),
            "继续".into(),
        ])
        .is_err());
    }

    #[test]
    fn direct_tool_commands_are_not_exposed() {
        assert!(Args::parse(vec!["tools".into(), "run".into(), "fs.write".into()]).is_err());
    }

    #[test]
    fn open_resource_parser_keeps_workspace_identity_and_logical_path() {
        let args = Args::parse(vec![
            "open-resource".into(),
            "--session".into(),
            "session:test".into(),
            "workspace:test".into(),
            "docs/设计 说明.md".into(),
        ])
        .expect("open-resource parses");
        assert_eq!(args.session_id.as_deref(), Some("session:test"));
        assert_eq!(
            args.command,
            Command::OpenResource {
                workspace_id: "workspace:test".to_string(),
                logical_path: "docs/设计 说明.md".to_string(),
                start_byte: None,
            }
        );
    }

    #[test]
    fn failed_indeterminate_and_cancelled_are_distinct_nonzero_cli_outcomes() {
        assert_eq!(outcome_for_status("failed"), Some(Outcome::Failed));
        assert_eq!(outcome_for_status("releaseFailed"), Some(Outcome::Failed));
        assert_eq!(
            outcome_for_status("indeterminate"),
            Some(Outcome::Indeterminate)
        );
        assert_eq!(outcome_for_status("cancelled"), Some(Outcome::Cancelled));
        assert_ne!(EXIT_RUN_FAILED, 0);
        assert_ne!(EXIT_RUN_INDETERMINATE, 0);
        assert_ne!(EXIT_RUN_CANCELLED, 0);
        assert_ne!(EXIT_RUN_FAILED, EXIT_RUN_INDETERMINATE);
        assert_ne!(EXIT_RUN_FAILED, EXIT_RUN_CANCELLED);
        assert_ne!(EXIT_RUN_INDETERMINATE, EXIT_RUN_CANCELLED);
    }
}
