//! Operating-system identity of a local desktop's attached Kernel. Opening this
//! before the authenticated desktop lease binds the exit authority to that process.
use achbit_kernel_abi::HostProcessIdentity;
use std::{io, time::Instant};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix::PinnedProcess;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::register_current_host_job;
#[cfg(windows)]
use windows::PinnedProcess;

pub struct AttachedHostProcess {
    process: PinnedProcess,
    pub(crate) identity: HostProcessIdentity,
}

impl AttachedHostProcess {
    pub fn open(identity: &HostProcessIdentity) -> io::Result<Self> {
        if identity.pid <= 1
            || identity.pid == std::process::id()
            || identity.service != achbit_kernel_abi::KERNEL_DAEMON_SERVICE
        {
            return Err(io::Error::other("invalid local Kernel process identity"));
        }
        Ok(Self {
            process: PinnedProcess::open(identity)?,
            identity: identity.clone(),
        })
    }

    pub(crate) fn generation(&self) -> io::Result<String> {
        self.process.generation()
    }

    pub(crate) fn has_exited(&self) -> io::Result<bool> {
        self.process.has_exited()
    }

    pub fn terminate_tree(&self, deadline: Instant) -> io::Result<()> {
        self.process.terminate_tree(deadline)
    }
}
