#![cfg(unix)]

use super::*;
use achbit_kernel_abi::{
    HostProcessIdentity, HOST_INSTANCE_ID_PREFIX, HOST_SHELL_TOKEN_PREFIX, KERNEL_DAEMON_SERVICE,
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
    os::unix::fs::{symlink, PermissionsExt},
    process::{Child, Command},
    thread,
    time::Duration,
};
use tempfile::TempDir;

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

struct Host {
    root: TempDir,
    child: Child,
    connection: LocalHostConnection,
    listener: TcpListener,
}

impl Host {
    fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("achbit-kernel");
        fs::copy("/bin/sleep", &executable).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let child = Command::new(executable).arg("60").spawn().unwrap();
        let connection = LocalHostConnection::new(
            HostProcessIdentity {
                service: KERNEL_DAEMON_SERVICE.into(),
                instance_id: format!("{HOST_INSTANCE_ID_PREFIX}{}", "01".repeat(32)),
                pid: child.id(),
                address: format!("http://{}", listener.local_addr().unwrap()),
            },
            format!("{HOST_SHELL_TOKEN_PREFIX}{}", "02".repeat(32)),
        )
        .unwrap();
        Self {
            root,
            child,
            connection,
            listener,
        }
    }

    fn pending(&self) -> PathBuf {
        self.root.path().join(PENDING_QUIT)
    }

    // Only the authenticated instance route is simulated. The process we pin
    // and the processes whose lifetime we check are real children of this test.
    fn pin(&self, change: impl FnOnce(&mut Value)) -> io::Result<AttachedHostProcess> {
        let mut reply = json!({
            "ok": true,
            "data": {
                "hostInstanceId": self.connection.identity.instance_id,
                "hostPid": self.child.id(),
                "directories": { "dataDir": self.root.path().join(".") }
            }
        });
        change(&mut reply);
        thread::scope(|scope| {
            let client = scope.spawn(|| {
                self.connection
                    .pin_for_quit_until(self.root.path(), deadline())
            });
            let mut socket = loop {
                match self.listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        assert!(!client.is_finished(), "instance route was never requested");
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(e) => panic!("accept: {e}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines().map(Result::unwrap);
            assert_eq!(lines.next().unwrap(), "GET /api/host/instance HTTP/1.1");
            let token = format!(
                "{HOST_SHELL_TOKEN_HEADER}: {}",
                self.connection.shell_token()
            );
            assert!(lines
                .take_while(|line| !line.is_empty())
                .any(|line| line == token));
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{reply}"
            )
            .unwrap();
            drop(socket);
            client.join().unwrap()
        })
    }

    fn fingerprint(&self) -> [u8; 32] {
        let process = AttachedHostProcess::open(&self.connection.identity).unwrap();
        self.connection
            .fingerprint(self.root.path(), &process.generation().unwrap())
            .unwrap()
    }

    fn record(&self, bytes: &[u8]) {
        private_file(&self.pending())
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    fn reopen(&self) {
        HostStartGuard::acquire(self.root.path())
            .unwrap()
            .resume_force_quit_until(self.root.path(), deadline())
            .unwrap();
        assert_eq!(
            self.pending().symlink_metadata().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    fn assert_reaped(&mut self) {
        assert_eq!(
            self.child.try_wait().unwrap_err().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    fn assert_running(&mut self) {
        assert!(self.child.try_wait().unwrap().is_none());
        // A child left suspended would also satisfy try_wait().
        let flags = libc::WNOHANG | libc::WUNTRACED | libc::WCONTINUED;
        assert_eq!(
            unsafe { libc::waitpid(self.child.id() as i32, std::ptr::null_mut(), flags) },
            0
        );
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn unrelated_process_handle_cannot_authorize_quit() {
    let mut owner = Host::start();
    let mut other = Host::start();
    let root = owner.root.path();
    let _published = owner.connection.publish(root).unwrap();
    let wrong = other.pin(|_| {}).unwrap();
    let result = owner
        .connection
        .prepare_force_quit_until(root, &wrong, deadline());
    owner.assert_running();
    other.assert_running();
    assert!(result.is_err());
    assert!(!owner.pending().exists());
}

#[test]
fn authenticated_instance_must_match_pid_instance_id_and_data_root() {
    let mut host = Host::start();
    let other = tempfile::tempdir().unwrap();
    host.pin(|_| {}).unwrap();
    assert!(host.pin(|r| r["ok"] = json!(false)).is_err());
    assert!(host.pin(|r| r["data"]["hostPid"] = json!(1)).is_err());
    assert!(host
        .pin(|r| r["data"]["hostInstanceId"] = json!("other"))
        .is_err());
    assert!(host
        .pin(|r| r["data"]["directories"]["dataDir"] = json!(other.path()))
        .is_err());
    assert!(!host.pending().exists());
    host.assert_running();
}

#[test]
fn explicit_quit_reaps_only_the_pinned_owner_and_clears_the_record() {
    let mut host = Host::start();
    let mut sibling = Host::start();
    let _owner = host.connection.publish(host.root.path()).unwrap();
    let pin = host.pin(|_| {}).unwrap();
    host.reopen();
    host.assert_running();
    host.connection
        .prepare_force_quit_until(host.root.path(), &pin, deadline())
        .and_then(|target| target.terminate_until(deadline()))
        .unwrap();
    host.assert_reaped();
    assert!(!host.pending().exists());
    host.reopen();
    sibling.assert_running();
}

#[test]
fn externally_stopped_host_allows_the_attached_desktop_to_finish_quitting() {
    let mut host = Host::start();
    let root = host.root.path();
    let publication = host.connection.publish(root).unwrap();
    let pin = host.pin(|_| {}).unwrap();
    drop(publication);
    host.child.kill().unwrap();
    host.child.wait().unwrap();
    host.connection
        .prepare_force_quit_until(root, &pin, deadline())
        .and_then(|target| target.terminate_until(deadline()))
        .unwrap();
    assert!(!host.pending().exists());
}

#[test]
fn late_shutdown_allows_quit_only_after_the_original_host_exits() {
    let mut host = Host::start();
    let publication = host.connection.publish(host.root.path()).unwrap();
    let pin = host.pin(|_| {}).unwrap();
    drop(publication);
    let quit = |root: &Path, connection: &LocalHostConnection| {
        connection
            .prepare_force_quit_until(root, &pin, deadline())
            .and_then(|target| target.terminate_until(deadline()))
    };
    assert!(quit(host.root.path(), &host.connection).is_err());
    assert!(!host.pending().exists());
    host.assert_running();
    host.child.kill().unwrap();
    host.child.wait().unwrap();
    quit(host.root.path(), &host.connection).unwrap();
    assert!(!host.pending().exists());
}

#[test]
fn an_exited_host_cannot_authorize_quitting_its_replacement() {
    let mut old = Host::start();
    let mut replacement = Host::start();
    let root = old.root.path();
    let publication = old.connection.publish(root).unwrap();
    let pin = old.pin(|_| {}).unwrap();
    drop(publication);
    old.child.kill().unwrap();
    old.child.wait().unwrap();
    let _owner = replacement.connection.publish(root).unwrap();
    assert!(replacement
        .connection
        .prepare_force_quit_until(root, &pin, deadline())
        .is_err());
    let pending = replacement.connection.fingerprint(root, "other").unwrap();
    old.record(&pending);
    old.connection
        .prepare_force_quit_until(root, &pin, deadline())
        .and_then(|target| target.terminate_until(deadline()))
        .unwrap();
    assert_eq!(fs::read(old.pending()).unwrap(), pending);
    assert_eq!(
        LocalHostConnection::published(root)
            .unwrap()
            .unwrap()
            .identity,
        replacement.connection.identity
    );
    replacement.assert_running();
}

#[test]
fn failed_sync_after_a_complete_write_cannot_authorize_quit_on_restart() {
    let mut host = Host::start();
    let _owner = host.connection.publish(host.root.path()).unwrap();
    let path = host.pending();
    let _guard = HostStartGuard::acquire(host.root.path()).unwrap();
    let files = || fs::read_dir(path.parent().unwrap()).unwrap().count();
    let before = files();
    let error = write_pending(&path, &host.fingerprint(), |file| {
        assert_eq!(file.metadata()?.len(), 32);
        Err(io::Error::from_raw_os_error(libc::EIO))
    })
    .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EIO));
    let published = path.exists();
    let after = files();
    drop(_guard);
    host.reopen();
    host.assert_running();
    assert!(!published);
    assert_eq!(after, before);
}

#[test]
fn matching_pending_quit_resumes_before_contacting_a_suspended_host_exactly_once() {
    let mut host = Host::start();
    let _owner = host.connection.publish(host.root.path()).unwrap();
    let pin = host.pin(|_| {}).unwrap();
    let target = host
        .connection
        .prepare_force_quit_until(host.root.path(), &pin, deadline())
        .unwrap();
    assert!(HostStartGuard::try_acquire(host.root.path())
        .unwrap()
        .is_none());
    assert_eq!(fs::read(host.pending()).unwrap(), host.fingerprint());
    assert_eq!(
        fs::metadata(host.pending()).unwrap().permissions().mode() & 0o077,
        0
    );
    assert_eq!(
        unsafe { libc::kill(host.child.id() as i32, libc::SIGSTOP) },
        0
    );
    drop(target);
    drop(pin);
    host.reopen();
    host.assert_reaped();
    host.reopen();
}

#[test]
fn stale_generation_or_another_data_root_does_not_authorize_quit() {
    let mut host = Host::start();
    let _owner = host.connection.publish(host.root.path()).unwrap();
    let other = tempfile::tempdir().unwrap();
    let process = AttachedHostProcess::open(&host.connection.identity).unwrap();
    let generation = process.generation().unwrap();
    for stale in [
        host.connection
            .fingerprint(host.root.path(), "old-generation")
            .unwrap(),
        host.connection
            .fingerprint(other.path(), &generation)
            .unwrap(),
    ] {
        host.record(&stale);
        host.reopen();
        host.assert_running();
    }
}

#[test]
fn truncated_shared_and_linked_intents_do_not_authorize_quit() {
    let mut host = Host::start();
    let _owner = host.connection.publish(host.root.path()).unwrap();
    let exact = host.fingerprint();
    host.record(&exact[..31]);
    host.reopen();
    host.assert_running();

    host.record(&exact);
    fs::set_permissions(host.pending(), fs::Permissions::from_mode(0o644)).unwrap();
    host.reopen();
    host.assert_running();

    let original = host.root.path().join("original");
    private_file(&original).unwrap().write_all(&exact).unwrap();
    symlink(&original, host.pending()).unwrap();
    host.reopen();
    assert_eq!(fs::read(original).unwrap(), exact);
    host.assert_running();
}

#[test]
fn replaced_publication_disarms_both_old_window_and_pending_quit() {
    let mut old = Host::start();
    let mut new = Host::start();
    let root = old.root.path();
    let publication = old.connection.publish(root).unwrap();
    let pin = old.pin(|_| {}).unwrap();
    let pending = old.fingerprint();
    drop(publication);
    let _new_owner = new.connection.publish(root).unwrap();
    let error = old
        .connection
        .prepare_force_quit_until(root, &pin, deadline())
        .and_then(|target| target.terminate_until(deadline()))
        .unwrap_err();
    assert_eq!(error.to_string(), "quit_host_changed");
    assert!(!old.pending().exists());
    old.record(&pending);
    old.reopen();
    old.assert_running();
    new.assert_running();
}

#[test]
fn rotated_credentials_invalidate_the_pending_quit_even_for_the_same_process() {
    let mut host = Host::start();
    let root = host.root.path();
    let publication = host.connection.publish(root).unwrap();
    let pin = host.pin(|_| {}).unwrap();
    let pending = host.fingerprint();
    drop(publication);

    let rotated = LocalHostConnection::new(
        host.connection.identity.clone(),
        format!("{HOST_SHELL_TOKEN_PREFIX}{}", "03".repeat(32)),
    )
    .unwrap();
    let _owner = rotated.publish(root).unwrap();
    let error = host
        .connection
        .prepare_force_quit_until(root, &pin, deadline())
        .and_then(|target| target.terminate_until(deadline()))
        .unwrap_err();
    assert_eq!(error.to_string(), "quit_host_changed");
    assert!(!host.pending().exists());
    host.record(&pending);
    host.reopen();
    host.assert_running();
}

#[test]
fn already_exited_owner_leaves_no_pending_quit_on_reopen() {
    let mut host = Host::start();
    let _owner = host.connection.publish(host.root.path()).unwrap();
    host.record(&host.fingerprint());
    host.child.kill().unwrap();
    host.child.wait().unwrap();
    host.reopen();
    host.reopen();
}
