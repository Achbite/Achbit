#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../../../shared/file_reader.rs"]
mod file_reader;
#[path = "../../../shared/open_file.rs"]
mod open_file;

mod completion_sound;
#[cfg(target_os = "macos")]
mod conversation_stream;
mod desktop_pet;
mod host_control;
mod host_startup;
use host_startup::*;
#[path = "../../../shared/native_browser/mod.rs"]
mod native_browser;
#[path = "../../../shared/native_path_dialog/mod.rs"]
mod native_path_dialog;
mod native_ui;
mod notifications;
mod product_update;
mod ssh_auth;
mod ssh_gui;
mod window_state;

use achbit_host_connection::loopback_http::{
    connect_loopback, parse_port, request_loopback_json_until,
};
use achbit_host_connection::startup;
use achbit_kernel_abi::{
    is_valid_host_instance_id, is_valid_host_shell_token, is_valid_host_ui_token,
    HostProcessIdentity, HOST_INSTANCE_ID_ENV, HOST_INSTANCE_ID_PREFIX, HOST_SHELL_TOKEN_ENV,
    HOST_SHELL_TOKEN_HEADER, HOST_SHELL_TOKEN_PREFIX, HOST_TOKEN_ENTROPY_BYTES, HOST_UI_TOKEN_ENV,
    HOST_UI_TOKEN_HEADER, HOST_UI_TOKEN_PREFIX, KERNEL_DAEMON_SERVICE,
};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::http::{header, Request, Response, StatusCode};
use tauri::{Manager, State, WebviewUrl, WebviewWindowBuilder, Window, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

#[cfg(all(test, unix))]
use achbit_host_connection::process::{spawn_owned_host_process, terminate_owned_process_tree};
use achbit_host_connection::process::{terminate_owned_process_tree_until, OwnedHostProcess};
use achbit_host_connection::shell_lifecycle::OwnedHostChildren;

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 31246;
const APP_ASSET_SCHEME: &str = "achbit-gui";
// WebView2 exposes registered schemes through an HTTP origin. Use the address
// the engine reports for initial navigation, reuse and subsequent navigation.
#[cfg(windows)]
const APP_ASSET_ORIGIN: &str = "http://achbit-gui.localhost/";
#[cfg(not(windows))]
const APP_ASSET_ORIGIN: &str = "achbit-gui://localhost/";
const APP_ASSET_DIR: &str = "web-achbit-gui";

struct RuntimeLocations {
    resources: PathBuf,
    client_dist: Option<PathBuf>,
    user: achbit_host_connection::UserDirectories,
}

static RUNTIME_LOCATIONS: OnceLock<RuntimeLocations> = OnceLock::new();

fn initialize_runtime_locations() -> std::io::Result<()> {
    let executable_dir = current_exe_dir()
        .ok_or_else(|| std::io::Error::other("executable directory is unavailable"))?;
    let resources = achbit_host_connection::runtime_root(&executable_dir)?;
    let client_dist = achbit_host_connection::configured_path("ACHBIT_CLIENT_DIST")?;
    let user = achbit_host_connection::UserDirectories::resolve()?;
    user.create()?;
    RUNTIME_LOCATIONS
        .set(RuntimeLocations {
            resources,
            client_dist,
            user,
        })
        .map_err(|_| std::io::Error::other("runtime locations already initialized"))
}

fn runtime_locations() -> &'static RuntimeLocations {
    RUNTIME_LOCATIONS
        .get()
        .expect("Host runtime locations initialized before opening windows")
}

struct HostProcessGroup {
    state: Mutex<HostProcessState>,
    startup_idle: Condvar,
}

struct HostProcessState {
    ssh: Option<achbit_host_connection::ssh::SshGuiConnection>,
    external_client: Option<achbit_host_connection::HostClientLease>,
    children: Option<OwnedHostChildren>,
    // A verified shared Host whose startup may fail before desktop attachment.
    quit_candidate: Option<host_control::QuitCandidate>,
    startup_generation: u64,
    active_startups: usize,
    shutting_down: bool,
}

struct HostStartupLease<'a> {
    processes: &'a HostProcessGroup,
}

use achbit_host_connection::{HostStartupStatusV1, HOST_STARTUP_STATUS_SCHEMA};

struct HostStartupStatusStore {
    status: Mutex<HostStartupStatusV1>,
}

impl HostStartupStatusStore {
    fn new() -> Self {
        Self {
            status: Mutex::new(HostStartupStatusV1 {
                schema_version: HOST_STARTUP_STATUS_SCHEMA,
                revision: 0,
                attempt_id: "not-started".to_string(),
                mode: startup_mode(),
                phase: "idle",
                stage: "permissionPreflight",
                code: "host_startup_idle".to_string(),
                reason_code: None,
                message: "Host startup has not started.".to_string(),
                retryable: true,
                owns_processes: false,
                diagnostic_ref: None,
                updated_at: startup_timestamp(),
            }),
        }
    }

    fn read(&self) -> HostStartupStatusV1 {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_else(|_| HostStartupStatusV1 {
                schema_version: HOST_STARTUP_STATUS_SCHEMA,
                revision: 0,
                attempt_id: "unavailable".to_string(),
                mode: startup_mode(),
                phase: "failed",
                stage: "ready",
                code: "host_startup_status_unavailable".to_string(),
                reason_code: None,
                message: "Host startup status is unavailable.".to_string(),
                retryable: true,
                owns_processes: false,
                diagnostic_ref: None,
                updated_at: startup_timestamp(),
            })
    }

    fn replace(&self, mut next: HostStartupStatusV1) -> HostStartupStatusV1 {
        if let Ok(mut current) = self.status.lock() {
            next.revision = current.revision.saturating_add(1);
            next.updated_at = startup_timestamp();
            *current = next.clone();
            return next;
        }
        next
    }

    fn update(
        &self,
        attempt_id: &str,
        phase: &'static str,
        stage: &'static str,
        code: impl Into<String>,
        reason_code: Option<String>,
        message: impl Into<String>,
        retryable: bool,
        owns_processes: bool,
        diagnostic_ref: Option<String>,
    ) -> HostStartupStatusV1 {
        self.replace(HostStartupStatusV1 {
            schema_version: HOST_STARTUP_STATUS_SCHEMA,
            revision: 0,
            attempt_id: attempt_id.to_string(),
            mode: startup_mode(),
            phase,
            stage,
            code: code.into(),
            reason_code,
            message: message.into(),
            retryable,
            owns_processes,
            diagnostic_ref,
            updated_at: startup_timestamp(),
        })
    }
}

impl HostProcessGroup {
    fn new(children: Option<OwnedHostChildren>) -> Self {
        Self {
            state: Mutex::new(HostProcessState {
                ssh: None,
                external_client: None,
                children,
                quit_candidate: None,
                startup_generation: 0,
                active_startups: 0,
                shutting_down: false,
            }),
            startup_idle: Condvar::new(),
        }
    }

    fn begin_startup(&self) -> Option<HostStartupLease<'_>> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.shutting_down || state.active_startups != 0 {
            return None;
        }
        state.quit_candidate = None;
        state.startup_generation += 1;
        state.active_startups = 1;
        Some(HostStartupLease { processes: self })
    }

    fn install(&self, children: OwnedHostChildren) -> bool {
        let mut candidate = Some(children);
        let previous = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.shutting_down {
                None
            } else {
                state.quit_candidate = None;
                candidate
                    .as_mut()
                    .expect("candidate is present")
                    .share_ready_daemon();
                state
                    .children
                    .replace(candidate.take().expect("candidate is present"))
            }
        };
        if let Some(mut processes) = previous {
            processes.shutdown();
        }
        if let Some(mut rejected) = candidate {
            rejected.shutdown();
            return false;
        }
        true
    }

    fn reclaim_current(&self, deadline: Instant) -> std::io::Result<()> {
        let remote = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ssh
            .take();
        drop(remote);
        let current = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .children
            .take();
        if let Some(mut processes) = current {
            let mut errors = Vec::new();
            if let Err(error) = terminate_owned_process_tree_until(&mut processes.proxy, deadline) {
                errors.push(format!("proxy cleanup failed: {error}"));
            }
            if let Some(daemon) = processes.daemon.as_mut() {
                if let Err(error) = terminate_owned_process_tree_until(daemon, deadline) {
                    errors.push(format!("daemon cleanup failed: {error}"));
                }
            }
            if !errors.is_empty() {
                return Err(std::io::Error::other(errors.join("; ")));
            }
        }
        Ok(())
    }

    fn detach(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.shutting_down = true;
        self.startup_idle.notify_all();
        drop(state.ssh.take());
        drop(state.external_client.take());
        state.quit_candidate = None;
        if let Some(mut children) = state.children.take() {
            children.shutdown();
        }
        while state.active_startups > 0 {
            state = self
                .startup_idle
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn is_shutting_down(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .shutting_down
    }
}

impl Drop for HostStartupLease<'_> {
    fn drop(&mut self) {
        let mut state = self
            .processes
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.active_startups = state.active_startups.saturating_sub(1);
        if state.active_startups == 0 {
            self.processes.startup_idle.notify_all();
        }
    }
}

impl Drop for HostProcessGroup {
    fn drop(&mut self) {
        self.detach();
    }
}

// Completion notices and the pet use the workbench's existing navigation
// contract, including its unsaved-settings prompt and draft handling.
fn reveal_session(app: &tauri::AppHandle, id: &str) -> Result<(), String> {
    let main = app.get_window("main").ok_or("main_window_unavailable")?;
    tauri::Emitter::emit_to(app, "main", "achbit:completion-open", id)
        .map_err(|e| e.to_string())?;
    main.unminimize().map_err(|e| e.to_string())?;
    main.show().map_err(|e| e.to_string())?;
    main.set_focus().map_err(|e| e.to_string())
}

fn main() {
    achbit_host_connection::startup::timing("gui.entry");
    let completion_handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        notifications::achbit_dismiss_completion,
        notifications::achbit_open_completion
    ];
    let auth_handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        ssh_auth::achbit_ssh_auth_context,
        ssh_auth::achbit_ssh_auth_respond
    ];
    let pet_handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        desktop_pet::achbit_pet_ready,
        desktop_pet::achbit_pet_drag,
        #[cfg(windows)]
        desktop_pet::achbit_pet_hover,
        desktop_pet::achbit_pet_menu
    ];
    let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        desktop_pet::achbit_desktop_pet,
        desktop_pet::achbit_pet_typing,
        #[cfg(any(windows, target_os = "macos"))]
        desktop_pet::quick::achbit_pet_quick_claim,
        #[cfg(any(windows, target_os = "macos"))]
        desktop_pet::quick::achbit_pet_quick_reply,
        native_path_dialog::achbit_pick_path,
        open_file::achbit_open_file,
        file_reader::achbit_read_local_file,
        achbit_save_document,
        achbit_save_plugin_text,
        native_ui::achbit_set_ui_language,
        open_file::achbit_locate_path,
        host_control::achbit_quit,
        product_update::achbit_update_status,
        product_update::achbit_update_check,
        product_update::achbit_update_configure,
        product_update::achbit_update_install,
        product_update::achbit_update_prepare_response,
        product_update::achbit_update_restore,
        product_update::achbit_update_restored,
        achbit_boot_target,
        achbit_default_workspace_path,
        achbit_host_startup_status,
        achbit_start_kernel_after_permission,
        achbit_window_minimize,
        achbit_window_toggle_maximize,
        achbit_window_close,
        achbit_open_external_url,
        #[cfg(target_os = "macos")]
        conversation_stream::achbit_start_conversation_events,
        #[cfg(target_os = "macos")]
        conversation_stream::achbit_stop_conversation_events,
        notifications::achbit_notify_completed,
        completion_sound::achbit_completion_sound,
        completion_sound::achbit_set_completion_sound,
        completion_sound::achbit_preview_completion_sound,
        ssh_gui::achbit_connect_ssh,
        ssh_gui::achbit_open_local,
        native_browser::achbit_browser_host,
        native_browser::tools_menu::achbit_browser_tools_menu,
        native_browser::achbit_browser_command
    ];
    let app = tauri::Builder::default()
        .manage(desktop_pet::PetHost::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_uri_scheme_protocol(APP_ASSET_SCHEME, |_ctx, request| {
            serve_bundled_asset(APP_ASSET_DIR, request)
        })
        .register_uri_scheme_protocol(ssh_auth::SCHEME, |_ctx, _request| ssh_auth::page())
        .invoke_handler(move |invoke| {
            if invoke.message.webview_ref().label() == desktop_pet::LABEL {
                return pet_handler(invoke);
            }
            if notifications::notice_id(invoke.message.webview_ref().label()).is_some() {
                return completion_handler(invoke);
            }
            if invoke.message.webview_ref().label() == "ssh-auth" {
                return auth_handler(invoke);
            }
            if invoke.message.webview_ref().label() != "main" {
                invoke
                    .resolver
                    .reject("Host commands belong to the primary GUI view.");
                return true;
            }
            handler(invoke)
        })
        .setup(|app| {
            achbit_host_connection::startup::timing("gui.setup");
            initialize_runtime_locations()?;
            achbit_host_connection::startup::timing("gui.locations");
            let target = match resolve_launch_target() {
                Ok(target) => target,
                Err(error) => {
                    eprintln!("host_startup_configuration_failed: {error}");
                    ssh_gui::write_startup_receipt(false, &error.to_string(), None);
                    let handle = app.handle().clone();
                    app.dialog()
                        .message(error.to_string())
                        .title("Achbit")
                        .kind(MessageDialogKind::Error)
                        .show(move |_| handle.exit(1));
                    return Ok(());
                }
            };
            achbit_host_connection::startup::timing("gui.target");
            let mut host_tokens = HostConnectionTokens::resolve()?;
            let registration = Arc::clone(&host_tokens.browser_registration);
            #[cfg(any(windows, target_os = "macos"))]
            let control_registration = Arc::clone(&host_tokens.browser_registration);
            let browser_id = host_tokens.browser_instance_id.clone();
            let callback_token = host_tokens.browser_token.clone();
            if target.ssh.is_none() {
                host_tokens.browser_endpoint = native_browser::start(
                    app.handle(),
                    runtime_locations().user.clone(),
                    host_tokens.browser_instance_id.clone(),
                    host_tokens.browser_token.clone(),
                    host_bootstrap_script(&target, &host_tokens, true),
                    #[cfg(any(windows, target_os = "macos"))]
                    Box::new(move |sessions| {
                        let (host, port, token, _) = control_registration
                            .lock()
                            .map_err(|_| "native_control_registration_unavailable")?
                            .clone()
                            .ok_or("native_control_host_unavailable")?;
                        let request = http_request(
                            &host,
                            &port,
                            "GET",
                            "/api/conversation/statuses",
                            &[(HOST_SHELL_TOKEN_HEADER, &token)],
                        );
                        let response: HostApiEnvelope<serde_json::Value> =
                            request_loopback_json_until(
                                &host,
                                &port,
                                &request,
                                Instant::now() + Duration::from_secs(2),
                            )
                            .map_err(|error| error.to_string())?;
                        let mut statuses = response
                            .into_data()
                            .map_err(|error| error.to_string())?
                            .as_array()
                            .cloned()
                            .ok_or("native_control_statuses_invalid")?;
                        // The sidebar catalog omits child Sessions. Read those exact
                        // owned Sessions instead of interpreting absence as completion.
                        for session in sessions {
                            if statuses
                                .iter()
                                .any(|status| status["sessionId"] == *session)
                            {
                                continue;
                            }
                            let body = r#"{"view":"summary","limit":1}"#;
                            let request = http_request(
                                &host,
                                &port,
                                "POST",
                                &format!("/api/conversation/sessions/{session}/read"),
                                &[
                                    (HOST_SHELL_TOKEN_HEADER, &token),
                                    ("Content-Type", "application/json"),
                                ],
                            )
                            .replace(
                                "Content-Length: 0",
                                &format!("Content-Length: {}", body.len()),
                            ) + body;
                            let response: HostApiEnvelope<serde_json::Value> =
                                request_loopback_json_until(
                                    &host,
                                    &port,
                                    &request,
                                    Instant::now() + Duration::from_secs(2),
                                )
                                .map_err(|error| error.to_string())?;
                            let run = if response.error.as_deref() == Some("session_not_found") {
                                serde_json::Value::Null
                            } else {
                                let read =
                                    response.into_data().map_err(|error| error.to_string())?;
                                read.get("summary")
                                    .and_then(|summary| summary.get("run"))
                                    .cloned()
                                    .ok_or("native_control_run_status_missing")?
                            };
                            statuses.push(serde_json::json!({"sessionId":session,"run":run}));
                        }
                        Ok(serde_json::Value::Array(statuses))
                    }),
                    Box::new(move || {
                        if let Ok(mut registration) = registration.lock() {
                            if let Some((host, port, token, endpoint)) = registration.take() {
                                let _ = register_native_browser(
                                    &host,
                                    &port,
                                    &token,
                                    &browser_id,
                                    &endpoint,
                                    &callback_token,
                                    true,
                                );
                            }
                        }
                    }),
                )
                .map_err(std::io::Error::other)?;
            }
            achbit_host_connection::startup::timing("gui.browser");
            app.manage(target.clone());
            app.manage(host_tokens.clone());
            app.manage(HostProcessGroup::new(None));
            app.manage(HostStartupStatusStore::new());
            app.manage(ssh_auth::AuthUi::default());
            app.manage(notifications::CompletionQueue::default());
            #[cfg(target_os = "macos")]
            app.manage(conversation_stream::ConversationStream::default());
            product_update::start(app.handle())?;
            // Host startup and WebView initialization are independent. A cold
            // WebView2 profile must not delay the daemon's startup work.
            let app_handle = app.handle().clone();
            let startup_target = target.clone();
            let startup_tokens = host_tokens.clone();
            std::thread::spawn(move || {
                achbit_host_connection::startup::timing("gui.host_thread");
                let processes = app_handle.state::<HostProcessGroup>();
                let status = app_handle.state::<HostStartupStatusStore>();
                start_host_processes(
                    &app_handle,
                    &startup_target,
                    &startup_tokens,
                    &processes,
                    &status,
                );
                // Wake the frontend's health check without waiting for its next poll.
                let _ = tauri::Emitter::emit_to(
                    &app_handle,
                    "main",
                    "achbit:host-startup-complete",
                    (),
                );
                if let Some(ssh) = &startup_target.ssh {
                    ssh_gui::SshWindow {
                        app: &app_handle,
                        ssh,
                        target: &startup_target,
                        tokens: &startup_tokens,
                        processes: &processes,
                        status: &status,
                    }
                    .monitor();
                }
            });
            achbit_host_connection::startup::timing("gui.window_begin");
            if let Err(error) = initialize_main_window(app, &target, &host_tokens) {
                if let Some(browser) = app.try_state::<native_browser::NativeBrowser>() {
                    browser.stop();
                }
                app.state::<HostProcessGroup>().detach();
                return Err(error);
            }
            achbit_host_connection::startup::timing("gui.window_end");
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Resized(_)
            | WindowEvent::Moved(_)
            | WindowEvent::ScaleFactorChanged { .. }
                if window.label() == "main" =>
            {
                notifications::work_area_changed(window.app_handle());
                if let Some(state) = window.try_state::<window_state::WindowState>() {
                    if let Err(error) = state.observe(window) {
                        eprintln!("[window-state] {error}");
                    }
                }
            }
            WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed => {
                if let Some(id) = notifications::notice_id(window.label()) {
                    if matches!(event, WindowEvent::Destroyed) {
                        notifications::window_gone(window.app_handle(), id);
                    }
                    return;
                }
                if window.label() == "ssh-auth" {
                    window.state::<ssh_auth::AuthUi>().close_prompt();
                    return;
                }
                if window.label() != "main" {
                    return;
                }
                if matches!(event, WindowEvent::CloseRequested { .. }) {
                    window_state::save_main(window.app_handle());
                }
                #[cfg(target_os = "macos")]
                window
                    .state::<conversation_stream::ConversationStream>()
                    .stop(None);
                notifications::stop(window.app_handle());
                window.state::<ssh_auth::AuthUi>().cancel();
                if let Some(browser) = window.try_state::<native_browser::NativeBrowser>() {
                    browser.stop();
                }
                window.state::<HostProcessGroup>().detach();
                window.app_handle().exit(0);
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("failed to build Achbit Tauri shell");

    app.run(|app_handle, event| match event {
        tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit => {
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                window_state::save_main(app_handle);
            }
            notifications::stop(app_handle);
            if let Some(auth) = app_handle.try_state::<ssh_auth::AuthUi>() {
                auth.cancel();
            }
            if let Some(browser) = app_handle.try_state::<native_browser::NativeBrowser>() {
                browser.stop();
            }
            if let Some(processes) = app_handle.try_state::<HostProcessGroup>() {
                processes.detach();
            }
        }
        _ => {}
    });
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LaunchTarget {
    host: String,
    port: String,
    #[serde(skip)]
    daemon_port: String,
    ssh: Option<achbit_host_connection::ssh::SshTarget>,
    ssh_endpoint: Option<String>,
    #[serde(skip)]
    ssh_user: Option<String>,
}

#[derive(Clone)]
struct HostConnectionTokens {
    daemon: String,
    proxy: String,
    instance_id: String,
    browser_endpoint: String,
    browser_instance_id: String,
    browser_token: String,
    browser_registration: Arc<Mutex<Option<(String, String, String, String)>>>,
}

impl HostConnectionTokens {
    fn resolve() -> Result<Self, std::io::Error> {
        let daemon = resolve_token(
            HOST_SHELL_TOKEN_ENV,
            HOST_SHELL_TOKEN_PREFIX,
            is_valid_host_shell_token,
        )?;
        let proxy = resolve_token(
            HOST_UI_TOKEN_ENV,
            HOST_UI_TOKEN_PREFIX,
            is_valid_host_ui_token,
        )?;
        if daemon == proxy {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Host UI and daemon must use distinct local connection tokens.",
            ));
        }
        let instance_id =
            generate_local_identity(HOST_INSTANCE_ID_PREFIX, is_valid_host_instance_id)?;
        Ok(Self {
            browser_instance_id: instance_id.clone(),
            browser_token: daemon.clone(),
            browser_registration: Arc::new(Mutex::new(None)),
            daemon,
            proxy,
            instance_id,
            browser_endpoint: String::new(),
        })
    }

    fn daemon_token(&self) -> &str {
        &self.daemon
    }

    fn ui_token(&self) -> &str {
        &self.proxy
    }

    fn instance_id(&self) -> &str {
        &self.instance_id
    }
}

fn resolve_token(
    environment_key: &str,
    prefix: &str,
    validator: fn(&str) -> bool,
) -> Result<String, std::io::Error> {
    if let Ok(value) = std::env::var(environment_key) {
        if validator(&value) {
            return Ok(value);
        }
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{environment_key} is malformed"),
        ));
    }
    generate_local_identity(prefix, validator)
}

fn generate_local_identity(
    prefix: &str,
    validator: fn(&str) -> bool,
) -> Result<String, std::io::Error> {
    let mut entropy = [0_u8; HOST_TOKEN_ENTROPY_BYTES];
    getrandom::fill(&mut entropy)
        .map_err(|error| std::io::Error::other(format!("generate local identity: {error}")))?;
    let mut encoded = String::with_capacity(HOST_TOKEN_ENTROPY_BYTES * 2);
    for byte in entropy {
        use std::fmt::Write;
        let _ = write!(encoded, "{byte:02x}");
    }
    let value = format!("{prefix}{encoded}");
    if validator(&value) {
        Ok(value)
    } else {
        Err(std::io::Error::other(
            "Generated Host connection token has an invalid format.",
        ))
    }
}

#[derive(Debug, Deserialize)]
struct HostApiEnvelope<T> {
    ok: bool,
    data: Option<T>,
    error: Option<String>,
    message: Option<String>,
}

impl<T> HostApiEnvelope<T> {
    fn into_data(self) -> std::io::Result<T> {
        if !self.ok {
            return Err(std::io::Error::other(format!(
                "{}: {}",
                self.error.as_deref().unwrap_or("host_api_failed"),
                self.message
                    .as_deref()
                    .unwrap_or("Host returned no error message")
            )));
        }
        self.data.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Host response is missing data",
            )
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostHealthData {
    ok: bool,
    status: String,
}

#[derive(Debug)]
struct HostStartupFailure {
    stage: &'static str,
    code: &'static str,
    reason_code: Option<String>,
    message: String,
    retryable: bool,
}

struct HostDiagnosticAttempt {
    directory: PathBuf,
    reference: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KernelStartResult {
    started: bool,
    blocked: bool,
    message: String,
    status: HostStartupStatusV1,
}

#[tauri::command]
fn achbit_boot_target(target: State<'_, LaunchTarget>) -> LaunchTarget {
    target.inner().clone()
}

#[tauri::command]
fn achbit_default_workspace_path() -> Option<String> {
    default_workspace_path().map(|path| path.to_string_lossy().to_string())
}

#[tauri::command]
fn achbit_host_startup_status(status: State<'_, HostStartupStatusStore>) -> HostStartupStatusV1 {
    status.read()
}

#[tauri::command(async)]
fn achbit_start_kernel_after_permission(
    app: tauri::AppHandle,
    target: State<'_, LaunchTarget>,
    host_tokens: State<'_, HostConnectionTokens>,
    processes: State<'_, HostProcessGroup>,
    status: State<'_, HostStartupStatusStore>,
) -> KernelStartResult {
    let current = start_host_processes(&app, &target, &host_tokens, &processes, &status);
    let _ = tauri::Emitter::emit_to(&app, "main", "achbit:host-startup-complete", ());
    let started = current.phase == "ready";
    KernelStartResult {
        started,
        blocked: current.phase == "blocked",
        message: current.message.clone(),
        status: current,
    }
}

#[tauri::command]
fn achbit_window_minimize(window: Window) -> Result<(), String> {
    window.minimize().map_err(|err| err.to_string())
}

#[tauri::command]
fn achbit_window_toggle_maximize(window: Window) -> Result<(), String> {
    if window.is_maximized().map_err(|err| err.to_string())? {
        window.unmaximize().map_err(|err| err.to_string())
    } else {
        window.maximize().map_err(|err| err.to_string())
    }
}

#[tauri::command]
fn achbit_window_close(window: Window) -> Result<(), String> {
    window.close().map_err(|err| err.to_string())
}

#[tauri::command]
async fn achbit_open_external_url(url: String) -> Result<(), String> {
    let url = tauri::Url::parse(&url).map_err(|error| error.to_string())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Only HTTP and HTTPS links can open in the system browser.".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        let mut command = Command::new("/usr/bin/open");
        #[cfg(target_os = "windows")]
        let mut command = {
            let mut command = Command::new("rundll32.exe");
            command.arg("url.dll,FileProtocolHandler");
            command
        };
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let mut command = Command::new("xdg-open");
        let output = command
            .arg(url.as_str())
            .output()
            .map_err(|error| format!("Failed to open the system browser: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Failed to open the system browser ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Export documents and rendered images only to the location selected in the native save panel.
#[tauri::command]
async fn achbit_save_document(
    window: tauri::WebviewWindow,
    filename: String,
    encoded: String,
) -> Result<(), String> {
    use base64::Engine;
    let filename = Path::new(&filename)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty() && !name.contains(['\\', '\0']))
        .ok_or("A document filename is required.")?
        .to_owned();
    let data = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| error.to_string())?;
    save_export(window, filename, data).await
}

#[tauri::command]
async fn achbit_save_plugin_text(
    window: tauri::WebviewWindow,
    filename: String,
    text: String,
) -> Result<(), String> {
    // A snapshot may expand when source text is JSON-escaped.
    let limit = match filename.as_str() {
        "SKILL.md" => 512 * 1024,
        "achbit-plugin-source.txt" => 4 * 1024 * 1024,
        _ => return Err("Unsupported plugin export.".into()),
    };
    if text.is_empty() || text.len() > limit {
        return Err("Invalid plugin export size.".into());
    }
    save_export(window, filename, text.into_bytes()).await
}

async fn save_export(
    window: tauri::WebviewWindow,
    filename: String,
    data: Vec<u8>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let selection = native_path_dialog::save_path(window.as_ref().window(), filename).await?;
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(not(target_os = "macos"))]
        let selection = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_file_name(&filename)
            .blocking_save_file()
            .map(|file| file.into_path().map_err(|error| error.to_string()))
            .transpose()?;
        if let Some(path) = selection {
            std::fs::write(path, data).map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn resolve_launch_target() -> std::io::Result<LaunchTarget> {
    let host = std::env::var("ACHBIT_HOST").unwrap_or_else(|_| DEFAULT_HOST.to_string());
    let explicit_port = match std::env::var("ACHBIT_PORT") {
        Ok(value) => Some(parse_port(&value)?),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, error)),
    };
    let mut target = select_launch_ports(host, explicit_port)?;
    target.ssh = ssh_gui::launch_target()?;
    if let Some(ssh) = &target.ssh {
        let resolved = ssh.resolve()?;
        target.ssh_endpoint = Some(resolved.endpoint);
        target.ssh_user = Some(resolved.user);
    }
    Ok(target)
}

fn select_launch_ports(host: String, explicit_port: Option<u16>) -> std::io::Result<LaunchTarget> {
    // Validate before OS name resolution: Windows accepts an empty bind host.
    if !is_loopback_host(&host) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Achbit desktop Host requires a loopback target",
        ));
    }
    // Hold the selected proxy port until the daemon port has been chosen.
    let (port, _proxy_listener) = match explicit_port {
        Some(port) if port != 0 => (port, None),
        _ => {
            let listener =
                match TcpListener::bind((host.as_str(), explicit_port.unwrap_or(DEFAULT_PORT))) {
                    Ok(listener) => listener,
                    Err(error)
                        if explicit_port.is_none()
                            && error.kind() == std::io::ErrorKind::AddrInUse =>
                    {
                        TcpListener::bind((host.as_str(), 0))?
                    }
                    Err(error) => return Err(error),
                };
            (listener.local_addr()?.port(), Some(listener))
        }
    };
    let daemon_listener = TcpListener::bind((host.as_str(), 0))?;
    let daemon_port = daemon_listener.local_addr()?.port();
    if daemon_port == port {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            format!("Host proxy and Kernel daemon selected the same port: {port}"),
        ));
    }
    Ok(LaunchTarget {
        host,
        port: port.to_string(),
        daemon_port: daemon_port.to_string(),
        ssh: None,
        ssh_endpoint: None,
        ssh_user: None,
    })
}

fn initialize_main_window(
    app: &tauri::App,
    target: &LaunchTarget,
    host_tokens: &HostConnectionTokens,
) -> Result<(), Box<dyn std::error::Error>> {
    let state = window_state::WindowState::load(
        runtime_locations()
            .user
            .data_dir
            .join("gui-window-state.json"),
    )?;
    app.manage(state);
    create_main_window(app, target, host_tokens)?;
    native_ui::install_menu(
        app.handle(),
        &native_ui::configured_language(&runtime_locations().user.config_dir)?,
    )?;
    app.on_menu_event(|app, event| {
        native_browser::tools_menu::selected(app, event.id().as_ref());
        desktop_pet::selected(app, event.id().as_ref());
        if event.id().as_ref() == "reload-interface" {
            let _ = tauri::Emitter::emit_to(app, "main", "achbit:reload-interface", ());
        }
    });
    Ok(())
}

fn create_main_window(
    app: &tauri::App,
    target: &LaunchTarget,
    host_tokens: &HostConnectionTokens,
) -> Result<(), Box<dyn std::error::Error>> {
    let geometry = app.state::<window_state::WindowState>().geometry();
    let boot_url = bundled_app_url("index.html")?;
    let initialization_script = host_bootstrap_script(target, host_tokens, false);
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(boot_url))
        .data_directory(ssh_gui::webview_directory(target))
        .initialization_script(initialization_script)
        .on_navigation(trusted_app_navigation)
        .title(if cfg!(feature = "debug-control") {
            "Achbit-Debug"
        } else {
            "Achbit"
        })
        .inner_size(geometry.width, geometry.height)
        .min_inner_size(1120.0, 720.0)
        .resizable(true)
        .visible(false);

    #[cfg(feature = "debug-control")]
    let builder = builder
        .initialization_script_for_all_frames(native_browser::debug::initialization_script());

    // Live completion events must remain consumable while the workbench is minimized.
    #[cfg(target_os = "macos")]
    let builder = builder
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        .decorations(true)
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .traffic_light_position(tauri::LogicalPosition::new(14.0, 12.0))
        .hidden_title(true)
        .shadow(true)
        .background_color(tauri::window::Color(245, 246, 247, 255));

    #[cfg(not(target_os = "macos"))]
    let builder = builder
        .decorations(false)
        .background_color(tauri::window::Color(245, 246, 247, 255));

    let window = builder.build()?;
    app.state::<window_state::WindowState>().restore(&window)?;
    Ok(())
}

fn host_bootstrap_script(
    target: &LaunchTarget,
    host_tokens: &HostConnectionTokens,
    preview: bool,
) -> String {
    let bootstrap = serde_json::json!({
        "schemaVersion":"achbit.host-ui-bootstrap", "host":target.host, "port":target.port.to_string(),
        "uiToken":host_tokens.ui_token(), "windowChrome":if cfg!(target_os="macos") && !preview {"nativeOverlay"} else {"custom"},
        "nativeConversationEvents": cfg!(target_os="macos") && !preview,
        "desktopPet": !preview,
        "remote": target.ssh.is_some(), "remoteLabel": target.ssh_endpoint
    });
    format!("Object.defineProperty(window,'__ACHBIT_HOST_BOOT__',{{value:Object.freeze({bootstrap}),writable:false,configurable:true}});")
}

fn bundled_app_url(asset: &str) -> Result<tauri::Url, String> {
    tauri::Url::parse(&format!("{APP_ASSET_ORIGIN}{asset}")).map_err(|error| error.to_string())
}

fn trusted_app_navigation(url: &tauri::Url) -> bool {
    url.as_str().starts_with(APP_ASSET_ORIGIN)
        // WKWebView also reports navigation inside the sandboxed document iframe.
        || (url.scheme() == "about" && matches!(url.path(), "srcdoc" | "blank"))
}

fn serve_bundled_asset(web_dir_name: &str, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let is_entry = matches!(request.uri().path(), "/" | "/index.html");
    if is_entry {
        achbit_host_connection::startup::timing("gui.index_begin");
    }
    let response = match resolve_asset_path(web_dir_name, request.uri().path()) {
        Ok(path) => match std::fs::read(&path) {
            Ok(bytes) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type_for_path(&path))
                .header(header::CACHE_CONTROL, "no-cache")
                .body(bytes)
                .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR)),
            Err(_) => text_response(StatusCode::NOT_FOUND, "asset not found"),
        },
        Err(message) => text_response(StatusCode::BAD_REQUEST, &message),
    };
    if is_entry {
        achbit_host_connection::startup::timing("gui.index_end");
    }
    response
}

fn resolve_asset_path(web_dir_name: &str, uri_path: &str) -> Result<PathBuf, String> {
    let web_root = runtime_locations()
        .client_dist
        .clone()
        .unwrap_or_else(|| runtime_locations().resources.join(web_dir_name));
    let requested = uri_path.trim_start_matches('/');
    let relative = if requested.is_empty() {
        "index.html"
    } else {
        requested
    };
    let relative_path = Path::new(relative);

    if relative_path
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err("invalid asset path".to_string());
    }

    Ok(web_root.join(relative_path))
}

fn text_response(status: StatusCode, body: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(body.as_bytes().to_vec())
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR))
}

fn empty_response(status: StatusCode) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .body(Vec::new())
        .expect("empty response should be valid")
}

fn content_type_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|path| parent_dir(&path))
}

fn parent_dir(path: &Path) -> Option<PathBuf> {
    path.parent().map(Path::to_path_buf)
}

fn kernel_binary_name() -> &'static str {
    if cfg!(windows) {
        "achbit-kernel.exe"
    } else {
        "achbit-kernel"
    }
}

fn host_web_binary_name() -> &'static str {
    if cfg!(windows) {
        "achbit-host-web.exe"
    } else {
        "achbit-host-web"
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host.trim(), "127.0.0.1" | "::1" | "localhost")
}

fn default_workspace_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ACHBIT_DEFAULT_WORKSPACE").map(PathBuf::from) {
        if path.is_dir() {
            return Some(path);
        }
    }
    None
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            let normalized = value.trim().to_ascii_lowercase();
            matches!(normalized.as_str(), "1" | "true" | "yes" | "on")
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests;
