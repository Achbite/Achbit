use super::*;
use achbit_host_connection::ssh::{SshGuiConnection, SshTarget};
use std::hash::{Hash, Hasher};

const TARGET_ENV: &str = "ACHBIT_GUI_SSH_TARGET";

pub(super) fn launch_target() -> std::io::Result<Option<SshTarget>> {
    if std::env::args().any(|arg| arg == "--local") {
        return Ok(None);
    }
    if let Ok(value) = std::env::var(TARGET_ENV) {
        let target: SshTarget = serde_json::from_str(&value).map_err(std::io::Error::other)?;
        target.validate()?;
        return Ok(Some(target));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(index) = args.iter().position(|arg| arg == "--ssh") else {
        return Ok(None);
    };
    let destination = args
        .get(index + 1)
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| std::io::Error::other("--ssh requires user@host or an SSH config alias"))?
        .clone();
    let value = |name: &str| -> std::io::Result<Option<String>> {
        args.iter()
            .position(|arg| arg == name)
            .map(|index| {
                args.get(index + 1)
                    .filter(|value| !value.starts_with('-'))
                    .cloned()
                    .ok_or_else(|| std::io::Error::other(format!("{name} requires a value")))
            })
            .transpose()
    };
    let target = SshTarget {
        destination,
        port: value("--ssh-port")?
            .map(|port| port.parse())
            .transpose()
            .map_err(std::io::Error::other)?,
        identity_file: value("--ssh-identity")?.map(PathBuf::from),
        config_file: value("--ssh-config")?.map(PathBuf::from),
        cli_path: value("--remote-cli")?.unwrap_or_else(|| "achbit-cli".into()),
        user_root: value("--remote-user-root")?,
        remote_shell: value("--remote-shell")?
            .map(|value| value.parse())
            .transpose()?
            .unwrap_or_default(),
    };
    target.validate()?;
    Ok(Some(target))
}

pub(super) fn webview_directory(target: &LaunchTarget) -> PathBuf {
    let root = runtime_locations().user.cache_dir.join("webview");
    match &target.ssh {
        None => root,
        Some(target) => {
            let mut key = std::collections::hash_map::DefaultHasher::new();
            // Browser preferences are scoped to the remote profile, never to a
            // transient tunnel port or to another machine's Session identifiers.
            target.destination.hash(&mut key);
            target.port.hash(&mut key);
            target.user_root.hash(&mut key);
            root.join(format!("ssh-{:016x}", key.finish()))
        }
    }
}

fn spawn_window(target: Option<&SshTarget>) -> Result<(), String> {
    let log = File::create(runtime_locations().user.log_dir.join(format!(
        "ssh-window-{}.log",
        startup_timestamp().replace(':', "-")
    )))
    .map_err(|error| error.to_string())?;
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    if let Some(target) = target {
        target.validate().map_err(|error| error.to_string())?;
        command.env(
            TARGET_ENV,
            serde_json::to_string(target).map_err(|error| error.to_string())?,
        );
    } else {
        command.env_remove(TARGET_ENV).arg("--local");
    }
    command
        .env_remove("ACHBIT_GUI_SSH_RECEIPT")
        .env_remove("ACHBIT_PORT")
        .env_remove("ACHBIT_SHELL_CONNECT_ONLY")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|error| error.to_string())?)
        .stderr(log);
    achbit_host_connection::process::spawn_independent_shell(&mut command)
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub(super) fn achbit_connect_ssh(app: tauri::AppHandle, target: SshTarget) -> Result<(), String> {
    // Replace the current shell with a clean process/renderer for this target.
    // Its bootstrap and API origin remain immutable through every GUI refresh.
    spawn_window(Some(&target))?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub(super) fn achbit_open_local() -> Result<(), String> {
    spawn_window(None)
}

pub(super) struct SshWindow<'a> {
    pub app: &'a tauri::AppHandle,
    pub ssh: &'a SshTarget,
    pub target: &'a LaunchTarget,
    pub tokens: &'a HostConnectionTokens,
    pub processes: &'a HostProcessGroup,
    pub status: &'a HostStartupStatusStore,
}

impl SshWindow<'_> {
    fn wait_while_open(&self, delay: Duration) -> bool {
        let state = self
            .processes
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (state, _) = self
            .processes
            .startup_idle
            .wait_timeout_while(state, delay, |s| !s.shutting_down)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !state.shutting_down
    }

    /// One owner for the window's bridge and forwarding process, independent
    /// of WebView reloads. An initial failure or exhausted retry leaves no pair
    /// to monitor until the user explicitly connects again.
    pub(super) fn monitor(&self) {
        while self.wait_while_open(Duration::from_millis(500)) {
            let lease = {
                let mut state = self
                    .processes
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if state.shutting_down || state.active_startups != 0 {
                    continue;
                }
                let Some(connection) = state.ssh.as_mut() else {
                    continue;
                };
                let Err(error) = connection.check() else {
                    continue;
                };
                eprintln!("SSH transport lost: {error}");
                // Claim recovery under the same lock as the failed check. A
                // concurrent manual connect cannot replace the pair in between.
                state.active_startups += 1;
                HostStartupLease {
                    processes: self.processes,
                }
            };
            self.connect(&startup_attempt_id(), true);
            drop(lease);
            self.notify();
        }
    }

    fn notify(&self) {
        let _ = tauri::Emitter::emit_to(self.app, "main", "achbit:host-startup-complete", ());
    }

    fn attach(&self, log_path: &std::path::Path, allow_prompt: bool) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind};
        let resolved = self.ssh.resolve()?;
        resolved.verify_destination(
            self.target.ssh_user.as_deref(),
            self.target.ssh_endpoint.as_deref(),
        )?;
        let authentication = ssh_auth::Broker::new(self.app, &resolved, allow_prompt)?;
        if self.processes.is_shutting_down() {
            return Err(Error::new(ErrorKind::Interrupted, "SSH window closed"));
        }
        let connection = SshGuiConnection::connect(
            self.ssh,
            &resolved,
            self.target.port.parse().map_err(Error::other)?,
            self.tokens.ui_token(),
            log_path,
            Some(&authentication.authentication),
        )
        .map_err(|error| {
            if !allow_prompt
                && authentication
                    .authentication
                    .cancelled
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                Error::new(
                    ErrorKind::PermissionDenied,
                    format!("SSH authentication needs manual confirmation: {error}"),
                )
            } else {
                error
            }
        })?;
        authentication.save_verified_credentials()?;
        let mut state = self
            .processes
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.shutting_down {
            return Err(Error::new(ErrorKind::Interrupted, "SSH window closed"));
        }
        state.ssh = Some(connection);
        Ok(())
    }

    pub(super) fn connect(&self, attempt: &str, automatic: bool) -> HostStartupStatusV1 {
        let log_path = runtime_locations()
            .user
            .log_dir
            .join(format!("ssh-{attempt}.log"));
        self.status.update(
            attempt,
            "starting",
            "ssh",
            if automatic {
                "host_ssh_reconnecting"
            } else {
                "host_ssh_connecting"
            },
            None,
            format!("Connecting to {}", self.ssh.destination),
            false,
            true,
            Some(log_path.display().to_string()),
        );
        if automatic {
            self.notify();
        }
        let result = self
            .processes
            .reclaim_current(Instant::now() + Duration::from_secs(5))
            .and_then(|()| {
                if automatic {
                    achbit_host_connection::ssh::reconnect(
                        |delay| self.wait_while_open(delay),
                        || self.attach(&log_path, false),
                    )
                } else {
                    self.attach(&log_path, true)
                }
            });
        let status = match result {
            Ok(()) => self.status.update(
                attempt,
                "ready",
                "ssh",
                "host_startup_ready",
                None,
                format!("Connected to {}", self.ssh.destination),
                true,
                true,
                Some(log_path.display().to_string()),
            ),
            Err(error) => self.status.update(
                attempt,
                "failed",
                "ssh",
                if automatic {
                    "host_ssh_disconnected"
                } else {
                    "host_ssh_connect_failed"
                },
                None,
                error.to_string(),
                true,
                false,
                Some(log_path.display().to_string()),
            ),
        };
        if !automatic {
            write_startup_receipt(
                status.phase == "ready",
                &status.message,
                self.target.ssh_endpoint.as_deref(),
            );
        }
        status
    }
}

pub(super) fn write_startup_receipt(ok: bool, message: &str, endpoint: Option<&str>) {
    let Some(path) = std::env::var_os("ACHBIT_GUI_SSH_RECEIPT").map(PathBuf::from) else {
        return;
    };
    if !path.is_file() {
        return;
    }
    let result = (|| -> std::io::Result<()> {
        let temporary = path.with_extension("pending");
        std::fs::write(
            &temporary,
            serde_json::to_vec(&serde_json::json!({
                "ok":ok, "state":if ok { "connected" } else { "failed" },
                "pid":std::process::id(), "endpoint":endpoint, "message":message
            }))?,
        )?;
        std::fs::rename(temporary, path)
    })();
    if let Err(error) = result {
        eprintln!("SSH connection receipt: {error}");
    }
}
