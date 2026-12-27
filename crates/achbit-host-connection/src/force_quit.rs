//! Explicit, local desktop quit. The startup lock serializes the handoff with
//! discovery. A crash during termination leaves only an opaque, single-instance
//! fingerprint. It cannot supply a PID, endpoint or credentials to the next GUI.
use crate::{
    attached_process::AttachedHostProcess, loopback_http::request_loopback_json_until,
    private_file, HostStartGuard, LocalHostConnection,
};
use achbit_kernel_abi::HOST_SHELL_TOKEN_HEADER;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

const PENDING_QUIT: &str = "agent-runtime/force-quit.pending";

#[derive(Deserialize)]
struct InstanceReply {
    ok: bool,
    data: Instance,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Instance {
    host_instance_id: String,
    host_pid: u32,
    directories: Directories,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Directories {
    data_dir: PathBuf,
}

impl LocalHostConnection {
    /// /identity is public. Check the pinned process via an authenticated
    /// endpoint that does not wait for a Session round trip or register a client.
    pub fn pin_for_quit_until(
        &self,
        root: &Path,
        deadline: Instant,
    ) -> io::Result<AttachedHostProcess> {
        let process = AttachedHostProcess::open(&self.identity)?;
        let address = self.address()?;
        let request = format!(
            "GET /api/host/instance HTTP/1.1\r\nHost: {address}\r\n{HOST_SHELL_TOKEN_HEADER}: {}\r\nConnection: close\r\n\r\n",
            self.shell_token()
        );
        let reply: InstanceReply = request_loopback_json_until(
            &address.ip().to_string(),
            &address.port().to_string(),
            &request,
            deadline,
        )?;
        if !reply.ok
            || reply.data.host_pid != self.identity.pid
            || reply.data.host_instance_id != self.identity.instance_id
            || reply.data.directories.data_dir.canonicalize()? != root.canonicalize()?
        {
            return Err(io::Error::other(
                "Local Host identity or data directory changed",
            ));
        }
        Ok(process)
    }

    fn fingerprint(&self, root: &Path, generation: &str) -> io::Result<[u8; 32]> {
        let mut digest = Sha256::new();
        digest.update(b"achbit.force-quit.v1\0");
        digest.update(root.canonicalize()?.as_os_str().as_encoded_bytes());
        digest.update([0]);
        digest.update(generation.as_bytes());
        digest.update([0]);
        serde_json::to_writer(&mut digest, self)?;
        Ok(digest.finalize().into())
    }

    /// Only the process already pinned by this GUI may be terminated here.
    pub fn prepare_force_quit_until<'a>(
        &self,
        root: &Path,
        process: &'a AttachedHostProcess,
        deadline: Instant,
    ) -> io::Result<PreparedForceQuit<'a>> {
        if process.identity != self.identity {
            return Err(io::Error::other("quit_host_changed"));
        }
        let _guard = HostStartGuard::acquire_until(root, deadline)?;
        let current = Self::published(root)?;
        // A delayed normal shutdown may have already withdrawn the connection.
        // Only the original OS handle can release this desktop without a target.
        if process.has_exited()? {
            return Ok(PreparedForceQuit {
                _guard,
                pending: None,
            });
        }
        let Some(current) = current else {
            return Err(io::Error::other("Host connection is no longer published"));
        };
        if current.identity != self.identity || current.shell_token != self.shell_token {
            return Err(io::Error::other("quit_host_changed"));
        }
        let path = root.join(PENDING_QUIT);
        let fingerprint = self.fingerprint(root, &process.generation()?)?;
        write_pending(&path, &fingerprint, fs::File::sync_all)?;
        Ok(PreparedForceQuit {
            _guard,
            pending: Some((process, path)),
        })
    }
}

fn write_pending(
    path: &Path,
    fingerprint: &[u8; 32],
    sync: impl FnOnce(&fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let (mut file, temporary) = tempfile::Builder::new()
        .prefix(".force-quit-")
        .make_in(path.parent().expect("pending quit parent"), private_file)?
        .into_parts();
    // A complete but unsynced fingerprint must never authorize a later quit.
    // Windows private handles must close before either rename or cleanup.
    let written = file.write_all(fingerprint).and_then(|()| sync(&file));
    drop(file);
    written?;
    temporary.persist(path).map_err(|error| error.error)
}

/// Retain the startup lock until this exact process has been reaped. If the
/// GUI disappears in between, the next desktop can finish the operation.
pub struct PreparedForceQuit<'a> {
    _guard: HostStartGuard,
    pending: Option<(&'a AttachedHostProcess, PathBuf)>,
}

impl PreparedForceQuit<'_> {
    pub fn terminate_until(self, deadline: Instant) -> io::Result<()> {
        if let Some((process, path)) = self.pending {
            process.terminate_tree(deadline)?;
            clear(&path)?;
        }
        Ok(())
    }
}

fn clear(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

impl HostStartGuard {
    /// Run before opening a socket: the previous GUI might have been
    /// interrupted with the owner already suspended.
    pub fn resume_force_quit_until(&self, root: &Path, deadline: Instant) -> io::Result<()> {
        let path = root.join(PENDING_QUIT);
        let metadata = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        };
        if !metadata.is_file() || metadata.len() != 32 {
            return clear(&path);
        }
        let mut file = fs::File::open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata()?;
            if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
                return clear(&path);
            }
        }
        let mut pending = [0; 32];
        file.read_exact(&mut pending)?;
        drop(file);
        if let Some(current) = LocalHostConnection::published(root)? {
            let original = AttachedHostProcess::open(&current.identity).and_then(|process| {
                let generation = process.generation()?;
                Ok((process, generation))
            });
            match original {
                Ok((process, generation)) => {
                    if current.fingerprint(root, &generation)? == pending {
                        process.terminate_tree(deadline)?;
                    }
                }
                // The OS already reclaimed the old owner. Discovery still
                // has to validate a live listener or start under the root lease.
                Err(error) if process_missing(&error) => {}
                Err(error) => return Err(error),
            }
        }
        clear(&path)
    }
}

fn process_missing(error: &io::Error) -> bool {
    #[cfg(unix)]
    return error.raw_os_error() == Some(libc::ESRCH) || error.kind() == io::ErrorKind::NotFound;
    #[cfg(windows)]
    return error.raw_os_error()
        == Some(windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER as i32);
}

#[cfg(test)]
#[path = "force_quit_tests.rs"]
mod tests;
