//! Only Host and guardian hold this inode after the guardian unlinks its name.
//! This works for a PTY launcher that deliberately closes arbitrary inherited FDs.
use super::exit_wait;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

const NAME: &str = ".achbit-shell-launch";

pub(in super::super) struct Receipt {
    file: File,
    writes: OwnedFd,
    host_shell: bool,
}
impl Receipt {
    pub(super) fn create(scratch: &Path, host_shell: bool) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(scratch.join(NAME))?;
        let writes = watch_launch(&file)?;
        Ok(Self {
            file,
            writes,
            host_shell,
        })
    }
    pub(super) fn inode(&self) -> io::Result<u64> {
        Ok(self.file.metadata()?.ino())
    }
    pub(in super::super) fn completed<T: From<ExitStatus>>(
        receipt: Option<&Self>,
        outcome: achbit_kernel_abi::KernelResult<(T, bool, bool)>,
    ) -> achbit_kernel_abi::KernelResult<(T, bool, bool)> {
        let result = outcome?;
        if let Some(receipt) = receipt.filter(|_| !result.1 && !result.2) {
            let mut bytes = [0; 512];
            let n = receipt.file.read_at(&mut bytes, 1).map_err(|e| {
                achbit_kernel_abi::KernelError::Other(format!("Shell outcome receipt: {e}"))
            })?;
            if receipt.host_shell && n == 5 && bytes[0] == b'S' {
                // A live group leader may need to kill its own group, including
                // itself. Return the real wait status saved before that signal.
                let raw = i32::from_ne_bytes(bytes[1..5].try_into().unwrap());
                return Ok((ExitStatus::from_raw(raw).into(), false, false));
            }
            if receipt.host_shell || &bytes[..n] != b"C" {
                let reason = if receipt.host_shell && bytes[0] == b'S' && n > 5 {
                    std::str::from_utf8(&bytes[5..n]).unwrap_or("invalid group cleanup receipt")
                } else if n == 0 {
                    "guardian exited without a child outcome"
                } else {
                    std::str::from_utf8(&bytes[..n]).unwrap_or("invalid outcome receipt")
                };
                return Err(achbit_kernel_abi::KernelError::Other(format!(
                    "Shell supervision: {reason}"
                )));
            }
        }
        Ok(result)
    }

    pub(in super::super) fn group_finished<T>(
        receipt: Option<&Self>,
        result: &achbit_kernel_abi::KernelResult<(T, bool, bool)>,
    ) -> bool {
        receipt.is_some_and(|r| r.host_shell) && matches!(result, Ok((_, false, false)))
    }

    pub(in super::super) fn confirm(&self, pid: u32) -> io::Result<()> {
        let exit = exit_wait::watch_pid(pid)?;
        let mut events = [
            libc::pollfd {
                fd: self.writes.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: exit.as_ref().map_or(-1, |f| f.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let mut bytes = [0; 512];
            let n = self.file.read_at(&mut bytes, 0)?;
            if n > 0 && bytes[0] == b'1' {
                return Ok(());
            }
            if n > 0 {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&bytes[..n]).into_owned(),
                ));
            }
            if (cfg!(target_os = "macos") && exit.is_none()) || events[1].revents != 0 {
                return Err(io::Error::other(
                    "guardian exited before Shell launch was confirmed",
                ));
            }
            let ms = until.saturating_duration_since(Instant::now()).as_millis() as i32;
            if ms == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Shell launch receipt timed out",
                ));
            }
            if unsafe { libc::poll(events.as_mut_ptr(), 2, ms) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
}
pub(super) fn take(scratch: &Path, device: u64, inode: u64) -> io::Result<File> {
    let path = scratch.join(NAME);
    let file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || (meta.dev(), meta.ino()) != (device, inode) {
        return Err(super::invalid());
    }
    std::fs::remove_file(path)?;
    Ok(file)
}

#[cfg(target_os = "macos")]
fn watch_launch(file: &File) -> io::Result<OwnedFd> {
    let raw = unsafe { libc::kqueue() };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let writes = unsafe { OwnedFd::from_raw_fd(raw) };
    let event = libc::kevent {
        ident: file.as_raw_fd() as _,
        filter: libc::EVFILT_VNODE,
        flags: libc::EV_ADD | libc::EV_CLEAR,
        fflags: libc::NOTE_WRITE,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    if unsafe { libc::kevent(raw, &event, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(writes)
}

#[cfg(target_os = "linux")]
fn watch_launch(file: &File) -> io::Result<OwnedFd> {
    // Watch the opened inode, even after the guardian unlinks its name.
    let path = std::ffi::CString::new(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let writes = unsafe { OwnedFd::from_raw_fd(fd) };
    if unsafe { libc::inotify_add_watch(fd, path.as_ptr(), libc::IN_MODIFY) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(writes)
}
