//! The shared lease tracks live Shells. Each launch also records its own group
//! so a crashed Shell cannot make a surviving service appear to have exited.
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub fn session_directory(data_dir: &Path, session_id: &str) -> PathBuf {
    let key = format!("sha256-{:x}", Sha256::digest(session_id.as_bytes()));
    data_dir
        .join("agent-runtime/tool-record.outputs")
        .join(key)
        .join("development-services")
}

pub fn claim(directory: &Path) -> io::Result<File> {
    fs::create_dir_all(directory)?;
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("active.lock"))?;
    FileExt::try_lock_shared(&lease)?;
    Ok(lease)
}

/// A marker exists before the command can start. Its host directory and service
/// filename identify the launch without recording its arguments or environment.
pub struct ServiceLaunch {
    _lease: File,
    marker: PathBuf,
    record: File,
}

impl ServiceLaunch {
    pub fn begin(host: &Path, service_id: &str) -> io::Result<Self> {
        let store = host
            .parent()
            .ok_or_else(|| io::Error::other("Missing service store"))?;
        let lease = claim(store)?;
        let marker = host.join(format!("{service_id}.owner"));
        let record = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)?;
        Ok(Self {
            _lease: lease,
            marker,
            record,
        })
    }

    pub fn started(&mut self, process: &crate::process::OwnedHostProcess) -> io::Result<()> {
        #[cfg(unix)]
        writeln!(self.record, "pgid {}", process.process_group_id)?;
        #[cfg(windows)]
        writeln!(self.record, "job {}", process.child.id())?;
        self.record.sync_all()
    }

    /// Call only after a proven spawn failure or confirmed process-tree exit.
    pub fn finish(&self) -> io::Result<()> {
        fs::remove_file(&self.marker)
    }
}

#[cfg(unix)]
pub fn process_group_busy(group: libc::pid_t) -> io::Result<bool> {
    if group <= 1 {
        return Err(io::Error::other(
            "Invalid development service process group",
        ));
    }
    // Probe only. A group number recovered from disk never authorizes a signal.
    if unsafe { libc::kill(-group, 0) } == 0 {
        #[cfg(target_os = "linux")]
        return linux_group_has_live_members(group);
        #[cfg(not(target_os = "linux"))]
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ESRCH) => Ok(false),
        Some(libc::EPERM) => Ok(true),
        _ => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn linux_group_has_live_members(group: libc::pid_t) -> io::Result<bool> {
    // Linux keeps an exited group member visible to killpg(0) until its parent
    // waits. Read its state without reaping a child that belongs to that parent.
    let mut saw_exited = false;
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        let pgid = unsafe { libc::getpgid(pid) };
        if pgid < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                continue;
            }
            return Err(error);
        }
        if pgid != group {
            continue;
        }
        let stat = match fs::read(entry.path().join("stat")) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        // comm can contain spaces, ')' and non-UTF8 bytes. Fields following
        // its final ')' are ASCII. Recheck pgrp in that same status snapshot.
        let fields = stat
            .iter()
            .rposition(|byte| *byte == b')')
            .and_then(|end| std::str::from_utf8(&stat[end + 1..]).ok())
            .ok_or_else(|| io::Error::other("Invalid service process status"))?;
        let mut fields = fields.split_ascii_whitespace();
        let state = fields
            .next()
            .ok_or_else(|| io::Error::other("Missing service process state"))?;
        let observed_group: libc::pid_t = fields
            .nth(1)
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| io::Error::other("Missing service process group"))?;
        if observed_group == group {
            if !matches!(state, "Z" | "X") {
                return Ok(true);
            }
            // A leader can call pthread_exit while another thread continues.
            // num_threads is field 20, following the observed pgrp (field 5).
            let threads: usize = fields
                .nth(14)
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| io::Error::other("Missing service thread count"))?;
            if threads > 1 {
                return Ok(true);
            }
            saw_exited = true;
        }
    }
    if !saw_exited {
        // No positive observation: the group may have gone away during the
        // scan. Do not infer absence from an empty process listing.
        return Ok(unsafe { libc::kill(-group, 0) } == 0
            || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH));
    }
    // A restricted procfs can omit processes of other users entirely.
    let mounts = fs::read_to_string("/proc/self/mounts")?;
    Ok(!mounts.lines().any(|line| {
        let mut fields = line.split_ascii_whitespace();
        fields.nth(1) == Some("/proc")
            && fields.next() == Some("proc")
            && fields.next().is_some_and(|opts| {
                !opts
                    .split(',')
                    .any(|v| v.starts_with("hidepid=") && !matches!(v, "hidepid=0" | "hidepid=off"))
            })
    }))
}

fn unfinished_launches(directory: &Path) -> io::Result<bool> {
    let hosts = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for host in hosts {
        let host = host?;
        if !host.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(host.path())? {
            let entry = entry?;
            let marker = entry.path();
            if marker
                .extension()
                .is_none_or(|extension| extension != "owner")
            {
                continue;
            }
            #[cfg(unix)]
            if entry.file_type()?.is_file() {
                use std::io::Read;
                use std::os::unix::fs::OpenOptionsExt;
                let file = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(&marker)?;
                let mut bytes = String::new();
                file.take(64).read_to_string(&mut bytes)?;
                let group = bytes
                    .strip_prefix("pgid ")
                    .and_then(|value| value.strip_suffix('\n'))
                    .and_then(|value| value.parse::<libc::pid_t>().ok())
                    .filter(|id| *id > 1);
                if let Some(group) = group {
                    if process_group_busy(group)? {
                        return Ok(true);
                    }
                    // Recovery only probes. The anchored session cleanup
                    // removes the abandoned marker along with its log.
                    continue;
                }
            }
            // The owner exited before recording the group, or its Windows Job
            // handle is no longer available to prove all members have exited.
            return Err(io::Error::other(format!(
                "Exit of the process group for development service {} / {} is unconfirmed.",
                host.file_name().to_string_lossy(),
                entry.file_name().to_string_lossy()
            )));
        }
    }
    Ok(false)
}

pub fn busy(directory: &Path) -> io::Result<bool> {
    let lease = match OpenOptions::new()
        .read(true)
        .write(true)
        .open(directory.join("active.lock"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return unfinished_launches(directory)
        }
        Err(error) => return Err(error),
    };
    match FileExt::try_lock_exclusive(&lease) {
        Ok(()) => unfinished_launches(directory),
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_leases_end_only_after_the_last_service_stops() {
        let tmp = tempfile::tempdir().unwrap();
        let directory = session_directory(tmp.path(), "session:test");
        assert!(!busy(&directory).unwrap());
        let first = claim(&directory).unwrap();
        let second = claim(&directory).unwrap();
        drop(first);
        assert!(busy(&directory).unwrap());
        assert!(!busy(&session_directory(tmp.path(), "session:elsewhere")).unwrap());
        drop(second);
        assert!(!busy(&directory).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn crashed_owner_keeps_its_live_process_group_tracked() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        const MODE: &str = "ACHBIT_TEST_SERVICE_CRASH_MODE";
        const STORE: &str = "ACHBIT_TEST_SERVICE_CRASH_STORE";
        let subprocess = |mode: &str, store: &Path| {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "development_service::tests::crashed_owner_keeps_its_live_process_group_tracked"])
                .env(MODE, mode).env(STORE, store);
            command
        };
        let Ok(mode) = std::env::var(MODE) else {
            let tmp = tempfile::tempdir().unwrap();
            assert!(subprocess("supervisor", tmp.path())
                .status()
                .unwrap()
                .success());
            return;
        };
        let store = PathBuf::from(std::env::var_os(STORE).unwrap());
        let host = store.join("owned-test-host");
        let ready = store.join("ready");
        if mode == "owner" {
            fs::create_dir(&host).unwrap();
            let mut launch = ServiceLaunch::begin(&host, "development-1").unwrap();
            let mut command = Command::new("/bin/cat");
            command.stdin(Stdio::inherit()).stdout(Stdio::null());
            let process = crate::process::spawn_owned_host_process(&mut command).unwrap();
            launch.started(&process).unwrap();
            fs::write(&ready, process.child.id().to_string()).unwrap();
            std::thread::sleep(Duration::from_secs(10));
            return;
        }
        // Adopt and reap only this isolated test's orphan on Linux. macOS
        // launchd reaps it; an unprivileged container's PID 1 may not.
        #[cfg(target_os = "linux")]
        assert_eq!(
            unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) },
            0
        );
        let mut owner = subprocess("owner", &store)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let service_input = owner.stdin.take().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists() {
            assert!(Instant::now() < deadline, "Service did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        owner.kill().unwrap();
        owner.wait().unwrap();
        assert!(
            busy(&store).unwrap(),
            "Owner lock is gone but its service is running"
        );
        drop(service_input);
        #[cfg(target_os = "linux")]
        {
            let pid: libc::pid_t = fs::read_to_string(&ready).unwrap().parse().unwrap();
            let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
            assert_eq!(
                unsafe {
                    libc::waitid(
                        libc::P_PID,
                        pid as _,
                        info.as_mut_ptr(),
                        libc::WEXITED | libc::WNOWAIT,
                    )
                },
                0
            );
            assert!(!busy(&store).unwrap(), "Only a waitable zombie remains");
            assert_eq!(unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) }, pid);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while busy(&store).unwrap() {
            assert!(Instant::now() < deadline, "Service group did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(host.join("development-1.owner").exists());
        drop(ServiceLaunch::begin(&host, "development-2").unwrap());
        let error = busy(&store).unwrap_err().to_string();
        assert!(
            error.contains("process group") && error.contains("is unconfirmed"),
            "{error}"
        );
    }
}
