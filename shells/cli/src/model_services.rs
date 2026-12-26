use super::*;
use achbit_kernel_client::CollaborationSetting;
use achbit_kernel_client::{ModelConnection, ModelProfile};

pub(super) fn device_login(method: Option<&str>, ssh: bool) -> Result<bool, String> {
    match method {
        Some("device") => Ok(true),
        Some("browser") => Ok(false),
        None => Ok(ssh),
        _ => Err(language().text("cli.loginMethod").into()),
    }
}

#[cfg(target_os = "linux")]
use achbit_host_connection::credential_mode::CredentialMode;

#[cfg(target_os = "linux")]
fn storage_directory(host_data_dir: Option<&PathBuf>) -> Result<PathBuf, String> {
    match host_data_dir {
        Some(dir) => Ok(dir.clone()),
        None => achbit_host_connection::UserDirectories::resolve()
            .map(|dirs| dirs.data_dir)
            .map_err(|e| e.to_string()),
    }
}

#[cfg(target_os = "linux")]
pub(super) async fn verify_credential_write(
    client: &HttpKernelClient,
    args: &Args,
) -> Result<(), String> {
    if !matches!(
        args.command,
        Command::AuthLogin { .. }
            | Command::Configure(ConfigCommand::ConnectionSet {
                key_file: Some(_),
                ..
            })
    ) {
        return Ok(());
    }
    // An explicit API target owns its own preferences. A selected directory
    // takes precedence over an inherited endpoint in KernelBootstrap.
    if args.host_data_dir.is_none()
        && (args.api.is_some()
            || std::env::var_os("ACHBIT_API_URL").is_some()
            || std::env::var_os("ACHBIT_PORT").is_some())
    {
        return Ok(());
    }
    let dir = storage_directory(args.host_data_dir.as_ref())?;
    if matches!(
        CredentialMode::read(&dir).map_err(|e| e.to_string())?,
        CredentialMode::File | CredentialMode::Ephemeral
    ) {
        verified_storage(client, &dir, None).await?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) async fn storage(
    client: &HttpKernelClient,
    host_data_dir: Option<PathBuf>,
    mode: Option<CredentialMode>,
) -> Result<Outcome, String> {
    let dir = storage_directory(host_data_dir.as_ref())?;
    let selected = verified_storage(client, &dir, mode).await?;
    println!(
        "{}",
        language().format("cli.authStorage", &[selected.name().into()])
    );
    Ok(Outcome::Done)
}

#[cfg(target_os = "linux")]
async fn verified_storage(
    client: &HttpKernelClient,
    dir: &std::path::Path,
    mode: Option<CredentialMode>,
) -> Result<CredentialMode, String> {
    // A forwarded endpoint must not select a writable path on the CLI machine.
    let connection = achbit_host_connection::LocalHostConnection::discover(dir)
        .map_err(|e| e.to_string())?
        .filter(|local| local.identity.address == client.base_url())
        .ok_or_else(|| language().text("cli.authStorageHost").to_owned())?;
    let check = |instance: &Value| {
        if instance["directories"]["dataDir"]
            .as_str()
            .map(std::path::Path::new)
            != Some(dir)
            || instance["hostInstanceId"] != connection.identity.instance_id
            || instance["hostPid"] != connection.identity.pid
        {
            return Err(language().text("cli.authStorageHost").to_owned());
        }
        if instance["credentialStorageSelectable"] != true {
            return Err(language().text("cli.authStorageUnsupported").to_owned());
        }
        Ok(())
    };
    let mut instance = client.host_instance().await.map_err(|e| e.to_string())?;
    check(&instance)?;
    if let Some(mode) = mode {
        mode.save(dir).map_err(|e| e.to_string())?;
        instance = client.host_instance().await.map_err(|e| e.to_string())?;
        check(&instance)?;
    }
    let selected = CredentialMode::read(dir).map_err(|e| e.to_string())?;
    if mode.is_some_and(|requested| requested != selected)
        || !storage_matches(selected, &instance["credentialStorage"])
    {
        return Err(language().text("cli.authStorageMismatch").into());
    }
    Ok(selected)
}

#[cfg(target_os = "linux")]
fn storage_matches(mode: CredentialMode, active: &Value) -> bool {
    active
        == match mode {
            CredentialMode::Auto | CredentialMode::Keyring => "systemKeyring",
            CredentialMode::File => "encryptedFile",
            CredentialMode::Ephemeral => "ephemeral",
        }
}

pub async fn connections(client: &HttpKernelClient) -> Result<Outcome, String> {
    let catalog = client
        .model_connections()
        .await
        .map_err(|e| e.to_string())?;
    let profiles = client.model_profiles().await.map_err(|e| e.to_string())?;
    for c in catalog.connections {
        println!(
            "{}  {}  {}  {}",
            c.connection.id, c.connection.name, c.connection.billing_mode, c.auth_status
        );
        for p in profiles
            .profiles
            .iter()
            .filter(|p| p.connection_id == c.connection.id)
        {
            println!(
                "  {}  {}  {}{}",
                p.id,
                p.parameters.name,
                p.parameters.model,
                if p.parameters.enabled {
                    ""
                } else {
                    " [disabled]"
                }
            );
        }
    }
    Ok(Outcome::Done)
}

pub async fn login(
    client: &HttpKernelClient,
    selector: &str,
    device_code: bool,
) -> Result<Outcome, String> {
    let catalog = client
        .model_connections()
        .await
        .map_err(|e| e.to_string())?;
    let connection_id = if let Some(c) = catalog
        .connections
        .iter()
        .find(|c| c.connection.id == selector)
    {
        if c.connection.credential_kind != "oauth" {
            return Err(crate::language().text("cli.loginOauth").into());
        }
        c.connection.id.clone()
    } else if let Some(id) = pending_login(&catalog.connections, selector) {
        // Retry a first sign-in after a failed store check without adding a second model.
        println!("{}", language().format("cli.connection", &[id.to_owned()]));
        id.to_owned()
    } else {
        let adapter = catalog
            .adapters
            .iter()
            .find(|a| {
                a.id == selector
                    && a.auth_methods
                        .iter()
                        .any(|m| m == "browser" || m == "deviceCode")
            })
            .ok_or(crate::language().text("cli.loginTarget"))?;
        let connection = ModelConnection {
            id: new_id("connection"),
            name: adapter.name.clone(),
            adapter_id: adapter.id.clone(),
            billing_mode: "subscription".into(),
            base_url: adapter.default_base_url.clone(),
            credential_kind: "oauth".into(),
            credential_ref: None,
        };
        let profile = adapter.models.first().map(|m| ModelProfile {
            id: new_id("model"),
            connection_id: connection.id.clone(),
            parameters: m.clone(),
        });
        client
            .create_model_connection(&connection, profile.as_ref())
            .await
            .map_err(|e| e.to_string())?;
        println!(
            "{}",
            crate::language().format("cli.connection", &[connection.id.to_string()])
        );
        if let Some(profile) = profile {
            println!(
                "{}",
                crate::language().format("cli.model", &[profile.id.to_string()])
            );
        }
        connection.id
    };
    let flow = client
        .start_model_auth(&connection_id, device_code)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(url) = &flow.verification_url {
        println!(
            "{}",
            crate::language().format("cli.openBrowser", &[url.to_string()])
        );
    }
    if let Some(code) = &flow.user_code {
        println!(
            "{}",
            crate::language().format("cli.deviceCode", &[code.to_string()])
        );
    }
    println!("{}", crate::language().text("cli.waitingAuth"));
    let operation = async {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let current = client
                .model_auth_status(&flow.id)
                .await
                .map_err(|e| e.to_string())?;
            match current.status.as_str() {
                "complete" => {
                    println!(
                        "{}",
                        crate::language().format("cli.loggedIn", &[connection_id.to_string()])
                    );
                    return Ok(Outcome::Done);
                }
                "failed" => {
                    return Err(current
                        .error
                        .unwrap_or_else(|| crate::language().text("cli.loginFailed").into()))
                }
                "cancelled" => return Ok(Outcome::Cancelled),
                "pending" => {}
                _ => return Err(crate::language().text("cli.authState").into()),
            }
        }
    };
    let result = tokio::select! { result = operation => result, _ = tokio::signal::ctrl_c() => Ok(Outcome::Interrupted) };
    if !matches!(result, Ok(Outcome::Done)) {
        client
            .cancel_model_auth(&flow.id)
            .await
            .map_err(|e| e.to_string())?;
    }
    result
}

fn pending_login<'a>(
    connections: &'a [achbit_kernel_client::ConnectionSummary],
    adapter: &str,
) -> Option<&'a str> {
    let mut pending = connections.iter().filter(|c| {
        c.connection.adapter_id == adapter
            && c.connection.credential_kind == "oauth"
            && c.connection.credential_ref.is_none()
            && c.auth_status == "needsLogin"
    });
    let connection = pending.next()?;
    pending
        .next()
        .is_none()
        .then_some(connection.connection.id.as_str())
}

pub async fn usage(
    client: &HttpKernelClient,
    id: Option<&str>,
    days: u64,
    session_id: Option<&str>,
) -> Result<Outcome, String> {
    // CLI's explicit UTC calendar range; GUI supplies its local IANA timezone.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis() as u64;
    let to = (now / 86_400_000 + 1) * 86_400_000;
    let result = client
        .model_usage(&json!({"from":to-days*86_400_000,"to":to,"timeZone":"UTC",
        "granularity":if days==1 {"hour"} else {"day"},"connectionId":id,"sessionId":session_id}))
        .await
        .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
    );
    Ok(Outcome::Done)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigCommand {
    Plugins(crate::plugins::PluginCommand),
    Collaboration {
        operation: CollaborationSetting,
        input: Option<String>,
    },
    Executors,
    RegisterExecutor {
        input: String,
    },
    VerifyExecutor(String),
    Instance,
    Services,
    Connections,
    ConnectionSet {
        input: String,
        key_file: Option<String>,
    },
    ConnectionRemove(String),
    Profiles,
    ProfileSet {
        input: String,
    },
    ProfileRemove(String),
    Default(String),
    Probe(String),
}

impl ConfigCommand {
    pub fn parse(
        args: &[String],
        input: Option<String>,
        key_file: Option<String>,
    ) -> Result<Option<Self>, String> {
        let words: Vec<_> = args.iter().map(String::as_str).collect();
        let command = match words.as_slice() {
            ["plugins", rest @ ..] => {
                Some(Self::Plugins(crate::plugins::PluginCommand::parse(rest)?))
            }
            ["instance"] => Some(Self::Instance),
            ["templates" | "collaboration" | "direct", ..] => {
                use CollaborationSetting::*;
                let usage = if words[0] == "direct" {
                    "cli.directUsage"
                } else {
                    "cli.collaborationUsage"
                };
                let operation = match words.as_slice() {
                    ["direct", "create"] => DirectCreate,
                    ["direct", "send"] => DirectSend,
                    ["direct", "read"] => DirectRead,
                    ["direct", "stop"] => DirectStop,
                    ["templates", "list"] => ListTemplates,
                    ["templates", "save"] => SaveTemplate,
                    ["templates", "delete"] => DeleteTemplate,
                    ["templates", "apply"] => ApplyTemplate,
                    ["collaboration", "show"] => ShowTeam,
                    ["collaboration", "resolve"] => ResolveMember,
                    ["collaboration", "dispatch"] => Dispatch,
                    ["collaboration", "bus"] => QueryBus,
                    ["collaboration", "set-customization"] => SetCustomization,
                    ["collaboration", "set-reviewer"] => SetReviewer,
                    ["collaboration", "set-classic"] => SetClassic,
                    _ => return Err(crate::language().text(usage).into()),
                };
                if (operation == ListTemplates) == input.is_some() {
                    return Err(crate::language().text(usage).into());
                }
                Some(Self::Collaboration {
                    operation,
                    input: input.clone(),
                })
            }
            ["executors", "list"] => Some(Self::Executors),
            ["executors", "register"] => Some(Self::RegisterExecutor {
                input: input
                    .clone()
                    .ok_or(crate::language().text("cli.executorUsage"))?,
            }),
            ["executors", "verify", id] if !id.trim().is_empty() => {
                Some(Self::VerifyExecutor((*id).into()))
            }
            ["executors", ..] => return Err(crate::language().text("cli.executorUsage").into()),
            ["services"] => Some(Self::Services),
            ["connections", "list"] => Some(Self::Connections),
            ["connections", "set"] => Some(Self::ConnectionSet {
                input: input
                    .clone()
                    .ok_or(crate::language().text("cli.connectionInput"))?,
                key_file: key_file.clone(),
            }),
            ["connections", "remove", id] => Some(Self::ConnectionRemove((*id).into())),
            ["models", "list"] => Some(Self::Profiles),
            ["models", "set"] => Some(Self::ProfileSet {
                input: input
                    .clone()
                    .ok_or(crate::language().text("cli.modelInput"))?,
            }),
            ["models", "remove", id] => Some(Self::ProfileRemove((*id).into())),
            ["models", "default", id] => Some(Self::Default((*id).into())),
            ["models", "probe", id] => Some(Self::Probe((*id).into())),
            _ => None,
        };
        if input.is_some()
            && !matches!(
                command,
                Some(
                    Self::ConnectionSet { .. }
                        | Self::ProfileSet { .. }
                        | Self::RegisterExecutor { .. }
                        | Self::Collaboration { .. }
                )
            )
        {
            return Err(crate::language().text("cli.inputOption").into());
        }
        if key_file.is_some() && !matches!(command, Some(Self::ConnectionSet { .. })) {
            return Err(crate::language().text("cli.apiKeyOption").into());
        }
        if input.as_deref() == Some("-") && key_file.as_deref() == Some("-") {
            return Err(crate::language().text("cli.stdinConflict").into());
        }
        Ok(command)
    }
}

fn read_config_input(path: &str) -> Result<String, String> {
    if path == "-" {
        use std::io::Read;
        if io::stdin().is_terminal() {
            return Err(crate::language().text("cli.pipeInput").into());
        }
        let mut text = String::new();
        io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        Ok(text)
    } else {
        std::fs::read_to_string(path).map_err(|e| {
            crate::language().format("cli.readInput", &[path.to_string(), e.to_string()])
        })
    }
}

fn read_config_json(path: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(&read_config_input(path)?)
        .map_err(|e| crate::language().format("cli.invalidConfigJson", &[e.to_string()]))?;
    if !value.is_object() {
        return Err(crate::language().text("cli.configObject").into());
    }
    Ok(value)
}

pub async fn configure(
    client: &HttpKernelClient,
    command: ConfigCommand,
) -> Result<Outcome, String> {
    if let ConfigCommand::Plugins(command) = command {
        return crate::plugins::run(client, command).await;
    }
    let probe = matches!(command, ConfigCommand::Probe(_));
    let edit = matches!(
        command,
        ConfigCommand::ConnectionSet { .. }
            | ConfigCommand::ConnectionRemove(_)
            | ConfigCommand::ProfileSet { .. }
            | ConfigCommand::ProfileRemove(_)
            | ConfigCommand::Default(_)
    );
    let result = match command {
        ConfigCommand::Plugins(_) => unreachable!("handled above"),
        ConfigCommand::Collaboration { operation, input } => {
            let input = input
                .as_deref()
                .map(read_config_json)
                .transpose()?
                .unwrap_or_else(|| json!({}));
            client.collaboration_setting(operation, input).await
        }
        ConfigCommand::Executors => client.executors().await.map(|inventory| json!(inventory)),
        ConfigCommand::RegisterExecutor { input } => {
            let edit = serde_json::from_value::<achbit_kernel_client::ExecutorEdit>(
                read_config_json(&input)?,
            )
            .map_err(|_| crate::language().text("cli.executorInput"))?;
            client
                .register_executor(edit)
                .await
                .map(|entry| json!(entry))
        }
        ConfigCommand::VerifyExecutor(id) => client
            .verify_executor(&id)
            .await
            .map(|receipt| json!(receipt)),
        ConfigCommand::Instance => client.host_instance().await.map(|mut value| {
            value["apiUrl"] = json!(client.base_url());
            value
        }),
        ConfigCommand::Services => client.plugin_services().await,
        ConfigCommand::Connections => client.model_connections_document().await,
        ConfigCommand::Profiles => client.model_profiles_document().await,
        ConfigCommand::ConnectionSet { input, key_file } => {
            let mut body = read_config_json(&input)?;
            if body.get("apiKey").is_some() {
                return Err(crate::language().text("cli.keyOption").into());
            }
            if let Some(path) = key_file {
                let key = read_config_input(&path)?;
                let key = key.trim();
                if key.is_empty() {
                    return Err(crate::language().text("cli.emptyKey").into());
                }
                body["apiKey"] = json!(key);
            }
            client.update_model_connection(&body).await
        }
        ConfigCommand::ConnectionRemove(id) => {
            client
                .update_model_connection(&json!({"removeConnectionId":id}))
                .await
        }
        ConfigCommand::ProfileSet { input } => {
            client
                .update_model_profile(&json!({"profile":read_config_json(&input)?}))
                .await
        }
        ConfigCommand::ProfileRemove(id) => {
            client
                .update_model_profile(&json!({"removeProfileId":id}))
                .await
        }
        ConfigCommand::Default(id) => {
            client
                .update_model_profile(&json!({"defaultProfileId":id}))
                .await
        }
        ConfigCommand::Probe(id) => client.probe_model_profile(&id).await,
    }
    .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
    );
    if edit {
        eprintln!("{}", crate::language().text("cli.configSaved"));
    }
    Ok(if probe && result["ok"] != true {
        Outcome::Failed
    } else {
        Outcome::Done
    })
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn ssh_prefers_device_auth_and_respects_explicit_methods() {
        assert!(device_login(None, true).unwrap());
        assert!(!device_login(None, false).unwrap());
        assert!(!device_login(Some("browser"), true).unwrap());
        assert!(device_login(Some("device"), false).unwrap());
        assert!(device_login(Some("invalid"), true).is_err());
    }

    #[test]
    fn retry_only_reuses_a_single_unbound_subscription() {
        let mut c: achbit_kernel_client::ConnectionSummary = serde_json::from_value(json!({
            "id":"one", "name":"fixture", "adapterId":"openai-codex", "billingMode":"subscription",
            "baseUrl":"https://chatgpt.com/backend-api/codex", "credentialKind":"oauth",
            "authStatus":"needsLogin"
        }))
        .unwrap();
        let target = "openai-codex";
        assert_eq!(pending_login(std::slice::from_ref(&c), target), Some("one"));
        assert_eq!(pending_login(&[c.clone(), c.clone()], target), None);
        c.connection.credential_ref = Some("local-secret:one".into());
        assert_eq!(pending_login(&[c], target), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn storage_selection_rejects_unknown_modes_and_remote_endpoints() {
        use achbit_host_connection::credential_mode::CredentialMode;
        let parse =
            |words: &str| Args::parse(words.split_ascii_whitespace().map(String::from).collect());
        assert_eq!(
            parse("auth storage").unwrap().command,
            Command::AuthStorage(None)
        );
        assert_eq!(
            parse("auth storage ephemeral").unwrap().command,
            Command::AuthStorage(Some(CredentialMode::Ephemeral))
        );
        for words in [
            "auth storage invalid",
            "auth storage file keyring",
            "--api http://localhost auth storage file",
            "auth storage --api-key-file -",
        ] {
            assert!(parse(words).is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn credential_preference_must_match_the_live_backend() {
        use achbit_host_connection::credential_mode::CredentialMode::*;
        for (mode, backend) in [
            (Auto, "systemKeyring"),
            (Keyring, "systemKeyring"),
            (File, "encryptedFile"),
            (Ephemeral, "ephemeral"),
        ] {
            assert!(storage_matches(mode, &json!(backend)));
            assert!(!storage_matches(mode, &json!("unavailable")));
            assert!(!storage_matches(mode, &Value::Null));
        }
        assert!(!storage_matches(Ephemeral, &json!("systemKeyring")));
        assert!(!storage_matches(File, &json!("ephemeral")));
    }

    #[test]
    fn direct_chat_commands_take_only_explicit_json_input_on_the_selected_host() {
        let parse = |words: &[&str]| Args::parse(words.iter().map(|s| (*s).into()).collect());
        let mut operations = Vec::new();
        for (verb, path, expected) in [
            ("create", "-", CollaborationSetting::DirectCreate),
            ("send", "message.json", CollaborationSetting::DirectSend),
            ("read", "-", CollaborationSetting::DirectRead),
            ("stop", "turn.json", CollaborationSetting::DirectStop),
        ] {
            let args =
                parse(&["--host-data-dir", "host", "direct", verb, "--input", path]).unwrap();
            assert_eq!(args.host_data_dir, Some(PathBuf::from("host")));
            let Command::Configure(ConfigCommand::Collaboration { operation, input }) =
                args.command
            else {
                panic!("direct {verb} must use the selected Host's collaboration service");
            };
            assert_eq!(input.as_deref(), Some(path));
            assert_eq!(operation, expected);
            assert_ne!(operation, CollaborationSetting::Dispatch);
            assert!(!operations.contains(&operation));
            operations.push(operation);
            assert!(parse(&["direct", verb]).is_err());
            for option in ["--session", "--model", "--workspace", "--api-key-file"] {
                assert!(parse(&["direct", verb, "--input", "-", option, "other"]).is_err());
            }
        }
        assert!(parse(&["direct", "call", "--input", "-"]).is_err());
        assert!(parse(&["direct", "send", "extra", "--input", "-"]).is_err());
    }

    #[test]
    fn collaboration_commands_require_scoped_input_and_no_ambient_chat_target() {
        let parse = |words: &[&str]| Args::parse(words.iter().map(|s| (*s).into()).collect());
        for (words, expected) in [
            (
                vec!["templates", "list"],
                CollaborationSetting::ListTemplates,
            ),
            (
                vec!["collaboration", "resolve", "--input", "-"],
                CollaborationSetting::ResolveMember,
            ),
            (
                vec!["collaboration", "dispatch", "--input", "-"],
                CollaborationSetting::Dispatch,
            ),
            (
                vec!["templates", "save", "--input", "-"],
                CollaborationSetting::SaveTemplate,
            ),
            (
                vec!["templates", "delete", "--input", "file.json"],
                CollaborationSetting::DeleteTemplate,
            ),
            (
                vec!["templates", "apply", "--input", "-"],
                CollaborationSetting::ApplyTemplate,
            ),
            (
                vec!["collaboration", "show", "--input", "-"],
                CollaborationSetting::ShowTeam,
            ),
            (
                vec!["collaboration", "bus", "--input", "-"],
                CollaborationSetting::QueryBus,
            ),
            (
                vec!["collaboration", "set-customization", "--input", "-"],
                CollaborationSetting::SetCustomization,
            ),
            (
                vec!["collaboration", "set-classic", "--input", "-"],
                CollaborationSetting::SetClassic,
            ),
            (
                vec!["collaboration", "set-reviewer", "--input", "-"],
                CollaborationSetting::SetReviewer,
            ),
        ] {
            assert!(
                matches!(parse(&words).unwrap().command, Command::Configure(ConfigCommand::Collaboration {operation,..}) if operation == expected)
            );
        }
        for words in [
            vec!["templates", "list", "--session", "foreign"],
            vec!["templates", "list", "--input", "-"],
            vec!["templates", "delete"],
            vec![
                "templates",
                "apply",
                "--input",
                "-",
                "--api-key-file",
                "key",
            ],
            vec!["templates", "save"],
            vec!["collaboration", "show"],
            vec!["collaboration", "call", "--input", "-"],
        ] {
            assert!(parse(&words).is_err(), "{words:?}");
        }
    }

    #[test]
    fn executor_commands_accept_only_the_catalog_operations_and_scoped_options() {
        let args = |words: &[&str]| words.iter().map(|word| (*word).into()).collect();
        for (words, command) in [
            (vec!["executors", "list"], ConfigCommand::Executors),
            (
                vec!["executors", "register", "--input", "-"],
                ConfigCommand::RegisterExecutor { input: "-".into() },
            ),
            (
                vec!["executors", "register", "--input", "profile.json"],
                ConfigCommand::RegisterExecutor {
                    input: "profile.json".into(),
                },
            ),
            (
                vec!["executors", "verify", "local"],
                ConfigCommand::VerifyExecutor("local".into()),
            ),
        ] {
            assert_eq!(
                Args::parse(args(&words)).unwrap().command,
                Command::Configure(command)
            );
        }
        for words in [
            vec!["executors", "register"],
            vec!["executors", "verify"],
            vec!["executors", "delete", "id"],
            vec!["executors", "verify", "x", "extra"],
            vec!["executors", "list", "--input", "-"],
            vec!["executors", "list", "--api-key-file", "private"],
            vec!["executors", "list", "--session", "foreign"],
        ] {
            assert!(Args::parse(args(&words)).is_err());
        }
    }

    #[test]
    fn configuration_arguments_keep_secret_input_and_operation_scope_explicit() {
        let args = |words: &[&str]| words.iter().map(|s| (*s).into()).collect::<Vec<String>>();
        assert_eq!(
            ConfigCommand::parse(&args(&["models", "probe", "local"]), None, None).unwrap(),
            Some(ConfigCommand::Probe("local".into()))
        );
        assert!(ConfigCommand::parse(&args(&["connections", "set"]), None, None).is_err());
        assert!(ConfigCommand::parse(
            &args(&["connections", "set"]),
            Some("-".into()),
            Some("-".into())
        )
        .is_err());
        assert!(
            ConfigCommand::parse(&args(&["models", "list"]), None, Some("key".into())).is_err()
        );
        assert!(ConfigCommand::parse(
            &args(&["ask", "hello"]),
            Some("connection.json".into()),
            None
        )
        .is_err());
        assert_eq!(
            ConfigCommand::parse(
                &args(&["connections", "set"]),
                Some("connection.json".into()),
                Some("-".into())
            )
            .unwrap(),
            Some(ConfigCommand::ConnectionSet {
                input: "connection.json".into(),
                key_file: Some("-".into())
            })
        );
    }
}
