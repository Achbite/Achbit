use super::State;
use crate::linux_proc::{self, Stat};
use std::{
    collections::BTreeSet,
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    time::Instant,
};

pub(super) struct Process {
    pid: i32,
    handle: OwnedFd,
}

impl Process {
    pub(super) fn open(pid: i32) -> io::Result<Self> {
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            pid,
            handle: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }

    pub(super) fn signal(&self, signal: i32) -> io::Result<()> {
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.handle.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if result >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(error)
        }
    }

    fn has_exited(&self) -> io::Result<bool> {
        let mut poll = libc::pollfd {
            fd: self.handle.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut poll, 1, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(poll.revents & (libc::POLLIN | libc::POLLHUP) != 0)
    }

    fn stat(&self) -> io::Result<(State, i32)> {
        if self.has_exited()? {
            return Ok((State::Exited, 0));
        }
        let stat = Stat::read(self.pid);
        // A numeric PID can disappear or be reused during the procfs read.
        if self.has_exited()? {
            return Ok((State::Exited, 0));
        }
        let stat = stat?;
        let state = match stat.state {
            b'T' | b't' => State::Stopped,
            _ if stat.exited() => State::Exited,
            _ => State::Running,
        };
        Ok((state, stat.parent))
    }

    pub(super) fn state(&self) -> io::Result<State> {
        self.stat().map(|s| s.0)
    }

    fn child_ids(&self, deadline: Instant) -> io::Result<BTreeSet<i32>> {
        let mut ids = BTreeSet::new();
        for thread in fs::read_dir(format!("/proc/{}/task", self.pid))? {
            let children = match fs::read_to_string(thread?.path().join("children")) {
                Ok(children) => children,
                // A disappearing thread alone is not evidence of a missing kernel feature.
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        && !Path::new("/proc/thread-self/children").try_exists()? =>
                {
                    return self.scan_child_ids(deadline);
                }
                Err(e) => return Err(e),
            };
            for pid in children.split_whitespace() {
                ids.insert(pid.parse().map_err(io::Error::other)?);
            }
        }
        Ok(ids)
    }

    // Scan only the direct children of this stopped parent. Its children can
    // still fork until each is stopped in turn. Never reuse a tree snapshot.
    fn scan_child_ids(&self, deadline: Instant) -> io::Result<BTreeSet<i32>> {
        if !linux_proc::lists_all_processes()? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "incomplete procfs process list",
            ));
        }
        let mut ids = BTreeSet::new();
        let mut saw_parent = false;
        for entry in fs::read_dir("/proc")? {
            crate::startup::remaining(deadline)?;
            let entry = entry?;
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<i32>().ok())
            else {
                continue;
            };
            match Stat::read(pid) {
                Ok(stat) => {
                    saw_parent |= pid == self.pid;
                    if stat.parent == self.pid {
                        ids.insert(pid);
                    }
                }
                // An unrelated process can exit before open (ENOENT) or read (ESRCH).
                Err(e)
                    if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ESRCH))
                        && !entry.path().try_exists()? => {}
                Err(e) => return Err(e),
            }
        }
        if !saw_parent || self.state()? != State::Stopped {
            return Err(io::Error::other(
                "cannot confirm stopped parent after procfs scan",
            ));
        }
        Ok(ids)
    }

    pub(super) fn children(&self, deadline: Instant) -> io::Result<Vec<Self>> {
        let mut children = Vec::new();
        for pid in self.child_ids(deadline)? {
            crate::startup::remaining(deadline)?;
            match Self::open(pid) {
                Ok(child) if child.stat()?.1 == self.pid => children.push(child),
                Ok(_) => {}
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(children)
    }

    pub(super) fn reap(&self) {
        let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
        unsafe {
            libc::waitid(
                libc::P_PIDFD,
                self.handle.as_raw_fd() as _,
                &mut info,
                libc::WEXITED | libc::WNOHANG,
            );
        }
    }
}
