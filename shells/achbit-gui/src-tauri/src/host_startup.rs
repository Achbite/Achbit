//! Starts the shared daemon and private proxy under one startup deadline.
use super::*;

pub(super) fn start_host_processes(
    app: &tauri::AppHandle,
    target: &LaunchTarget,
    host_tokens: &HostConnectionTokens,
    processes: &HostProcessGroup,
    status: &HostStartupStatusStore,
) -> HostStartupStatusV1 {
    let deadline = Instant::now() + startup::STARTUP_BUDGET;
    let attempt_id = startup_attempt_id();
    let Some(_startup_lease) = processes.begin_startup() else {
        if !processes.is_shutting_down() {
            return status.read();
        }
        return status.update(
            &attempt_id,
            "stopped",
            "shutdown",
            "host_startup_stopped",
            None,
            "Host startup was stopped because the application is closing.",
            false,
            false,
            None,
        );
    };
    if let Some(ssh) = &target.ssh {
        return ssh_gui::SshWindow {
            app,
            ssh,
            target,
            tokens: host_tokens,
            processes,
            status,
        }
        .connect(&attempt_id, false);
    }
    if env_truthy("ACHBIT_SHELL_CONNECT_ONLY") {
        let result = achbit_host_connection::HostClientLease::connect_until(
            &format!("http://{}:{}", target.host, target.daemon_port),
            host_tokens.daemon_token(),
            false,
            deadline,
        );
        return match result {
            Ok(lease) => {
                let mut state = processes
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if state.shutting_down {
                    drop(lease);
                    status.update(
                        &attempt_id,
                        "stopped",
                        "shutdown",
                        "host_startup_stopped",
                        None,
                        "Host connection was stopped because the application is closing.",
                        false,
                        false,
                        None,
                    )
                } else {
                    state.external_client = Some(lease);
                    status.update(
                        &attempt_id,
                        "external",
                        "connectOnly",
                        "host_startup_external",
                        None,
                        "Connected to the externally owned Host.",
                        false,
                        false,
                        None,
                    )
                }
            }
            Err(error) => status.update(
                &attempt_id,
                "failed",
                "connectOnly",
                "host_client_attach_failed",
                None,
                error.to_string(),
                true,
                false,
                None,
            ),
        };
    }

    // Retry may be requested while this shell still owns a surviving proxy or
    // daemon.  Reclaim only those exact children before checking ports; an
    // external listener is never terminated by this path.
    if let Err(error) = processes.reclaim_current(deadline) {
        return status.update(
            &attempt_id,
            "failed",
            "startAdmission",
            "host_startup_cleanup_failed",
            None,
            error.to_string(),
            false,
            false,
            None,
        );
    }
    achbit_host_connection::startup::timing("gui.start_admitted");
    let diagnostic = prepare_host_startup_diagnostics(&attempt_id).ok();
    let diagnostic_ref = diagnostic.as_ref().map(|value| value.reference.clone());
    status.update(
        &attempt_id,
        "starting",
        "startAdmission",
        "host_startup_starting",
        None,
        "Starting the managed Achbit Host.",
        true,
        false,
        diagnostic_ref.clone(),
    );

    match spawn_host_processes_if_available(
        target,
        host_tokens,
        processes,
        status,
        &attempt_id,
        diagnostic.as_ref(),
        deadline,
    ) {
        Ok(children) => {
            if !processes.install(children) {
                return status.update(
                    &attempt_id,
                    "stopped",
                    "shutdown",
                    "host_startup_stopped",
                    None,
                    "Host startup completed after application shutdown and was reclaimed.",
                    false,
                    false,
                    diagnostic_ref,
                );
            }
            status.update(
                &attempt_id,
                "ready",
                "ready",
                "host_startup_ready",
                None,
                "Achbit Host is ready.",
                false,
                true,
                diagnostic_ref,
            )
        }
        Err(failure) => {
            if processes.is_shutting_down() || failure.code == "host_startup_stopped" {
                status.update(
                    &attempt_id,
                    "stopped",
                    failure.stage,
                    failure.code,
                    failure.reason_code,
                    failure.message,
                    false,
                    false,
                    diagnostic_ref,
                )
            } else {
                status.update(
                    &attempt_id,
                    "failed",
                    failure.stage,
                    failure.code,
                    failure.reason_code,
                    failure.message,
                    failure.retryable,
                    false,
                    diagnostic_ref,
                )
            }
        }
    }
}

fn spawn_host_processes_if_available(
    target: &LaunchTarget,
    host_tokens: &HostConnectionTokens,
    processes: &HostProcessGroup,
    status: &HostStartupStatusStore,
    attempt_id: &str,
    diagnostic: Option<&HostDiagnosticAttempt>,
    deadline: Instant,
) -> Result<OwnedHostChildren, HostStartupFailure> {
    if processes.is_shutting_down() {
        return Err(startup_stopped_failure());
    }
    let _start_lock = acquire_kernel_start_lock(&target.host, &target.port)
        .map_err(|error| {
            startup_failure(
                "startAdmission",
                "host_startup_lock_failed",
                None,
                format!("Host startup lock failed: {error}"),
                true,
            )
        })?
        .ok_or_else(|| {
            startup_failure(
                "startAdmission",
                "host_startup_lock_unavailable",
                None,
                "Another Host startup attempt owns the startup lock.",
                true,
            )
        })?;
    status.update(
        attempt_id,
        "starting",
        "binaryResolution",
        "host_startup_resolving_binaries",
        None,
        "Resolving bundled Host binaries.",
        true,
        false,
        diagnostic.map(|value| value.reference.clone()),
    );
    let exe_dir = current_exe_dir().ok_or_else(|| {
        startup_failure(
            "binaryResolution",
            "host_startup_executable_directory_unavailable",
            None,
            "The desktop executable directory could not be resolved.",
            false,
        )
    })?;
    let daemon_path =
        configured_or_bundled_file("ACHBIT_KERNEL_DAEMON_BIN", &exe_dir, kernel_binary_name())
            .map_err(|error| {
                startup_failure(
                    "binaryResolution",
                    "host_startup_daemon_binary_missing",
                    None,
                    error.to_string(),
                    false,
                )
            })?;
    let proxy_path =
        configured_or_bundled_file("ACHBIT_HOST_WEB_BIN", &exe_dir, host_web_binary_name())
            .map_err(|error| {
                startup_failure(
                    "binaryResolution",
                    "host_startup_proxy_binary_missing",
                    None,
                    error.to_string(),
                    false,
                )
            })?;
    let daemon_dir = parent_dir(&daemon_path).unwrap_or_else(|| exe_dir.clone());
    let proxy_dir = parent_dir(&proxy_path).unwrap_or_else(|| exe_dir.clone());
    let data_root = runtime_locations().user.data_dir.clone();

    achbit_host_connection::startup::timing("gui.binaries");
    let shared_start_guard = achbit_host_connection::HostStartGuard::acquire_until(
        &data_root, deadline,
    )
    .map_err(|error| {
        startup_failure(
            "sharedHost",
            "host_connection_start_failed",
            None,
            error.to_string(),
            true,
        )
    })?;
    let data_root = data_root.canonicalize().map_err(|error| {
        startup_failure(
            "sharedHost",
            "host_data_root_invalid",
            None,
            error.to_string(),
            false,
        )
    })?;
    shared_start_guard
        .resume_force_quit_until(
            &data_root,
            deadline.min(Instant::now() + Duration::from_secs(5)),
        )
        .map_err(|error| {
            startup_failure(
                "sharedHost",
                "host_force_quit_cleanup_failed",
                None,
                error.to_string(),
                true,
            )
        })?;
    let shared = achbit_host_connection::LocalHostConnection::discover_until(&data_root, deadline)
        .map_err(|error| {
            startup_failure(
                "sharedHost",
                "host_connection_discovery_failed",
                None,
                error.to_string(),
                true,
            )
        })?;
    // A ready daemon outlives this shell. On retry its original port is still
    // occupied by that shared service; only ports we will bind are private.
    admit_private_host_ports_until(target, shared.is_some(), deadline)?;
    let proxy_host = target.host.clone();
    let mut target = target.clone();
    let mut host_tokens = host_tokens.clone();
    if let Some(connection) = shared.as_ref() {
        let address = connection.address().expect("validated Host address");
        target.host = address.ip().to_string();
        target.daemon_port = address.port().to_string();
        host_tokens.daemon = connection.shell_token().to_string();
        host_tokens.instance_id = connection.identity.instance_id.clone();
        processes.remember_for_quit(&data_root, connection, deadline);
    } else {
        // A retry can spawn a different daemon in the same desktop.
        host_tokens.instance_id =
            generate_local_identity(HOST_INSTANCE_ID_PREFIX, is_valid_host_instance_id).map_err(
                |error| {
                    startup_failure(
                        "daemonSpawn",
                        "host_instance_id_failed",
                        None,
                        error.to_string(),
                        true,
                    )
                },
            )?;
    }

    let web_dir = runtime_locations()
        .client_dist
        .clone()
        .unwrap_or_else(|| runtime_locations().resources.join(APP_ASSET_DIR));

    achbit_host_connection::startup::timing("gui.discovered");
    let (mut daemon, daemon_identity) = if let Some(connection) = shared {
        match authenticated_health_status_until(
            &target.host,
            &target.daemon_port,
            HOST_SHELL_TOKEN_HEADER,
            host_tokens.daemon_token(),
            deadline,
        ) {
            Ok(AuthenticatedHealthStatus::Ready) => {}
            Ok(AuthenticatedHealthStatus::Unavailable(error)) | Err(error) => {
                return Err(startup_failure(
                    "sharedHost",
                    "host_connection_health_failed",
                    None,
                    format!("The shared Host did not pass authenticated health: {error}"),
                    true,
                ))
            }
        }
        (None, connection.identity)
    } else {
        status.update(
            attempt_id,
            "starting",
            "daemonSpawn",
            "host_startup_spawning_daemon",
            None,
            "Starting the Kernel daemon.",
            true,
            false,
            diagnostic.map(|value| value.reference.clone()),
        );
        if processes.is_shutting_down() {
            return Err(startup_stopped_failure());
        }
        let mut daemon_command = Command::new(daemon_path);
        runtime_locations()
            .user
            .configure_child(&mut daemon_command);
        achbit_host_connection::configure_runtime_child(
            &mut daemon_command,
            &runtime_locations().resources,
        )
        .map_err(|error| {
            startup_failure(
                "daemonSpawn",
                "host_startup_runtime_path_invalid",
                None,
                error.to_string(),
                false,
            )
        })?;
        daemon_command
            .current_dir(&daemon_dir)
            .env("ACHBIT_HOST", &target.host)
            .env("ACHBIT_PORT", &target.daemon_port)
            .env_remove(HOST_UI_TOKEN_ENV)
            .env(HOST_SHELL_TOKEN_ENV, host_tokens.daemon_token())
            .env(achbit_host_connection::HOST_LIFETIME_ENV, "automatic")
            .env(HOST_INSTANCE_ID_ENV, host_tokens.instance_id())
            .stdin(Stdio::null());
        if let Err(error) = configure_process_capture(
            &mut daemon_command,
            diagnostic.map(|value| value.directory.as_path()),
            "daemon",
        ) {
            return Err(startup_failure(
                "daemonSpawn",
                "host_startup_log_capture_failed",
                None,
                error.to_string(),
                true,
            ));
        }

        achbit_host_connection::startup::timing("gui.daemon_start");
        let (daemon, daemon_identity) = start_gui_component(
            &mut daemon_command,
            &target.host,
            &target.daemon_port,
            KERNEL_DAEMON_SERVICE,
            host_tokens.instance_id(),
            HOST_SHELL_TOKEN_HEADER,
            host_tokens.daemon_token(),
            processes,
            deadline,
            diagnostic,
        )?;

        achbit_host_connection::startup::timing("gui.daemon_ready");
        (Some(daemon), daemon_identity)
    };

    if let Err(message) = register_native_browser_until(
        &target.host,
        &target.daemon_port,
        host_tokens.daemon_token(),
        &host_tokens.browser_instance_id,
        &host_tokens.browser_endpoint,
        &host_tokens.browser_token,
        false,
        deadline,
    ) {
        eprintln!("[native-browser] {message}");
    } else if let Ok(mut registration) = host_tokens.browser_registration.lock() {
        *registration = Some((
            target.host.clone(),
            target.daemon_port.clone(),
            host_tokens.daemon.clone(),
            host_tokens.browser_endpoint.clone(),
        ));
    }
    status.update(
        attempt_id,
        "starting",
        "proxySpawn",
        "host_startup_spawning_proxy",
        None,
        "Starting the Host UI proxy.",
        true,
        true,
        diagnostic.map(|value| value.reference.clone()),
    );
    if processes.is_shutting_down() {
        return Err(cleanup_startup_daemon(
            &mut daemon,
            deadline,
            startup_stopped_failure(),
        ));
    }
    let mut proxy_command = Command::new(proxy_path);
    proxy_command
        .current_dir(&proxy_dir)
        .env("ACHBIT_HOST", &proxy_host)
        .env("ACHBIT_PORT", &target.port)
        .env("ACHBIT_DAEMON_HOST", &target.host)
        .env("ACHBIT_DAEMON_PORT", &target.daemon_port)
        .env("ACHBIT_HOST_WEB_SPAWN_DAEMON", "0")
        .env("ACHBIT_CLIENT_DIST", web_dir)
        .env(HOST_UI_TOKEN_ENV, host_tokens.ui_token())
        .env(HOST_SHELL_TOKEN_ENV, host_tokens.daemon_token())
        .env(achbit_host_connection::HOST_LIFETIME_ENV, "automatic")
        .env(HOST_INSTANCE_ID_ENV, host_tokens.instance_id())
        .stdin(Stdio::piped());
    if let Err(error) = configure_process_capture(
        &mut proxy_command,
        diagnostic.map(|value| value.directory.as_path()),
        "proxy",
    ) {
        return Err(cleanup_startup_daemon(
            &mut daemon,
            deadline,
            startup_failure(
                "proxySpawn",
                "host_startup_log_capture_failed",
                None,
                error.to_string(),
                false,
            ),
        ));
    }
    achbit_host_connection::startup::timing("gui.proxy_start");
    let (proxy, _) = match start_gui_component(
        &mut proxy_command,
        &proxy_host,
        &target.port,
        "achbit-host-web",
        host_tokens.instance_id(),
        HOST_UI_TOKEN_HEADER,
        host_tokens.ui_token(),
        processes,
        deadline,
        diagnostic,
    ) {
        Ok(ready) => ready,
        Err(failure) => return Err(cleanup_startup_daemon(&mut daemon, deadline, failure)),
    };
    achbit_host_connection::startup::timing("gui.proxy_ready");
    let mut children = OwnedHostChildren {
        daemon,
        start_guard: Some(shared_start_guard),
        proxy,
        daemon_host: target.host.clone(),
        daemon_port: target.daemon_port.clone(),
        daemon_token: host_tokens.daemon_token().to_string(),
        daemon_identity,
        client_lease: None,
    };
    if let Err(error) = children.attach_desktop_until(deadline) {
        let mut failure = startup_failure(
            "sharedHost",
            "host_client_attach_failed",
            None,
            error.to_string(),
            false,
        );
        if let Err(error) = terminate_owned_process_tree_until(&mut children.proxy, deadline) {
            failure
                .message
                .push_str(&format!("; proxy cleanup failed: {error}"));
        }
        return Err(cleanup_startup_daemon(
            &mut children.daemon,
            deadline,
            failure,
        ));
    }
    Ok(children)
}

fn configured_or_bundled_file(
    environment_key: &str,
    exe_dir: &Path,
    bundled_name: &str,
) -> std::io::Result<PathBuf> {
    let path = achbit_host_connection::configured_path(environment_key)?
        .unwrap_or_else(|| exe_dir.join(bundled_name));
    if !path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "Host binary {environment_key} is unavailable: {}",
                path.display()
            ),
        ));
    }
    Ok(path)
}

pub(super) fn startup_mode() -> &'static str {
    if env_truthy("ACHBIT_SHELL_CONNECT_ONLY") {
        "connectOnly"
    } else {
        "managed"
    }
}

pub(super) fn startup_timestamp() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .unwrap_or_else(|_| "0".to_string())
}

pub(super) fn startup_attempt_id() -> String {
    let mut entropy = [0_u8; 12];
    if getrandom::fill(&mut entropy).is_err() {
        return format!("host-startup-{}", startup_timestamp());
    }
    let mut encoded = String::with_capacity(entropy.len() * 2);
    for byte in entropy {
        use std::fmt::Write as _;
        let _ = write!(encoded, "{byte:02x}");
    }
    format!("host-startup-{encoded}")
}

fn startup_failure(
    stage: &'static str,
    code: &'static str,
    reason_code: Option<String>,
    message: impl Into<String>,
    retryable: bool,
) -> HostStartupFailure {
    HostStartupFailure {
        stage,
        code,
        reason_code,
        message: message.into(),
        retryable,
    }
}

fn startup_stopped_failure() -> HostStartupFailure {
    startup_failure(
        "shutdown",
        "host_startup_stopped",
        None,
        "Host startup was stopped because the application is closing.",
        false,
    )
}

fn prepare_host_startup_diagnostics(attempt_id: &str) -> std::io::Result<HostDiagnosticAttempt> {
    let root = runtime_locations().user.log_dir.join("host-startup");
    let directory = root.join(attempt_id);
    std::fs::create_dir_all(&directory)?;
    set_private_directory_permissions(&root)?;
    set_private_directory_permissions(&directory)?;
    Ok(HostDiagnosticAttempt {
        directory,
        reference: format!("host-startup/{attempt_id}"),
    })
}

fn set_private_directory_permissions(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn set_private_file_permissions(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(super) fn configure_process_capture(
    command: &mut Command,
    directory: Option<&Path>,
    process_name: &str,
) -> std::io::Result<()> {
    if let Some(directory) = directory {
        command
            .stdout(Stdio::from(private_log_file(
                &directory.join(format!("{process_name}.stdout.log")),
            )?))
            .stderr(Stdio::from(private_log_file(
                &directory.join(format!("{process_name}.stderr.log")),
            )?));
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }
    Ok(())
}

fn private_log_file(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new().create_new(true).write(true).open(path)?;
    set_private_file_permissions(path)?;
    Ok(file)
}

fn acquire_kernel_start_lock(
    host: &str,
    port: &str,
) -> std::io::Result<Option<achbit_host_connection::HostStartGuard>> {
    achbit_host_connection::HostStartGuard::try_acquire_port(
        &runtime_locations().user.temp_dir,
        host,
        port,
    )
}

fn cleanup_startup_daemon(
    daemon: &mut Option<OwnedHostProcess>,
    deadline: Instant,
    mut failure: HostStartupFailure,
) -> HostStartupFailure {
    if let Some(mut daemon) = daemon.take() {
        if let Err(error) = terminate_owned_process_tree_until(&mut daemon, deadline) {
            failure
                .message
                .push_str(&format!("; daemon cleanup failed: {error}"));
        }
    }
    failure
}

pub(super) fn start_gui_component(
    command: &mut Command,
    host: &str,
    port: &str,
    service: &str,
    instance_id: &str,
    token_header: &str,
    token: &str,
    processes: &HostProcessGroup,
    deadline: Instant,
    diagnostic: Option<&HostDiagnosticAttempt>,
) -> Result<(OwnedHostProcess, HostProcessIdentity), HostStartupFailure> {
    let (stage, code, process_name) = if service == KERNEL_DAEMON_SERVICE {
        ("daemonIdentity", "host_startup_daemon_failed", "daemon")
    } else {
        ("proxyIdentity", "host_startup_proxy_failed", "proxy")
    };
    startup::start_owned_ready(command, deadline, |process, probe_deadline| {
        if processes.is_shutting_down() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Host startup was cancelled",
            ));
        }
        let identity = matching_public_identity(
            host,
            port,
            service,
            instance_id,
            process.child.id(),
            probe_deadline,
        )?;
        match authenticated_health_status_until(host, port, token_header, token, probe_deadline)? {
            AuthenticatedHealthStatus::Ready => Ok(identity),
            AuthenticatedHealthStatus::Unavailable(error) => Err(error),
        }
    })
    .map_err(|error| {
        let mut message = format!("{service} startup failed: {error}");
        if let Some(diagnostic) = diagnostic {
            message.push_str(&format!(
                "\nStartup log: {}/{process_name}.stderr.log",
                diagnostic.reference
            ));
            match read_startup_log_tail(
                &diagnostic
                    .directory
                    .join(format!("{process_name}.stderr.log")),
            ) {
                Ok(tail) if !tail.trim().is_empty() => {
                    message.push_str("\n\n");
                    message.push_str(tail.trim());
                }
                Ok(_) => {}
                Err(error) => message.push_str(&format!("\nCould not read startup log: {error}")),
            }
        }
        startup_failure(stage, code, None, message, false)
    })
}

fn read_startup_log_tail(path: &Path) -> std::io::Result<String> {
    const LIMIT: u64 = 4096;
    let mut file = File::open(path)?;
    let offset = file.metadata()?.len().saturating_sub(LIMIT);
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(LIMIT).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(if offset > 0 {
        format!("…\n{text}")
    } else {
        text.into_owned()
    })
}

fn matching_public_identity(
    host: &str,
    port: &str,
    expected_service: &str,
    expected_instance_id: &str,
    expected_pid: u32,
    deadline: Instant,
) -> std::io::Result<HostProcessIdentity> {
    let request = http_request(host, port, "GET", "/api/host/identity", &[]);
    let identity = request_loopback_json_until::<HostApiEnvelope<HostProcessIdentity>>(
        host, port, &request, deadline,
    )?
    .into_data()?;
    if identity.service == expected_service
        && identity.instance_id == expected_instance_id
        && identity.pid == expected_pid
    {
        Ok(identity)
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!(
            "Host identity mismatch: expected {expected_service} / {expected_instance_id} / PID {expected_pid}, received {} / {} / PID {}",
            identity.service, identity.instance_id, identity.pid)))
    }
}

#[derive(Debug)]
pub(super) enum AuthenticatedHealthStatus {
    Ready,
    Unavailable(std::io::Error),
}

#[cfg(test)]
pub(super) fn authenticated_health_status(
    host: &str,
    port: &str,
    token_header: &str,
    token: &str,
) -> std::io::Result<AuthenticatedHealthStatus> {
    authenticated_health_status_until(
        host,
        port,
        token_header,
        token,
        Instant::now() + Duration::from_millis(500),
    )
}

fn authenticated_health_status_until(
    host: &str,
    port: &str,
    token_header: &str,
    token: &str,
    deadline: Instant,
) -> std::io::Result<AuthenticatedHealthStatus> {
    let request = http_request(
        host,
        port,
        "GET",
        "/api/host/readiness",
        &[(token_header, token)],
    );
    let envelope = match request_loopback_json_until::<HostApiEnvelope<HostHealthData>>(
        host, port, &request, deadline,
    ) {
        Ok(envelope) => envelope,
        Err(error) if startup::transport_pending(&error) => {
            return Ok(AuthenticatedHealthStatus::Unavailable(error))
        }
        Err(error) => return Err(error),
    };
    let data = envelope.into_data()?;
    if data.ok && data.status == "ok" {
        return Ok(AuthenticatedHealthStatus::Ready);
    }
    Err(std::io::Error::other(format!(
        "Host health failed: ok={}, status={}",
        data.ok, data.status
    )))
}

pub(super) fn http_request(
    host: &str,
    port: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> String {
    let token = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {token}\r\n");
    for (name, value) in headers {
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    request.push_str("Content-Length: 0\r\nConnection: close\r\n\r\n");
    request
}

pub(super) fn register_native_browser(
    host: &str,
    port: &str,
    token: &str,
    id: &str,
    endpoint: &str,
    callback_token: &str,
    remove: bool,
) -> Result<(), String> {
    register_native_browser_until(
        host,
        port,
        token,
        id,
        endpoint,
        callback_token,
        remove,
        Instant::now() + Duration::from_secs(6),
    )
}

fn register_native_browser_until(
    host: &str,
    port: &str,
    token: &str,
    id: &str,
    endpoint: &str,
    callback_token: &str,
    remove: bool,
    deadline: Instant,
) -> Result<(), String> {
    let body=serde_json::json!({"hostInstanceId":id,"endpoint":endpoint,"callbackToken":callback_token,"remove":remove}).to_string();
    let request = http_request(
        host,
        port,
        "POST",
        "/api/host/native-browser",
        &[
            (HOST_SHELL_TOKEN_HEADER, token),
            ("Content-Type", "application/json"),
        ],
    )
    .replace(
        "Content-Length: 0",
        &format!("Content-Length: {}", body.len()),
    ) + &body;
    let response: serde_json::Value =
        request_loopback_json_until(host, port, &request, deadline)
            .map_err(|error| format!("Native browser registration connection failed: {error}"))?;
    if response["ok"] == true {
        Ok(())
    } else {
        Err(response["message"]
            .as_str()
            .unwrap_or("Native browser registration failed.")
            .into())
    }
}

#[cfg(test)]
pub(super) fn admit_private_host_ports(
    target: &LaunchTarget,
    reuse_daemon: bool,
) -> Result<(), HostStartupFailure> {
    admit_private_host_ports_until(
        target,
        reuse_daemon,
        Instant::now() + startup::STARTUP_BUDGET,
    )
}

fn admit_private_host_ports_until(
    target: &LaunchTarget,
    reuse_daemon: bool,
    deadline: Instant,
) -> Result<(), HostStartupFailure> {
    let probe = |port: &str| {
        let timeout = startup::remaining(deadline)
            .map_err(|error| {
                startup_failure(
                    "startAdmission",
                    "host_startup_deadline",
                    None,
                    error.to_string(),
                    false,
                )
            })?
            .min(Duration::from_millis(180));
        let result = match connect_loopback(&target.host, port, timeout) {
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        };
        result.map_err(|error| {
            startup_failure(
                "startAdmission",
                "host_startup_port_probe_failed",
                None,
                error.to_string(),
                true,
            )
        })
    };
    let unavailable = if probe(&target.port)? {
        Some(("Host proxy", &target.port))
    } else if !reuse_daemon && probe(&target.daemon_port)? {
        Some(("Kernel daemon", &target.daemon_port))
    } else {
        None
    };
    if let Some((service, port)) = unavailable {
        return Err(startup_failure(
            "startAdmission",
            "host_startup_port_in_use",
            None,
            format!(
                "The {service} port {}:{port} is already in use.",
                target.host
            ),
            true,
        ));
    }
    Ok(())
}
