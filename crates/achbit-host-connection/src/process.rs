//! Platform process ownership shared by every Host shell.
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::{
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::CommandExt,
};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    },
    System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    },
};

pub struct OwnedHostProcess {
    pub child: Child,
    #[cfg(unix)]
    pub process_group_id: libc::pid_t,
    #[cfg(windows)]
    pub job: WindowsKillOnCloseJob,
}
#[cfg(windows)]
pub struct WindowsKillOnCloseJob {
    handle: Option<OwnedHandle>,
    exit_watches: Vec<OwnedHandle>,
}

/// A user-facing shell outlives the command or window that opened it. It must
/// not share that launcher's terminal process group or own a kill-on-close job.
pub fn spawn_independent_shell(command: &mut Command) -> std::io::Result<Child> {
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(
        windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP
            | windows_sys::Win32::System::Threading::DETACHED_PROCESS,
    );
    command.spawn()
}

pub fn wait_for_child_exit(process: &mut OwnedHostProcess, attempts: usize) -> bool {
    for _ in 0..attempts {
        match process.child.try_wait() {
            Ok(Some(_)) => {
                return true;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => return false,
        }
    }
    false
}

#[cfg(unix)]
fn owned_process_group_exists(process_group_id: libc::pid_t) -> bool {
    if unsafe { libc::kill(-process_group_id, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(unix)]
fn wait_for_owned_process_group_exit(process: &mut OwnedHostProcess, attempts: usize) -> bool {
    for _ in 0..attempts {
        let _ = process.child.try_wait();
        if !owned_process_group_exists(process.process_group_id) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    !owned_process_group_exists(process.process_group_id)
}

pub fn terminate_owned_process_tree(process: &mut OwnedHostProcess) {
    let _ = terminate_owned_process_tree_checked(process);
}

pub fn terminate_owned_process_tree_checked(process: &mut OwnedHostProcess) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        signal_owned_process_group(process, libc::SIGTERM)?;
        if !wait_for_owned_process_group_exit(process, 20) {
            signal_owned_process_group(process, libc::SIGKILL)?;
        }
    }
    #[cfg(windows)]
    {
        process.job.close_checked()?;
    }
    process.child.wait().map(|_| ())
}

/// Startup retries may only proceed after the previous owned tree has disappeared.
pub fn terminate_owned_process_tree_until(
    process: &mut OwnedHostProcess,
    deadline: Instant,
) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    if let Err(error) = signal_owned_process_group(process, libc::SIGKILL) {
        return confirm_darwin_exit_after_signal_error(process, deadline, error);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    signal_owned_process_group(process, libc::SIGKILL)?;
    #[cfg(windows)]
    process.job.terminate_until(deadline)?;
    wait_for_owned_tree_exit_until(process, deadline)
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn confirm_darwin_exit_after_signal_error(
    process: &mut OwnedHostProcess,
    deadline: Instant,
    error: std::io::Error,
) -> std::io::Result<()> {
    // Closing stdin and the owner's lifetime socket can race the child exiting.
    // Darwin can return EPERM before that exit is waitable. Never signal a
    // potentially recycled group again. Require the same two exit observations
    // within the original deadline or return the original OS error.
    if error.raw_os_error() != Some(libc::EPERM) {
        return Err(error);
    }
    wait_for_owned_tree_exit_until(process, deadline).map_err(|_| error)
}

fn wait_for_owned_tree_exit_until(
    process: &mut OwnedHostProcess,
    deadline: Instant,
) -> std::io::Result<()> {
    loop {
        let child_exited = process.child.try_wait()?.is_some();
        #[cfg(unix)]
        let tree_exited = !owned_process_group_exists(process.process_group_id);
        #[cfg(not(unix))]
        let tree_exited = child_exited;
        if child_exited && tree_exited {
            return Ok(());
        }
        let left = crate::startup::remaining(deadline)?;
        std::thread::sleep(Duration::from_millis(10).min(left));
    }
}

#[cfg(unix)]
fn signal_owned_process_group(
    process: &mut OwnedHostProcess,
    signal: libc::c_int,
) -> std::io::Result<()> {
    // A group containing only an unreaped child returns EPERM on macOS.
    process.child.try_wait()?;
    if unsafe { libc::kill(-process.process_group_id, signal) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        return Ok(());
    }
    // The child can exit between the nonblocking wait and the signal.
    process.child.try_wait()?;
    if owned_process_group_exists(process.process_group_id) {
        Err(error)
    } else {
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn darwin_signal_denial_requires_confirmed_child_and_group_exit() {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "read -r release"])
            .stdin(std::process::Stdio::piped());
        let mut process = spawn_owned_host_process(&mut command).unwrap();
        let os_error = std::io::Error::from_raw_os_error;
        let failure = confirm_darwin_exit_after_signal_error(
            &mut process,
            Instant::now(),
            os_error(libc::EPERM),
        )
        .unwrap_err();
        assert_eq!(failure.raw_os_error(), Some(libc::EPERM));
        assert!(process.child.try_wait().unwrap().is_none());
        drop(process.child.stdin.take());
        confirm_darwin_exit_after_signal_error(
            &mut process,
            Instant::now() + Duration::from_secs(3),
            os_error(libc::EPERM),
        )
        .unwrap();
        assert!(process.child.try_wait().unwrap().is_some());
        assert!(!owned_process_group_exists(process.process_group_id));
        let other = confirm_darwin_exit_after_signal_error(
            &mut process,
            Instant::now(),
            os_error(libc::EINVAL),
        )
        .unwrap_err();
        assert_eq!(other.raw_os_error(), Some(libc::EINVAL));
    }

    #[test]
    fn stopping_an_exited_owned_child_reaps_its_process_group() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 0"]);
        let mut process = spawn_owned_host_process(&mut command).unwrap();
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
        // Observe exit without reaping, just as an unattended service can exit.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                process.child.id() as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        assert_eq!(result, 0, "{}", std::io::Error::last_os_error());
        terminate_owned_process_tree_checked(&mut process).unwrap();
        assert_eq!(process.child.wait().unwrap().code(), Some(0));
        assert!(!owned_process_group_exists(process.process_group_id));
    }
}

pub fn spawn_owned_host_process(command: &mut Command) -> std::io::Result<OwnedHostProcess> {
    #[cfg(unix)]
    {
        command.process_group(0);
        let mut child = command.spawn()?;
        let pid = child.id() as libc::pid_t;
        let process_group_id = unsafe { libc::getpgid(pid) };
        if process_group_id <= 0 || process_group_id != pid {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other(
                "spawned Host child did not enter its exact owned process group",
            ));
        }
        return Ok(OwnedHostProcess {
            child,
            process_group_id,
        });
    }
    #[cfg(windows)]
    {
        let job = WindowsKillOnCloseJob::new()?;
        use windows_sys::Win32::System::Threading::{
            CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
        };
        // An npm launcher can start the provider immediately. Bind the launcher to
        // its kill-on-close job before the first instruction runs.
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        if let Err(error) = job.assign(&child).and_then(|()| resume_new_child(&child)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        return Ok(OwnedHostProcess { child, job });
    }
}

#[cfg(windows)]
fn resume_new_child(child: &Child) -> std::io::Result<()> {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                THREADENTRY32,
            },
            Threading::{
                GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
                THREAD_SUSPEND_RESUME,
            },
        },
    };

    // Stable std returns a process handle. The suspended process still owns
    // exactly one thread, which can be opened from its ID.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        if entry.th32OwnerProcessID == child.id() {
            let thread = unsafe {
                OpenThread(
                    THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                    0,
                    entry.th32ThreadID,
                )
            };
            if thread.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
            if unsafe { GetProcessIdOfThread(thread.as_raw_handle()) } != child.id() {
                return Err(std::io::Error::other("Host child thread owner changed"));
            }
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(std::io::Error::last_os_error());
            }
            return Ok(());
        }
        more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    Err(std::io::Error::last_os_error())
}

#[cfg(all(test, windows))]
#[test]
fn owned_windows_job_contains_the_launchers_descendant() {
    const MODE: &str = "ACHBIT_HOST_JOB_TEST_STAGE";
    const NAME: &str = "process::owned_windows_job_contains_the_launchers_descendant";
    fn subprocess(stage: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", NAME])
            .env(MODE, stage)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd
    }
    match std::env::var(MODE).as_deref() {
        Ok("launcher") => {
            // The official CLI launcher can exit as soon as it spawns the provider.
            drop(subprocess("worker").spawn().unwrap());
        }
        Ok("worker") => std::thread::sleep(Duration::from_secs(30)),
        _ => {
            let mut owned = spawn_owned_host_process(&mut subprocess("launcher")).unwrap();
            assert!(wait_for_child_exit(&mut owned, 400));
            assert!(owned.child.wait().unwrap().success());
            assert!(!owned.job.is_empty().unwrap());
            terminate_owned_process_tree_until(&mut owned, Instant::now() + Duration::from_secs(5))
                .unwrap();
            assert!(owned.job.is_empty().unwrap());
        }
    }
}

#[cfg(windows)]
impl WindowsKillOnCloseJob {
    /// Confirm no active members and that retained process handles have signalled.
    pub fn is_empty(&self) -> std::io::Result<bool> {
        let handle = self
            .handle
            .as_ref()
            .ok_or_else(|| std::io::Error::other("Host Job Object is closed"))?;
        let mut information = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        if unsafe {
            QueryInformationJobObject(
                handle.as_raw_handle() as HANDLE,
                JobObjectBasicAccountingInformation,
                (&mut information as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        for process in &self.exit_watches {
            match unsafe { WaitForSingleObject(process.as_raw_handle() as HANDLE, 0) } {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT => return Ok(false),
                _ => return Err(std::io::Error::last_os_error()),
            }
        }
        Ok(information.ActiveProcesses == 0)
    }

    fn terminate_until(&mut self, deadline: Instant) -> std::io::Result<()> {
        // Job accounting can reach zero before process handles become signalled.
        // Keep the exact members' handles through termination and cleanup retry.
        self.watch_members(deadline)?;
        let Some(handle) = self.handle.as_ref() else {
            return Err(std::io::Error::other("Host Job Object is closed"));
        };
        if unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(
                handle.as_raw_handle() as HANDLE,
                1,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        while !self.is_empty()? {
            let left = crate::startup::remaining(deadline)?;
            std::thread::sleep(Duration::from_millis(10).min(left));
        }
        // Retain the empty Job for idempotent retries and the caller's exit check.
        Ok(())
    }

    fn watch_members(&mut self, deadline: Instant) -> std::io::Result<()> {
        let job = self
            .handle
            .as_ref()
            .ok_or_else(|| std::io::Error::other("Host Job Object is closed"))?
            .as_raw_handle() as HANDLE;
        let mut capacity = 16usize;
        loop {
            crate::startup::remaining(deadline)?;
            // usize storage provides the alignment of the variable-length PID list.
            let header = std::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            let mut buffer = vec![0usize; header / std::mem::size_of::<usize>() + capacity];
            let list = buffer
                .as_mut_ptr()
                .cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            let length = u32::try_from(std::mem::size_of_val(buffer.as_slice()))
                .map_err(|_| std::io::Error::other("Host Job process list is too large"))?;
            if unsafe {
                QueryInformationJobObject(
                    job,
                    JobObjectBasicProcessIdList,
                    list.cast(),
                    length,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_MORE_DATA as i32) {
                    capacity =
                        (unsafe { (*list).NumberOfAssignedProcesses } as usize).max(capacity * 2);
                    continue;
                }
                return Err(error);
            }
            let ids = unsafe {
                std::slice::from_raw_parts(
                    (*list).ProcessIdList.as_ptr(),
                    (*list).NumberOfProcessIdsInList as usize,
                )
            };
            for &pid in ids {
                let handle = unsafe {
                    OpenProcess(
                        PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                        0,
                        pid as u32,
                    )
                };
                if handle.is_null() {
                    let error = std::io::Error::last_os_error();
                    if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                        continue;
                    }
                    return Err(error);
                }
                let handle = unsafe { OwnedHandle::from_raw_handle(handle.cast()) };
                let mut member = 0;
                if unsafe { IsProcessInJob(handle.as_raw_handle() as HANDLE, job, &mut member) }
                    == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                // A recycled PID cannot lend an unrelated process's exit proof.
                if member != 0 {
                    self.exit_watches.push(handle);
                }
            }
            return Ok(());
        }
    }

    pub fn new() -> std::io::Result<Self> {
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut information = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        information.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let configured = unsafe {
            SetInformationJobObject(
                handle.as_raw_handle() as HANDLE,
                JobObjectExtendedLimitInformation,
                (&information as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self {
            handle: Some(handle),
            exit_watches: Vec::new(),
        })
    }

    pub fn release_on_close(&self) -> std::io::Result<()> {
        let handle = self
            .handle
            .as_ref()
            .ok_or_else(|| std::io::Error::other("Kernel Job Object is closed"))?;
        let information = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let configured = unsafe {
            SetInformationJobObject(
                handle.as_raw_handle() as HANDLE,
                JobObjectExtendedLimitInformation,
                (&information as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn assign(&self, child: &Child) -> std::io::Result<()> {
        let Some(handle) = self.handle.as_ref() else {
            return Err(std::io::Error::other("Host Job Object is closed"));
        };
        let process_handle = child.as_raw_handle() as HANDLE;
        if unsafe { AssignProcessToJobObject(handle.as_raw_handle() as HANDLE, process_handle) }
            == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn close(&mut self) {
        let _ = self.close_checked();
    }

    fn close_checked(&mut self) -> std::io::Result<()> {
        if let Some(handle) = self.handle.as_ref() {
            let terminated = unsafe {
                windows_sys::Win32::System::JobObjects::TerminateJobObject(
                    handle.as_raw_handle() as HANDLE,
                    1,
                )
            };
            if terminated == 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        drop(self.handle.take());
        Ok(())
    }
}
