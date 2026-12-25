use super::*;
use std::net::TcpStream;

#[test]
fn launch_ports_are_distinct_and_invalid_bind_addresses_are_errors() {
    let target = select_launch_ports("127.0.0.1".into(), Some(0)).unwrap();
    assert_ne!(target.port, "0");
    assert_ne!(target.port, target.daemon_port);
    assert!(select_launch_ports("".into(), Some(0)).is_err());
}

#[test]
fn authenticated_health_preserves_the_daemon_failure() {
    use std::io::Write;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"ok\":false,\"error\":\"session_service_unavailable\",\"message\":\"bridge exited: original failure\"}").unwrap();
    });
    let error =
        authenticated_health_status("127.0.0.1", &port, HOST_SHELL_TOKEN_HEADER, "test-token")
            .unwrap_err();
    server.join().unwrap();
    assert_eq!(
        error.to_string(),
        "session_service_unavailable: bridge exited: original failure"
    );
}

#[test]
fn retry_only_requires_ports_for_processes_it_will_start() {
    let daemon = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let proxy = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let target = LaunchTarget {
        host: "127.0.0.1".into(),
        port: proxy.local_addr().unwrap().port().to_string(),
        daemon_port: daemon.local_addr().unwrap().port().to_string(),
        ssh: None,
        ssh_endpoint: None,
        ssh_user: None,
    };
    let occupied_proxy = admit_private_host_ports(&target, true).unwrap_err();
    assert_eq!(occupied_proxy.code, "host_startup_port_in_use");
    assert!(occupied_proxy.message.contains("Host proxy"));
    // Drain the successful probe before releasing its listener and reusing the port.
    drop(proxy.accept().unwrap());
    drop(proxy);
    admit_private_host_ports(&target, true)
        .unwrap_or_else(|error| panic!("{}: {}", error.code, error.message));
    let occupied_daemon = admit_private_host_ports(&target, false).unwrap_err();
    assert_eq!(occupied_daemon.code, "host_startup_port_in_use");
    assert!(occupied_daemon.message.contains("Kernel daemon"));
    assert!(TcpStream::connect(daemon.local_addr().unwrap()).is_ok());
}

#[cfg(unix)]
#[test]
fn identity_wait_preserves_process_exit_and_original_startup_error() {
    let directory = std::env::temp_dir().join(format!(
        "achbit-startup-diagnostic-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    std::fs::create_dir(&directory).unwrap();
    let diagnostic = HostDiagnosticAttempt {
        directory: directory.clone(),
        reference: "host-startup/test-attempt".into(),
    };
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        "printf '%s\\n' 'session_store_event_schema_mismatch: original error' >&2; exit 17",
    ]);
    configure_process_capture(&mut command, Some(&directory), "daemon").unwrap();
    // Keep a valid address reserved but never answer the readiness probe. The
    // failing child owns the diagnostic; a connect to port zero is invalid on macOS.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let failure = start_gui_component(
        &mut command,
        "127.0.0.1",
        &port,
        KERNEL_DAEMON_SERVICE,
        "test-instance",
        HOST_SHELL_TOKEN_HEADER,
        "test-token",
        &HostProcessGroup::new(None),
        Instant::now() + Duration::from_secs(2),
        Some(&diagnostic),
    )
    .err()
    .unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    assert_eq!(failure.stage, "daemonIdentity");
    assert_eq!(failure.code, "host_startup_daemon_failed");
    assert!(
        failure.message.contains("exit status: 17"),
        "{}",
        failure.message
    );
    assert!(failure
        .message
        .contains("session_store_event_schema_mismatch: original error"));
    assert!(failure
        .message
        .contains("host-startup/test-attempt/daemon.stderr.log"));
}

#[cfg(unix)]
fn sleeping_owned_host_process() -> OwnedHostProcess {
    let mut command = Command::new("/bin/sleep");
    command.arg("30");
    spawn_owned_host_process(&mut command).expect("spawn owned test process")
}

#[cfg(unix)]
fn process_exists(pid: u32) -> bool {
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[cfg(unix)]
#[test]
fn closing_shell_reclaims_private_proxy_and_leaves_shared_daemon_alive() {
    let mut shared_daemon = sleeping_owned_host_process();
    let daemon_pid = shared_daemon.child.id();
    let proxy = sleeping_owned_host_process();
    let proxy_pid = proxy.child.id();
    let processes = HostProcessGroup::new(None);
    let installed = processes.install(OwnedHostChildren {
        client_lease: None,
        daemon: None,
        start_guard: None,
        proxy,
        daemon_host: "127.0.0.1".into(),
        daemon_port: "0".into(),
        daemon_token: "test-token".into(),
        daemon_identity: HostProcessIdentity {
            service: KERNEL_DAEMON_SERVICE.into(),
            instance_id: format!("{HOST_INSTANCE_ID_PREFIX}test"),
            pid: daemon_pid,
            address: "127.0.0.1:0".into(),
        },
    });
    processes.detach();
    let proxy_alive = process_exists(proxy_pid);
    let shared_alive = process_exists(daemon_pid);
    terminate_owned_process_tree(&mut shared_daemon);
    assert!(installed);
    assert!(!proxy_alive);
    assert!(shared_alive);
}

#[test]
fn application_shutdown_latches_before_late_startup_can_install_children() {
    let processes = HostProcessGroup::new(None);
    assert!(!processes.is_shutting_down());

    processes.detach();

    assert!(processes.is_shutting_down());
}

#[cfg(unix)]
#[test]
fn application_shutdown_rejects_and_reclaims_late_host_children() {
    let processes = HostProcessGroup::new(None);
    processes.detach();

    let daemon = sleeping_owned_host_process();
    let proxy = sleeping_owned_host_process();
    let daemon_pid = daemon.child.id();
    let proxy_pid = proxy.child.id();
    let children = OwnedHostChildren {
        client_lease: None,
        daemon: Some(daemon),
        start_guard: None,
        proxy,
        daemon_host: "127.0.0.1".to_string(),
        daemon_port: "0".to_string(),
        daemon_token: "test-token".to_string(),
        daemon_identity: HostProcessIdentity {
            service: KERNEL_DAEMON_SERVICE.to_string(),
            instance_id: format!("{HOST_INSTANCE_ID_PREFIX}test"),
            pid: daemon_pid,
            address: "127.0.0.1:0".to_string(),
        },
    };

    assert!(process_exists(daemon_pid));
    assert!(process_exists(proxy_pid));
    assert!(!processes.install(children));
    assert!(!process_exists(daemon_pid));
    assert!(!process_exists(proxy_pid));
}

#[cfg(unix)]
#[test]
fn retry_reclaim_does_not_latch_application_shutdown() {
    let mut external_daemon = sleeping_owned_host_process();
    let daemon_pid = external_daemon.child.id();
    let proxy = sleeping_owned_host_process();
    let proxy_pid = proxy.child.id();
    let processes = HostProcessGroup::new(Some(OwnedHostChildren {
        client_lease: None,
        daemon: None,
        start_guard: None,
        proxy,
        daemon_host: "127.0.0.1".into(),
        daemon_port: "0".into(),
        daemon_token: "test-token".into(),
        daemon_identity: HostProcessIdentity {
            service: KERNEL_DAEMON_SERVICE.into(),
            instance_id: format!("{HOST_INSTANCE_ID_PREFIX}test"),
            pid: daemon_pid,
            address: "http://127.0.0.1:0".into(),
        },
    }));
    let result = processes.reclaim_current(Instant::now() + startup::STARTUP_BUDGET);
    let external_alive = process_exists(daemon_pid);
    let proxy_alive = process_exists(proxy_pid);
    terminate_owned_process_tree_until(
        &mut external_daemon,
        Instant::now() + Duration::from_secs(1),
    )
    .unwrap();
    result.unwrap();
    assert!(external_alive, "retry must leave the external daemon alive");
    assert!(!proxy_alive, "retry must reap the old private proxy");
    assert!(!processes.is_shutting_down());
}

#[test]
fn application_shutdown_waits_for_every_active_startup_lease() {
    let processes = std::sync::Arc::new(HostProcessGroup::new(None));
    let startup_processes = std::sync::Arc::clone(&processes);
    let startup_finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let startup_finished_by_thread = std::sync::Arc::clone(&startup_finished);
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let startup_thread = std::thread::spawn(move || {
        let _startup_lease = startup_processes
            .begin_startup()
            .expect("startup is admitted before application shutdown");
        started_tx.send(()).expect("report admitted startup");
        while !startup_processes.is_shutting_down() {
            std::thread::yield_now();
        }
        startup_finished_by_thread.store(true, std::sync::atomic::Ordering::Release);
    });
    started_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("startup lease is active");

    processes.detach();

    assert!(startup_finished.load(std::sync::atomic::Ordering::Acquire));
    startup_thread.join().expect("startup thread exits");
}
