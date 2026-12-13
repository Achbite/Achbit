//! The guardian owns the group until the actual command has exited and all
//! same-group descendants have been signalled, even with a suspended Host.
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::time::Duration;

pub(super) struct Group {
    #[cfg(target_os = "linux")]
    subreaper: bool,
}

impl Group {
    pub(super) fn own() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            subreaper: unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0 },
        }
    }

    pub(super) fn finish(
        self,
        status: io::Result<ExitStatus>,
        mut launch: File,
        cleanup: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<ExitStatus> {
        #[cfg(target_os = "linux")]
        let group_empty = self.subreaper && no_children();
        #[cfg(target_os = "macos")]
        let group_empty = alone_in_group();
        if !group_empty {
            // The guardian blocks these signals. Children retain their own masks.
            unsafe {
                libc::kill(0, libc::SIGHUP);
                libc::kill(0, libc::SIGTERM);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let removed = cleanup();
        // SIGKILL includes the guardian itself. Save the real command outcome
        // first, and do not let an I/O error short-circuit group termination.
        let receipt = match &status {
            Ok(exit) => write_status(&mut launch, *exit),
            Err(error) => write!(launch, "guardian could not reap Host Shell: {error}"),
        };
        if !group_empty && unsafe { libc::kill(0, libc::SIGKILL) } < 0 {
            let error = io::Error::last_os_error();
            group_signal_failed(&mut launch, &error);
            return Err(error);
        }
        removed?;
        receipt?;
        status
    }
}

fn write_status(file: &mut File, exit: ExitStatus) -> io::Result<()> {
    let mut bytes = [b'S', 0, 0, 0, 0];
    bytes[1..].copy_from_slice(&exit.into_raw().to_ne_bytes());
    file.write_all(&bytes)
}

fn group_signal_failed(file: &mut File, error: &io::Error) {
    // A status alone must not suppress the live Host's fallback on denial.
    if write!(file, "guardian group cleanup: {error}").is_err() {
        let _ = file.set_len(1);
    }
}

// After reaping the direct child the Linux guardian owns any remaining
// descendants. Avoid scanning other processes or signalling an empty group.
#[cfg(target_os = "linux")]
fn no_children() -> bool {
    loop {
        let pid = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        if pid <= 0 {
            return pid < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD);
        }
    }
}

#[cfg(target_os = "macos")]
fn alone_in_group() -> bool {
    let mut ids = [0_i32; 2];
    let pid = unsafe { libc::getpid() };
    let count = unsafe {
        libc::proc_listpgrppids(
            pid,
            ids.as_mut_ptr().cast(),
            std::mem::size_of_val(&ids) as i32,
        )
    };
    count == 1 && ids[0] == pid
}

#[cfg(test)]
mod tests {
    use super::super::{receipt, Receipt};
    use super::*;

    #[test]
    fn actual_exit_precedes_group_signal_and_cleanup_failure_requires_a_retry() {
        for raw in [0, 7 << 8, 125 << 8, libc::SIGTERM] {
            let dir = tempfile::tempdir().unwrap();
            let launch = Receipt::create(dir.path(), true).unwrap();
            let mut writer = receipt::take(
                dir.path(),
                std::os::unix::fs::MetadataExt::dev(&dir.path().metadata().unwrap()),
                launch.inode().unwrap(),
            )
            .unwrap();
            writer.write_all(b"1").unwrap();
            let read = || {
                Receipt::completed(
                    Some(&launch),
                    Ok((ExitStatus::from_raw(libc::SIGKILL), false, false)),
                )
            };
            writer.write_all(b"S").unwrap();
            assert!(read().is_err(), "partial status was accepted");
            use std::io::{Seek, SeekFrom};
            writer.seek(SeekFrom::Start(1)).unwrap();
            write_status(&mut writer, ExitStatus::from_raw(raw)).unwrap();
            let outcome = read();
            assert!(Receipt::group_finished(Some(&launch), &outcome));
            assert_eq!(outcome.unwrap().0.into_raw(), raw);
            let denied = io::Error::from_raw_os_error(libc::EPERM);
            group_signal_failed(&mut writer, &denied);
            let failed = read();
            assert!(!Receipt::group_finished(Some(&launch), &failed));
            assert!(failed
                .unwrap_err()
                .to_string()
                .contains(&denied.to_string()));
        }
    }
}
