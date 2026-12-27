#![recursion_limit = "256"]

mod api_response;
mod artifact_resources;
mod attachment_image;
mod clock;
mod collaboration;
mod command_denylist;
mod config_root_lease;
mod config_setup;
mod container_tools;
mod conversation_api;
mod conversation_catalog;
mod conversation_resources;
mod credential_vault;
#[cfg(feature = "debug-control")]
mod debug_control;
#[cfg(all(feature = "debug-control", any(unix, windows)))]
mod debug_git_fetch;
#[cfg(feature = "debug-control")]
mod debug_tools;
mod external_agent;
mod github_plugin_account;
mod history;
mod host_connection;
mod host_inspection;
mod host_labels;
mod host_lifecycle;
mod host_power;
mod host_runtime;
mod host_services;
mod host_shutdown;
mod host_update;
mod json_file;
mod kernel_api;
mod kernel_tool_worker;
mod llm_profiles;
mod llm_protocol;
mod llm_provider_transport;
mod llm_stream_parser;
mod llm_transport;
mod local_agent_api;
mod local_agent_authorities;
mod local_agent_cli;
mod local_agent_first_party_plugins;
mod local_agent_kernel;
mod local_agent_mcp;
mod local_agent_permissions;
mod local_agent_plugins;
mod local_agent_product_tools;
mod local_agent_provider_runtime;
mod local_agent_recipe;
mod local_agent_resources;
mod local_agent_search;
mod local_agent_store;
mod local_agent_tool_catalog;
mod local_agent_tool_prompts;
#[cfg(target_os = "macos")]
mod macos_keychain;
mod managed_plugins;
mod managed_processes;
mod model_auth;
mod model_connections;
mod model_usage;
mod plugin_installation;
mod plugin_management;
mod prelude;
mod project_instructions;
mod provider_transport;
mod routes;
mod runtime_ref;
mod service_plugins;
mod session_deletion;
mod session_environment;
mod session_events;
mod session_service;
mod settings_api;
mod state;
mod storage_management;
mod task_notes;
mod tool_images;
#[cfg(windows)]
mod windows_publish;
mod workspace_api;

use crate::prelude::*;

pub(crate) use api_response::*;
pub(crate) use config_root_lease::*;
pub(crate) use conversation_api::*;
use conversation_resources::*;
mod browser_tools;
mod desktop_tools;
pub(crate) use clock::{now_millis, now_text};
pub(crate) use host_connection::*;
pub(crate) use host_lifecycle::*;
pub(crate) use host_services::*;
pub(crate) use host_shutdown::*;
pub(crate) use json_file::{
    atomic_write_json, merge_object, read_best_effort_json_file, read_optional_json_file,
};
pub(crate) use kernel_api::*;
pub(crate) use llm_profiles::*;
pub(crate) use llm_provider_transport::*;
pub(crate) use llm_stream_parser::*;
pub(crate) use llm_transport::*;
pub(crate) use local_agent_api::*;
pub(crate) use runtime_ref::new_runtime_ref;
pub(crate) use session_service::*;
pub(crate) use settings_api::*;
pub(crate) use state::*;
pub(crate) use workspace_api::*;

fn main() {
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--windows-workspace-owner"))
    {
        std::process::exit(local_agent_kernel::windows_owner::run());
    }
    #[cfg(all(windows, feature = "windows-mxc"))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--mxc-terminal-worker"))
    {
        // A single ConPTY owner. Do not start a second daemon or load user settings.
        std::process::exit(
            achbit_kernel_runtime::workspace_sandbox::windows::run_mxc_terminal_worker(),
        );
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let Err(error) = achbit_kernel_runtime::executors::initialize_workspace_shell_owner() {
        eprintln!("workspace_shell_owner: {error}");
        std::process::exit(125);
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--external-agent-guardian"))
    {
        let status = external_agent::guardian::entry().unwrap_or_else(|e| {
            eprintln!("external_agent_guardian: {e}");
            125
        });
        std::process::exit(status);
    }
    #[cfg(all(feature = "debug-control", target_os = "macos"))]
    if debug_git_fetch::worker_entry() {
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--collaboration-member") {
        if let Err(error) = external_agent::member_entry() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    achbit_host_connection::startup::timing("kernel.entry");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("create async runtime");
    achbit_host_connection::startup::timing("kernel.runtime");
    runtime.block_on(run());
}

/// Host, native execution owners and reset must use the same capability
/// namespace and persistent grant ledger, even when TEMP differs.
#[cfg(windows)]
pub(crate) fn configure_workspace_sandbox(
    directories: &achbit_host_connection::UserDirectories,
    cancellation: Option<achbit_kernel_runtime::executors::KernelCancellationToken>,
) -> Result<(), String> {
    achbit_kernel_runtime::executors::suppress_error_dialogs();
    achbit_kernel_runtime::workspace_sandbox::windows::configure_with_cancellation(
        &directories
            .data_dir
            .join("agent-runtime")
            .join("windows-sandbox"),
        cancellation,
    )
}

async fn run() {
    if std::env::args().nth(1).as_deref() == Some("--kernel-tool-worker") {
        if let Err(error) = kernel_tool_worker::run() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(all(windows, feature = "debug-control"))]
    if std::env::args().nth(1).as_deref() == Some("--debug-windows-member-frame") {
        let mut args = std::env::args_os().skip(2);
        let (Some(scratch), Some(id)) = (args.next(), args.next()) else {
            std::process::exit(2)
        };
        let expected = args.next().and_then(|s| s.into_string().ok());
        match external_agent::inspect_windows_mailbox_frame(
            std::path::Path::new(&scratch),
            &id.to_string_lossy(),
            expected.as_deref(),
        ) {
            Ok(frame) => println!("{frame}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    let user_directories = achbit_host_connection::UserDirectories::resolve()
        .expect("Resolve Achbit user directories");
    achbit_host_connection::startup::timing("kernel.directories");
    #[cfg(windows)]
    configure_workspace_sandbox(&user_directories, None)
        .expect("Initialize Windows workspace sandbox state");
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--workspace-sandbox-init") {
        if let Err(error) = achbit_kernel_runtime::workspace_sandbox::windows::request_setup() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--workspace-sandbox-reset") {
        if let Err(error) = achbit_kernel_runtime::workspace_sandbox::windows::reset() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--user-directories") {
        println!(
            "{}",
            serde_json::to_string(&user_directories).expect("user directories")
        );
        return;
    }
    #[cfg(all(windows, feature = "debug-control"))]
    if std::env::args().nth(1).as_deref() == Some("--debug-windows-codex-lpac") {
        let mut args = std::env::args_os().skip(2);
        let Some(program) = args.next().map(std::path::PathBuf::from) else {
            std::process::exit(2)
        };
        let Some(scratch) = args.next().map(std::path::PathBuf::from) else {
            std::process::exit(2)
        };
        let script = args.next().map(std::path::PathBuf::from);
        let handle = tokio::runtime::Handle::current();
        let result = tokio::task::spawn_blocking(move || {
            achbit_kernel_runtime::workspace_sandbox::windows::codex_probe::run(
                &program,
                &scratch,
                handle,
                script.as_deref(),
                |stream, workspace, instructions| {
                    external_agent::windows_vendor_workspace_probe(
                        stream,
                        workspace,
                        instructions,
                        script.is_some(),
                    )
                },
            )
        })
        .await;
        if let Err(error) = result.map_err(|e| e.to_string()).and_then(|r| r) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(all(windows, feature = "debug-control"))]
    if std::env::args().nth(1).as_deref() == Some("--debug-windows-dsh-entry") {
        let mut args = std::env::args_os().skip(2);
        let (Some(node), Some(scratch), Some(carrier), Some(entry)) = (
            args.next().map(std::path::PathBuf::from),
            args.next().map(std::path::PathBuf::from),
            args.next().map(std::path::PathBuf::from),
            args.next().map(std::path::PathBuf::from),
        ) else {
            std::process::exit(2)
        };
        let handle = tokio::runtime::Handle::current();
        let result = tokio::task::spawn_blocking(move || {
            achbit_kernel_runtime::workspace_sandbox::windows::codex_probe::run_dsh_entry(
                &node,
                &scratch,
                handle,
                &carrier,
                &entry,
                |stream, workspace, instructions| {
                    external_agent::windows_vendor_workspace_probe(
                        stream,
                        workspace,
                        instructions,
                        true,
                    )
                },
            )
        })
        .await;
        if let Err(error) = result.map_err(|e| e.to_string()).and_then(|r| r) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(all(windows, feature = "debug-control"))]
    if std::env::args().nth(1).as_deref() == Some("--debug-workspace-stdio-probe") {
        let result = tokio::task::spawn_blocking(
            achbit_kernel_runtime::workspace_sandbox::windows::request_stdio_probe,
        )
        .await;
        if let Err(error) = result.map_err(|e| e.to_string()).and_then(|r| r) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        println!(
            "LPAC stdio: split frames, stderr backpressure, EOF, and blocked-read/write cancellation"
        );
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--workspace-sandbox-status") {
        let registry = achbit_kernel_runtime::workspace_sandbox::SandboxBackendRegistry::default();
        let backend = session_environment::workspace_backend()
            .and_then(|id| registry.resolve(id).map_err(|err| err.to_string()))
            .unwrap_or_else(|error| {
                eprintln!("{error}");
                std::process::exit(1)
            });
        println!(
            "{}",
            serde_json::to_string(&backend.probe()).expect("Sandbox status")
        );
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--prepare-user-config") {
        match config_setup::prepare(&user_directories) {
            Ok(report) => println!("{}", serde_json::to_string(&report).expect("config report")),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    let host = match std::env::var("ACHBIT_HOST") {
        Ok(value) => achbit_host_connection::loopback_http::parse_loopback_host(&value),
        Err(std::env::VarError::NotPresent) => Ok(std::net::Ipv4Addr::LOCALHOST.into()),
        Err(error) => Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, error)),
    }
    .unwrap_or_else(|error| {
        eprintln!("host_address_invalid: ACHBIT_HOST: {error}");
        std::process::exit(1);
    });
    let port = match std::env::var("ACHBIT_PORT") {
        Ok(value) => achbit_host_connection::loopback_http::parse_port(&value),
        Err(std::env::VarError::NotPresent) => Ok(31245),
        Err(error) => Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, error)),
    }
    .unwrap_or_else(|error| {
        eprintln!("host_port_invalid: ACHBIT_PORT: {error}");
        std::process::exit(1);
    });
    let addr = SocketAddr::new(host, port);

    if let Err(error) = serve_host(user_directories, addr).await {
        eprintln!("{error}");
        if error.kind() == std::io::ErrorKind::AddrInUse {
            std::process::exit(achbit_host_connection::startup::HOST_ADDRESS_IN_USE_EXIT);
        }
        std::process::exit(1);
    }
}

async fn serve_host(
    user_directories: achbit_host_connection::UserDirectories,
    addr: SocketAddr,
) -> std::io::Result<()> {
    let mut gui_state = GuiState::open_in(&user_directories)
        .map_err(|error| std::io::Error::other(format!("Open user directories: {error}")))?;
    achbit_host_connection::startup::timing("kernel.gui_state");
    let model_usage = Arc::new(
        model_usage::UsageStore::open(&gui_state.paths.usage_store_path).expect("Open usage index"),
    );
    achbit_host_connection::startup::timing("kernel.usage");
    let session_store_path = gui_state.paths.session_store_path.clone();
    let tool_record_store_path = gui_state.paths.tool_record_store_path.clone();
    let user_settings = gui_state.user_settings.clone();
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("Could not bind the local Achbit daemon at {addr}: {error}"),
        )
    })?;
    let addr = listener.local_addr().expect("Read Host listener address");
    achbit_host_connection::startup::timing("kernel.listener");
    configure_host_process_identity(addr).expect("Initialize Host process identity");
    #[cfg(windows)]
    let _force_quit_job = achbit_host_connection::attached_process::register_current_host_job(
        &host_process_identity().instance_id,
    )
    .inspect_err(|error| eprintln!("host_force_quit_job_unavailable: {error}"))
    .ok();
    match service_plugins::sources(&user_settings) {
        Ok(sources) => {
            // Optional services publish readiness independently of Host startup.
            gui_state.service_plugins.activate_with_node(
                &sources,
                &user_directories.data_dir,
                || session_service::resolve_node().map_err(|e| e.message),
            );
        }
        Err(error) => eprintln!("Service plugin settings invalid: {error}"),
    }
    let gui = Arc::new(Mutex::new(gui_state));
    let workspace_resolver = Arc::new(crate::local_agent_kernel::HostWorkspaceResolver::new(
        gui.clone(),
    ));
    let desktop = Arc::new(desktop_tools::DesktopHost::new(
        host_process_identity().instance_id.clone(),
        std::env::var(HOST_SHELL_TOKEN_ENV).expect("Host shell token"),
    ));
    achbit_host_connection::startup::timing("kernel.identity_desktop");
    let catalog_reader = local_agent_store::SessionCatalogReader::open(&session_store_path)
        .expect("Open Session catalog reader");
    achbit_host_connection::startup::timing("kernel.catalog_reader");
    let host_connection = HostConnection::from_environment()
        .expect("initialize local Host Shell connection credentials");
    let service_token: Arc<str> = Arc::from(
        local_agent_api::random_service_token().expect("Initialize Session service credentials"),
    );
    let (publish_reader, reader_service) = tokio::sync::watch::channel(None);
    let reader_token = service_token.clone();
    let session_log_dir = user_directories.log_dir.clone();
    tokio::task::spawn_blocking(move || {
        publish_reader.send_replace(Some(SessionServiceProcess::spawn(
            &format!("http://{addr}"),
            &reader_token,
            &session_log_dir,
        )));
    });
    let state = HostState {
        reader_service,
        service_token: service_token.clone(),
        updates: Arc::new(host_update::Updates::new().expect("Acquire installation lease")),
        host_connection,
        gui,
        catalog_reader,
        execution: host_runtime::HostRuntime::default(),
        host_services: HostServices::new(),
        model_auth: Arc::new(model_auth::AuthService::default()),
        model_usage,
    };
    // Only this Host owns the data root. Workers and guardian re-execs never
    // acquire or replace this link. Drop it before releasing the root lease.
    #[cfg(target_os = "macos")]
    let _shell_owner = achbit_kernel_runtime::executors::retain_workspace_shell_owner(
        &user_directories.data_dir.join("agent-runtime"),
    )
    .inspect_err(|error| eprintln!("shell_owner_image_unavailable: {error}"))
    .ok();
    let history_worker = history::start(&state);
    let reading_host = state.clone();
    let execution = state.execution.clone();
    tokio::spawn(async move {
        let cleanup = execution.clone();
        let catalog_reader = reading_host.catalog_reader.clone();
        let runtime = tokio::task::spawn_blocking(move || {
            let mut local_agent = LocalAgentRuntime::open(
                &session_store_path,
                &catalog_reader,
                &tool_record_store_path,
                workspace_resolver,
                &user_settings,
                service_token,
            )
            .map_err(|message| {
                let code = message
                    .split_once(": ")
                    .map(|(code, _)| code)
                    .unwrap_or("host_runtime_initialization_failed")
                    .to_string();
                SessionServiceError::new(code, message)
            })?;
            local_agent.kernel.desktop = desktop;
            Ok(local_agent)
        })
        .await
        .unwrap_or_else(|error| {
            execution.record_cleanup_failure();
            Err(SessionServiceError::new(
                "host_runtime_initialization_failed",
                error.to_string(),
            ))
        });
        let reader = reading_host.reading_service().await;
        let result = match (runtime, reader) {
            (Ok(local_agent), Ok(session_service)) => Ok(host_runtime::ExecutionServices {
                local_agent,
                session_service,
            }),
            (Ok(local_agent), Err(mut error)) => {
                if let Err(message) = local_agent.shutdown_plugins() {
                    cleanup.record_cleanup_failure();
                    error
                        .message
                        .push_str(&format!("; Kernel cleanup failed: {message}"));
                }
                Err(error)
            }
            (Err(error), _) => Err(error),
        };
        if let Err(error) = &result {
            eprintln!("{}: {}", error.code, error.message);
        }
        execution.publish(result);
        if let Ok(services) = execution.admit(false) {
            let ready = AppState {
                local_agent: services.local_agent,
                session_service: services.session_service,
                host: reading_host,
            };
            conversation_api::recover_session_deletions(ready).await;
        }
        achbit_host_connection::startup::timing("kernel.execution_finished");
    });
    achbit_host_connection::startup::timing("kernel.execution_spawned");
    configure_host_lifetime(&user_directories.data_dir).expect("Initialize Host lifetime");
    let app = routes::build_app(state.clone());
    achbit_host_connection::startup::timing("kernel.routes");
    let lifetime_monitor = tokio::spawn(monitor_host_lifetime(
        state.clone(),
        user_directories.data_dir.clone(),
    ));
    let notes_worker = tokio::spawn(task_notes::worker(state.clone()));
    let power_monitor = tokio::spawn(host_power::monitor_host_power(state.clone()));
    // Host bootstrap publishes transport credentials while the config-root lease
    // is held. Shells attach to this instance; they never copy Session state.
    let _connection_publication = achbit_host_connection::LocalHostConnection::new(
        host_process_identity().clone(),
        std::env::var(HOST_SHELL_TOKEN_ENV).expect("Host shell token"),
    )
    .and_then(|connection| connection.publish(&user_directories.data_dir))
    .expect("Publish the shared Host connection");
    achbit_host_connection::startup::timing("kernel.published");
    println!("Achbit local Agent daemon listening on http://{addr}");
    let external_workers = external_agent::start_workers(&state, &user_directories.data_dir);
    let result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(wait_for_host_shutdown())
    .await;
    external_workers.shutdown().await;
    lifetime_monitor.abort();
    history_worker.abort();
    let _ = history_worker.await;
    notes_worker.abort();
    let _ = notes_worker.await;
    power_monitor.abort();
    let _ = power_monitor.await;
    let cleanup_complete = shutdown_owned_host_resources(&state).await;
    assert!(
        cleanup_complete,
        "Incomplete cleanup of local Achbit resources"
    );
    result.map_err(|error| std::io::Error::other(format!("Local Achbit daemon failed: {error}")))
}

#[derive(Debug, Clone)]
pub(crate) struct DaemonSecretProvider {
    values: HashMap<String, String>,
}

impl achbit_kernel_runtime::executors::SecretProvider for DaemonSecretProvider {
    fn resolve(&self, secret_ref: &str) -> Option<String> {
        let key = secret_ref
            .strip_prefix("local-secret:")
            .unwrap_or(secret_ref);
        self.values.get(key).cloned()
    }
}

pub(crate) fn runtime_tool_configuration(
    gui: &GuiState,
) -> Result<
    (
        achbit_kernel_runtime::executors::KernelExecutorConfig,
        DaemonSecretProvider,
    ),
    String,
> {
    let settings = &gui.user_settings;
    let setting = |key: &str| -> Result<&str, String> {
        match settings.get(key) {
            Some(Value::String(value)) => Ok(value),
            Some(_) => Err(format!("{key} must be a string.")),
            None => Ok(""),
        }
    };
    let search_ref = setting("agent.web.search.authSecretRef")?;
    let key = search_ref
        .strip_prefix("local-secret:")
        .unwrap_or(search_ref);
    let mut secret_values = HashMap::new();
    if !key.is_empty() {
        if let Some(secret) = credential_vault::read(&gui.paths, key)? {
            secret_values.insert(key.to_owned(), secret);
        }
    }
    Ok((
        achbit_kernel_runtime::executors::KernelExecutorConfig {
            temporary_root: Some(gui.paths.temporary_root.clone()),
            shell_cache_root: Some(gui.paths.directories.cache_dir.join("agent-shell")),
            web_search_endpoint_template: setting("agent.web.search.endpointTemplate")?.to_string(),
            web_search_auth_header_name: setting("agent.web.search.authHeaderName")?.to_string(),
            web_search_auth_secret_ref: setting("agent.web.search.authSecretRef")?.to_string(),
            ..Default::default()
        },
        DaemonSecretProvider {
            values: secret_values,
        },
    ))
}
