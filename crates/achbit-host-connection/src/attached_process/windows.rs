//! A shared daemon can outlive the GUI or CLI that launched it. Its named Job
//! follows that daemon across local attachments and contains children born
//! before the current GUI connected.
use achbit_kernel_abi::{is_valid_host_instance_id, HostProcessIdentity};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, HANDLE, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
            JobObjectBasicAccountingInformation, OpenJobObjectW, QueryInformationJobObject,
            TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        },
        SystemServices::{JOB_OBJECT_QUERY, JOB_OBJECT_TERMINATE},
        Threading::{
            GetCurrentProcess, OpenProcess, TerminateProcess, WaitForSingleObject,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        },
    },
};

fn job_name(instance: &str) -> io::Result<Vec<u16>> {
    if !is_valid_host_instance_id(instance) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid Host instance ID",
        ));
    }
    Ok(format!(r"Local\Achbit.Host.{instance}")
        .encode_utf16()
        .chain([0])
        .collect())
}

fn create_job(instance: &str, process: HANDLE) -> io::Result<OwnedHandle> {
    let name = job_name(instance)?;
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), name.as_ptr()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    if existed {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Host Job already exists",
        ));
    }
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

/// Keep the name available for local GUIs. Ordinary handle closure leaves the daemon running.
pub fn register_current_host_job(instance: &str) -> io::Result<OwnedHandle> {
    create_job(instance, unsafe { GetCurrentProcess() })
}

pub(super) struct PinnedProcess {
    process: OwnedHandle,
    job: Option<OwnedHandle>,
}

impl PinnedProcess {
    pub(super) fn open(identity: &HostProcessIdentity) -> io::Result<Self> {
        let name = job_name(&identity.instance_id)?;
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                0,
                identity.pid,
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = unsafe { OwnedHandle::from_raw_handle(handle) };
        let handle =
            unsafe { OpenJobObjectW(JOB_OBJECT_QUERY | JOB_OBJECT_TERMINATE, 0, name.as_ptr()) };
        let job = if handle.is_null() {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32) {
                return Err(error);
            }
            // A daemon started by an older build has no named Job. Its pinned handle
            // still identifies the exact attached daemon after a PID or port is reused.
            None
        } else {
            let job = unsafe { OwnedHandle::from_raw_handle(handle) };
            let mut member = 0;
            if unsafe { IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut member) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            if member == 0 {
                return Err(io::Error::other(
                    "The attached Host does not belong to the named Job",
                ));
            }
            Some(job)
        };
        Ok(Self { process, job })
    }

    pub(super) fn generation(&self) -> io::Result<String> {
        use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if unsafe {
            GetProcessTimes(
                self.process.as_raw_handle(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(format!(
            "windows:{}:{}",
            creation.dwHighDateTime, creation.dwLowDateTime
        ))
    }

    pub(super) fn has_exited(&self) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub(super) fn terminate_tree(&self, deadline: Instant) -> io::Result<()> {
        let process = self.process.as_raw_handle();
        if let Some(job) = &self.job {
            let job = job.as_raw_handle();
            if unsafe { TerminateJobObject(job, 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            loop {
                let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
                if unsafe {
                    QueryInformationJobObject(
                        job,
                        JobObjectBasicAccountingInformation,
                        (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                        std::mem::size_of_val(&info) as u32,
                        std::ptr::null_mut(),
                    )
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
                if info.ActiveProcesses == 0 {
                    break;
                }
                std::thread::sleep(
                    Duration::from_millis(10).min(crate::startup::remaining(deadline)?),
                );
            }
        } else if unsafe { WaitForSingleObject(process, 0) } != WAIT_OBJECT_0
            && unsafe { TerminateProcess(process, 1) } == 0
        {
            let error = io::Error::last_os_error();
            if unsafe { WaitForSingleObject(process, 0) } != WAIT_OBJECT_0 {
                return Err(error);
            }
        }
        let millis = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(u128::from(u32::MAX - 1)) as u32;
        match unsafe { WaitForSingleObject(process, millis) } {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_TIMEOUT => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Attached Host is still running",
            )),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn force_quit_checks_membership_and_waits_for_the_pinned_host() {
        let instance = format!("acinstance_{:064x}", std::process::id());
        let mut child = Command::new("cmd.exe")
            .args(["/d", "/c", "more"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let identity = HostProcessIdentity {
            service: achbit_kernel_abi::KERNEL_DAEMON_SERVICE.into(),
            instance_id: instance.clone(),
            pid: child.id(),
            address: String::new(),
        };
        let _job = create_job(&instance, child.as_raw_handle()).unwrap();
        assert!(PinnedProcess::open(&HostProcessIdentity {
            pid: std::process::id(),
            ..identity.clone()
        })
        .is_err());
        let host = PinnedProcess::open(&identity).unwrap();
        assert!(!host.has_exited().unwrap());
        host.terminate_tree(Instant::now() + Duration::from_secs(5))
            .unwrap();
        assert!(host.has_exited().unwrap());
        assert!(child.wait().unwrap().code().is_some());
    }
}
