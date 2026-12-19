//! Own process group signals and Darwin scope cleanup across both launch adapters.
use super::*;

#[cfg(target_os = "macos")]
use std::ffi::{CStr, CString};
use std::sync::atomic::AtomicU64;
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_PROCESS_SCOPE_ID: AtomicU64 = AtomicU64::new(1);

pub fn new_process_scope_id() -> String {
    let sequence = NEXT_PROCESS_SCOPE_ID.fetch_add(1, AtomicOrdering::Relaxed);
    let unix_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "com.achbit.process-scope.{}.{unix_nanos}.{sequence}",
        std::process::id()
    )
}

#[cfg(unix)]
pub(super) fn terminate_remaining_process_group(process_id: u32) -> KernelResult<()> {
    let hangup = signal_process_group(process_id, UNIX_SIGHUP);
    if matches!(hangup, Ok(false)) {
        return Ok(());
    }
    let terminate = signal_process_group(process_id, UNIX_SIGTERM);
    if matches!(terminate, Ok(false)) {
        return hangup.map(|_| ());
    }
    thread::sleep(Duration::from_millis(10));
    let kill = signal_process_group(process_id, UNIX_SIGKILL);
    combine_shell_results(combine_shell_results(hangup, terminate), kill).map(|_| ())
}

#[cfg(target_os = "macos")]
pub(super) struct ProcessScopeGuard {
    process_id: u32,
    scope_id: String,
    active: bool,
}

#[cfg(target_os = "macos")]
impl ProcessScopeGuard {
    pub(super) fn new(process_id: u32, scope_id: String) -> Self {
        Self {
            process_id,
            scope_id,
            active: true,
        }
    }

    pub(super) fn terminate(&mut self) -> KernelResult<()> {
        let group = terminate_remaining_process_group(self.process_id);
        let result =
            combine_shell_results(group, terminate_process_scope(&self.scope_id)).map(|_| ());
        if result.is_ok() {
            self.active = false;
        }
        result
    }
}

#[cfg(target_os = "macos")]
impl Drop for ProcessScopeGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = terminate_remaining_process_group(self.process_id);
            let _ = terminate_process_scope(&self.scope_id);
        }
    }
}

#[cfg(target_os = "macos")]
pub fn terminate_process_scope(scope_id: &str) -> KernelResult<()> {
    let scope = CString::new(scope_id)
        .map_err(|_| KernelError::Other("bash scope identity contains a NUL byte".to_string()))?;
    let control = CString::new(format!("{scope_id}.control")).map_err(|_| {
        KernelError::Other("bash scope control identity contains a NUL byte".to_string())
    })?;
    let mut remaining = macos_processes_in_scope(&scope, &control)?;
    if remaining.is_empty() {
        return Ok(());
    }

    // Freeze the kernel-inherited sandbox scope before termination. A process
    // that forks just before SIGSTOP passes the same scope to its child, so
    // repeated scans close that race even after a descendant creates a new
    // Unix session or clears its environment.
    for _ in 0..4 {
        signal_scoped_processes(&remaining, &scope, &control, UNIX_SIGSTOP)?;
        thread::sleep(Duration::from_millis(2));
        let next = macos_processes_in_scope(&scope, &control)?;
        if next == remaining {
            break;
        }
        remaining = next;
        if remaining.is_empty() {
            return Ok(());
        }
    }

    signal_scoped_processes(&remaining, &scope, &control, UNIX_SIGTERM)?;
    signal_scoped_processes(&remaining, &scope, &control, UNIX_SIGCONT)?;
    let term_deadline = Instant::now() + PROCESS_TERMINATION_GRACE;
    loop {
        remaining = macos_processes_in_scope(&scope, &control)?;
        if remaining.is_empty() {
            return Ok(());
        }
        if Instant::now() >= term_deadline {
            break;
        }
        signal_scoped_processes(&remaining, &scope, &control, UNIX_SIGTERM)?;
        signal_scoped_processes(&remaining, &scope, &control, UNIX_SIGCONT)?;
        thread::sleep(PROCESS_POLL_INTERVAL);
    }

    signal_scoped_processes(&remaining, &scope, &control, UNIX_SIGKILL)?;
    let kill_deadline = Instant::now() + PROCESS_TERMINATION_GRACE;
    loop {
        remaining = macos_processes_in_scope(&scope, &control)?;
        if remaining.is_empty() {
            return Ok(());
        }
        if Instant::now() >= kill_deadline {
            return Err(KernelError::Other(format!(
                "bash could not terminate scoped descendant pids: {remaining:?}"
            )));
        }
        signal_scoped_processes(&remaining, &scope, &control, UNIX_SIGKILL)?;
        thread::sleep(PROCESS_POLL_INTERVAL);
    }
}

#[cfg(target_os = "macos")]
fn macos_processes_in_scope(scope: &CStr, control: &CStr) -> KernelResult<Vec<i32>> {
    let required = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if required < 0 {
        return Err(KernelError::Other(format!(
            "list bash scope processes: {}",
            std::io::Error::last_os_error()
        )));
    }
    let capacity = usize::try_from(required)
        .unwrap_or(0)
        .saturating_mul(2)
        .saturating_add(64)
        .max(64);
    let mut pids = vec![0_i32; capacity];
    let buffer_bytes = i32::try_from(pids.len().saturating_mul(std::mem::size_of::<i32>()))
        .map_err(|_| KernelError::Other("process list buffer exceeds i32".to_string()))?;
    let returned = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), buffer_bytes) };
    if returned < 0 {
        return Err(KernelError::Other(format!(
            "read bash scope process list: {}",
            std::io::Error::last_os_error()
        )));
    }
    pids.truncate(usize::try_from(returned).unwrap_or(0).min(pids.len()));
    let daemon_pid = i32::try_from(std::process::id()).unwrap_or(-1);
    let mut scoped = Vec::new();
    for pid in pids {
        if pid > 1 && pid != daemon_pid && macos_process_has_scope(pid, scope, control)? {
            scoped.push(pid);
        }
    }
    scoped.sort_unstable();
    scoped.dedup();
    Ok(scoped)
}

#[cfg(target_os = "macos")]
fn macos_process_has_scope(pid: i32, scope: &CStr, control: &CStr) -> KernelResult<bool> {
    let filter_type = SANDBOX_FILTER_GLOBAL_NAME
        | unsafe { u32::try_from(ACHBIT_SANDBOX_CHECK_NO_REPORT).unwrap_or(0) };
    let scope_denied = unsafe {
        achbit_sandbox_check(
            pid,
            SANDBOX_MACH_LOOKUP_OPERATION.as_ptr().cast(),
            filter_type,
            scope.as_ptr(),
        )
    };
    if scope_denied < 0 {
        return Err(KernelError::Other(format!(
            "query bash scope for pid {pid}: {}",
            std::io::Error::last_os_error()
        )));
    }
    if scope_denied == 0 {
        return Ok(false);
    }
    let control_allowed = unsafe {
        achbit_sandbox_check(
            pid,
            SANDBOX_MACH_LOOKUP_OPERATION.as_ptr().cast(),
            filter_type,
            control.as_ptr(),
        )
    };
    if control_allowed < 0 {
        return Err(KernelError::Other(format!(
            "query bash scope control for pid {pid}: {}",
            std::io::Error::last_os_error()
        )));
    }

    // macOS does not permit an already-sandboxed process to replace or stack
    // another profile: the new profile is ignored and its application fails.
    // Every surviving descendant therefore retains this exact one-rule delta.
    // The sibling control name distinguishes it from unrelated profiles that
    // deny arbitrary mach lookups; negative query results remain explicit errors.
    Ok(scope_membership_from_checks(scope_denied, control_allowed))
}

#[cfg(target_os = "macos")]
fn scope_membership_from_checks(scope_denied: i32, control_allowed: i32) -> bool {
    scope_denied > 0 && control_allowed == 0
}

#[cfg(target_os = "macos")]
fn signal_scoped_processes(
    pids: &[i32],
    scope: &CStr,
    control: &CStr,
    signal: i32,
) -> KernelResult<()> {
    for pid in pids {
        // Recheck the immutable sandbox scope immediately before signalling so
        // PID reuse cannot target an unrelated process.
        if !macos_process_has_scope(*pid, scope, control)? {
            continue;
        }
        if unsafe { achbit_process_kill(*pid, signal) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(KernelError::Other(format!(
                    "signal bash scoped pid {pid}: {error}"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
/// False means the group is gone or Darwin confirmed it has no live members.
pub(super) fn signal_process_group(process_id: u32, signal: i32) -> KernelResult<bool> {
    let process_group_id = i32::try_from(process_id)
        .map_err(|_| KernelError::Other(format!("bash process id exceeds i32: {process_id}")))?;
    if unsafe { achbit_process_kill(-process_group_id, signal) } < 0 {
        let error = std::io::Error::last_os_error();
        // Darwin killpg can report EPERM when only zombies remain. Confirm
        // there is no live member; real denial or an unreadable group stays an error.
        #[cfg(target_os = "macos")]
        if error.raw_os_error() == Some(libc::EPERM)
            && macos_process_group_has_no_live_members(process_group_id)
        {
            return Ok(false);
        }
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(false);
        }
        return Err(KernelError::Other(format!(
            "signal bash process group {process_id}: {error}"
        )));
    }
    Ok(true)
}

#[cfg(target_os = "macos")]
pub(super) fn macos_process_group_has_no_live_members(process_group_id: i32) -> bool {
    // libproc returns a PID count here, and returns zero both for an empty
    // group and some failures. Clear errno so absence is not inferred from failure.
    unsafe {
        *libc::__error() = 0;
    }
    let required = unsafe { libc::proc_listpgrppids(process_group_id, std::ptr::null_mut(), 0) };
    if required < 0 || (required == 0 && std::io::Error::last_os_error().raw_os_error() != Some(0))
    {
        return false;
    }
    let mut pids = vec![0_i32; required as usize + 32];
    let Ok(bytes) = i32::try_from(pids.len() * std::mem::size_of::<i32>()) else {
        return false;
    };
    unsafe {
        *libc::__error() = 0;
    }
    let count =
        unsafe { libc::proc_listpgrppids(process_group_id, pids.as_mut_ptr().cast(), bytes) };
    if count < 0
        || count as usize >= pids.len()
        || (count == 0 && std::io::Error::last_os_error().raw_os_error() != Some(0))
    {
        return false;
    }
    for pid in pids.into_iter().take(count as usize).filter(|pid| *pid > 0) {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let read = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if read == size {
            let info = unsafe { info.assume_init() };
            if info.pbi_pgid == process_group_id as u32 && info.pbi_status != libc::SZOMB {
                return false;
            }
        } else if read != 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
            return false;
        }
    }
    true
}

#[cfg(unix)]
const UNIX_SIGHUP: i32 = 1;
#[cfg(unix)]
pub(super) const UNIX_SIGKILL: i32 = 9;
#[cfg(target_os = "macos")]
const UNIX_SIGSTOP: i32 = 17;
#[cfg(unix)]
pub(super) const UNIX_SIGTERM: i32 = 15;
#[cfg(target_os = "macos")]
const UNIX_SIGCONT: i32 = 19;
#[cfg(target_os = "macos")]
const SANDBOX_FILTER_GLOBAL_NAME: u32 = 2;
#[cfg(target_os = "macos")]
const SANDBOX_MACH_LOOKUP_OPERATION: &[u8] = b"mach-lookup\0";

#[cfg(unix)]
unsafe extern "C" {
    #[link_name = "kill"]
    fn achbit_process_kill(process_id: i32, signal: i32) -> i32;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    #[link_name = "SANDBOX_CHECK_NO_REPORT"]
    static ACHBIT_SANDBOX_CHECK_NO_REPORT: i32;
    #[link_name = "sandbox_check"]
    fn achbit_sandbox_check(
        process_id: i32,
        operation: *const libc::c_char,
        filter_type: u32,
        ...
    ) -> i32;
}
