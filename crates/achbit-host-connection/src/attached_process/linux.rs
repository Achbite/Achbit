use super::State;
use std::{
    collections::BTreeSet,
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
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

    pub(super) fn generation(&self) -> io::Result<String> {
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let stat = fs::read_to_string(format!("/proc/{}/stat", self.pid))?;
        // Field 22, starting after the parenthesized command (field 2).
        let birth = stat
            .rsplit_once(')')
            .and_then(|(_, fields)| fields.split_whitespace().nth(19))
            .ok_or_else(|| io::Error::other("missing process start time"))?;
        // The numeric path must still refer to the process behind our pidfd.
        if self.state()? == State::Exited {
            return Err(io::Error::from_raw_os_error(libc::ESRCH));
        }
        Ok(format!("linux:{}:{birth}", boot.trim()))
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

    pub(super) fn has_exited(&self) -> io::Result<bool> {
        let mut poll = libc::pollfd {
            fd: self.handle.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut poll, 1, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if poll.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
            return Err(io::Error::other("Unable to query the pinned process"));
        }
        Ok(poll.revents & (libc::POLLIN | libc::POLLHUP) != 0)
    }

    fn stat(&self) -> io::Result<(State, i32)> {
        if self.has_exited()? {
            return Ok((State::Exited, 0));
        }
        let stat = match fs::read_to_string(format!("/proc/{}/stat", self.pid)) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((State::Exited, 0)),
            Err(e) => return Err(e),
        };
        let mut fields = stat
            .rsplit_once(')')
            .ok_or_else(|| io::Error::other("invalid proc stat"))?
            .1
            .split_whitespace();
        let state = match fields.next() {
            Some("T" | "t") => State::Stopped,
            Some("Z" | "X") => State::Exited,
            Some(_) => State::Running,
            None => return Err(io::Error::other("missing process state")),
        };
        let parent = fields
            .next()
            .ok_or_else(|| io::Error::other("missing process parent"))?
            .parse()
            .map_err(io::Error::other)?;
        Ok((state, parent))
    }

    pub(super) fn state(&self) -> io::Result<State> {
        self.stat().map(|s| s.0)
    }

    pub(super) fn children(&self) -> io::Result<Vec<Self>> {
        let mut ids = BTreeSet::<i32>::new();
        for thread in fs::read_dir(format!("/proc/{}/task", self.pid))? {
            let children = fs::read_to_string(thread?.path().join("children"))?;
            for pid in children.split_whitespace() {
                ids.insert(pid.parse().map_err(io::Error::other)?);
            }
        }
        let mut children = Vec::new();
        for pid in ids {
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
