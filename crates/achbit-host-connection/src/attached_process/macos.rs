use super::State;
use std::{
    io,
    mem::{size_of, MaybeUninit},
};

// Darwin's PROC_PIDT_BSDINFOWITHUNIQID returns status and process generations
// in one observation (xnu/bsd/sys/proc_info_private.h). The signal syscall
// checks the PID version atomically, including when a PID has since been reused.
#[repr(C)]
struct UniqInfo {
    uuid: [u8; 16],
    unique_id: u64,
    parent_unique_id: u64,
    version: i32,
    original_parent_version: i32,
    reserved: [u64; 2],
}
#[repr(C)]
struct BsdInfo {
    bsd: libc::proc_bsdinfo,
    unique: UniqInfo,
}

fn info(pid: i32) -> io::Result<BsdInfo> {
    let mut info = MaybeUninit::<BsdInfo>::uninit();
    let size = size_of::<BsdInfo>() as i32;
    // Include zombies so an owned child can still be matched by generation
    // and reaped. A live-only lookup returns ESRCH before waitpid can run.
    const INCLUDE_ZOMBIES: u64 = 1;
    let read =
        unsafe { libc::proc_pidinfo(pid, 18, INCLUDE_ZOMBIES, info.as_mut_ptr().cast(), size) };
    if read != size {
        return Err(if read == 0 {
            io::Error::last_os_error()
        } else {
            io::Error::other("short Darwin process identity")
        });
    }
    Ok(unsafe { info.assume_init() })
}

pub(super) struct Process {
    pid: i32,
    unique: u64,
    version: u32,
}

impl Process {
    fn from_info(info: &BsdInfo) -> Self {
        Self {
            pid: info.bsd.pbi_pid as i32,
            unique: info.unique.unique_id,
            version: info.unique.version as u32,
        }
    }
    pub(super) fn open(pid: i32) -> io::Result<Self> {
        Ok(Self::from_info(&info(pid)?))
    }

    pub(super) fn generation(&self) -> io::Result<String> {
        let current = info(self.pid)?;
        if current.unique.unique_id != self.unique || current.unique.version as u32 != self.version
        {
            return Err(io::Error::from_raw_os_error(libc::ESRCH));
        }
        // Unique IDs restart on reboot.
        Ok(format!(
            "darwin:{}:{}:{}:{}",
            self.unique, self.version, current.bsd.pbi_start_tvsec, current.bsd.pbi_start_tvusec
        ))
    }

    pub(super) fn signal(&self, signal: i32) -> io::Result<()> {
        extern "C" {
            fn proc_signal_with_audittoken(token: *const [u32; 8], signal: i32) -> i32;
        }
        // XNU's signal-by-token uses the PID and pidversion; the sender's
        // normal signal permissions are still enforced by the kernel.
        let token = [0, 0, 0, 0, 0, self.pid as u32, 0, self.version];
        let result = unsafe { proc_signal_with_audittoken(&token, signal) };
        if result == 0 || result == libc::ESRCH {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result))
        }
    }

    pub(super) fn has_exited(&self) -> io::Result<bool> {
        Ok(self.state()? == State::Exited)
    }

    pub(super) fn state(&self) -> io::Result<State> {
        match info(self.pid) {
            Ok(i)
                if i.unique.unique_id != self.unique
                    || i.unique.version as u32 != self.version
                    || i.bsd.pbi_status == libc::SZOMB =>
            {
                Ok(State::Exited)
            }
            Ok(i) if i.bsd.pbi_status == libc::SSTOP => Ok(State::Stopped),
            Ok(_) => Ok(State::Running),
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(State::Exited),
            Err(e) => Err(e),
        }
    }

    pub(super) fn children(&self) -> io::Result<Vec<Self>> {
        let mut pids = vec![0i32; 32];
        loop {
            let bytes = i32::try_from(pids.len() * size_of::<i32>()).map_err(io::Error::other)?;
            unsafe {
                *libc::__error() = 0;
            }
            let count =
                unsafe { libc::proc_listchildpids(self.pid, pids.as_mut_ptr().cast(), bytes) };
            if count < 0 || (count == 0 && unsafe { *libc::__error() } != 0) {
                return Err(io::Error::last_os_error());
            }
            if (count as usize) < pids.len() {
                pids.truncate(count as usize);
                break;
            }
            pids.resize(pids.len() * 2, 0);
        }
        let mut children = Vec::new();
        for pid in pids {
            match info(pid) {
                Ok(i)
                    if i.unique.parent_unique_id == self.unique
                        && i.bsd.pbi_ppid == self.pid as u32 =>
                {
                    children.push(Self::from_info(&i))
                }
                Ok(_) => {}
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(children)
    }

    pub(super) fn reap(&self) {
        // waitpid can only reap our own children; never wait for a reused PID.
        if let Ok(i) = info(self.pid) {
            if i.unique.unique_id == self.unique && i.bsd.pbi_status == libc::SZOMB {
                unsafe {
                    libc::waitpid(self.pid, std::ptr::null_mut(), libc::WNOHANG);
                }
            }
        }
    }
}
