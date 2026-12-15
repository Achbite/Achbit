//! A fresh guardian owns the command and remains its group leader on a pipe or PTY.
//! On unexpected Host exit only this live guardian can stop its own Host Shell group.
//! macOS workspace commands also retain the existing sandbox scope cleanup.
#[cfg(any(target_os = "macos", test))]
mod external_image;
mod host_group;
#[cfg(target_os = "macos")]
mod macos_image;
#[cfg(target_os = "macos")]
pub use macos_image::retain_workspace_shell_owner;
mod receipt;
#[cfg(target_os = "macos")]
use super::terminate_process_scope;
use super::{exit_wait, AgentShellTempDir, PreparedShellCommand};
#[cfg(target_os = "macos")]
use crate::workspace_sandbox::MACOS_SANDBOX_EXEC;
use achbit_kernel_abi::{KernelError, KernelResult};
pub(super) use receipt::Receipt;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::io::Write;
#[cfg(target_os = "macos")]
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const ENTRY: &str = "--workspace-shell-guardian";
static HOST: OnceLock<ShellOwner> = OnceLock::new();

struct ShellOwner {
    binary: PathBuf,
    #[cfg(target_os = "macos")]
    identity: (u64, u64),
}

/// Called before the Host creates its async runtime or launches a shell.
pub fn initialize_workspace_shell_owner() -> io::Result<()> {
    let binary = std::env::current_exe()?;
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(OsStr::new(ENTRY)) {
        let status = supervise(&binary, args)?;
        if let Some(signal) = status.signal() {
            // Propagate the child's signal-shaped wait status to the pipe/PTY owner.
            unsafe {
                let mut one = std::mem::zeroed();
                libc::sigemptyset(&mut one);
                libc::sigaddset(&mut one, signal);
                libc::signal(signal, libc::SIG_DFL);
                libc::sigprocmask(libc::SIG_UNBLOCK, &one, std::ptr::null_mut());
                libc::raise(signal);
            }
        }
        std::process::exit(status.code().unwrap_or(125));
    }
    #[cfg(target_os = "macos")]
    let metadata = binary.metadata()?;
    HOST.set(ShellOwner {
        binary,
        #[cfg(target_os = "macos")]
        identity: (metadata.dev(), metadata.ino()),
    })
    .map_err(|_| io::Error::other("workspace Shell owner already registered"))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid Shell owner or temporary directory",
    )
}

fn owned_root<'a>(temp: &'a Path, scope: &str) -> io::Result<&'a Path> {
    let name = OsString::from(format!("achbit-agent-shell-{scope}"));
    if temp.file_name() == Some(&name) {
        return Ok(temp);
    }
    // The isolation probe keeps test evidence beside its scratch until it verifies the result.
    if temp.file_name() == Some(OsStr::new("scratch")) {
        if let Some(parent) = temp.parent().filter(|dir| dir.file_name() == Some(&name)) {
            return Ok(parent);
        }
    }
    Err(invalid())
}

pub(super) fn wrap(
    command: PreparedShellCommand,
    execution_scope: &str,
    temporary: &Path,
    owner_root: &AgentShellTempDir,
) -> KernelResult<(PreparedShellCommand, Option<Receipt>)> {
    let Some(host) = HOST.get() else {
        return Ok((command, None));
    };
    let host_shell = execution_scope == "host";
    // Linux workspace execution already has a bubblewrap death watch. Exiting
    // PID 1 also terminates all other processes in its PID namespace.
    if cfg!(target_os = "linux") && (!host_shell || std::process::id() == 1) {
        return Ok((command, None));
    };
    #[cfg(target_os = "linux")]
    let program = host.binary.clone();
    #[cfg(target_os = "macos")]
    let program = host
        .guardian_binary()
        .map_err(|e| KernelError::Other(format!("Shell owner image: {e}")))?;
    let scope = owner_root.scope.as_str();
    let root = owned_root(temporary, scope)
        .and_then(fs::symlink_metadata)
        .map_err(|e| KernelError::Other(format!("Shell scratch identity: {e}")))?;
    #[cfg(target_os = "macos")]
    if !host_shell && command.program != Path::new(MACOS_SANDBOX_EXEC) {
        return Err(KernelError::Other(
            "Workspace Shell requires its original sandbox".into(),
        ));
    }
    if !root.is_dir() || (root.dev(), root.ino()) != owner_root.identity {
        return Err(KernelError::Other(
            "Shell requires its original scratch".into(),
        ));
    }
    let receipt = Receipt::create(temporary, host_shell)
        .map_err(|e| KernelError::Other(format!("Shell launch receipt: {e}")))?;
    let receipt_inode = receipt
        .inode()
        .map_err(|e| KernelError::Other(e.to_string()))?;
    let mut args = vec![
        ENTRY.into(),
        std::process::id().to_string().into(),
        scope.into(),
        temporary.as_os_str().into(),
        owner_root.identity.0.to_string().into(),
        owner_root.identity.1.to_string().into(),
        receipt_inode.to_string().into(),
        execution_scope.into(),
        command.program.into_os_string(),
    ];
    args.extend(command.arguments);
    Ok((
        PreparedShellCommand {
            program,
            arguments: args,
        },
        Some(receipt),
    ))
}

fn number<T: std::str::FromStr>(args: &mut impl Iterator<Item = OsString>) -> io::Result<T> {
    args.next()
        .and_then(|x| x.to_str()?.parse().ok())
        .ok_or_else(invalid)
}

#[cfg(target_os = "linux")]
fn same_executable(owner: i32, binary: &Path) -> io::Result<bool> {
    let origin = fs::metadata(format!("/proc/{owner}/exe"))?;
    let own = binary.metadata()?;
    Ok(origin.dev() == own.dev() && origin.ino() == own.ino())
}

#[cfg(target_os = "macos")]
fn same_executable(owner: i32, binary: &Path) -> io::Result<bool> {
    let mut bytes = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let size = unsafe { libc::proc_pidpath(owner, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    if size <= 0 {
        return Err(io::Error::last_os_error());
    }
    let len = bytes.iter().position(|b| *b == 0).unwrap_or(size as usize);
    let path = Path::new(OsStr::from_bytes(&bytes[..len]));
    let origin = path.metadata()?;
    let own = binary.metadata()?;
    Ok(origin.dev() == own.dev() && origin.ino() == own.ino())
}

pub(super) fn remove_owned(root: &Path, device: u64, inode: u64) -> io::Result<()> {
    match fs::symlink_metadata(root) {
        Ok(meta) if meta.is_dir() && (meta.dev(), meta.ino()) == (device, inode) => {
            fs::remove_dir_all(root)
        }
        Ok(_) => Err(invalid()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn block_terminal_signals() -> io::Result<libc::sigset_t> {
    // Closing a PTY master on Host death also sends SIGHUP to its foreground
    // group. The guardian must be able to finish; sandbox-exec gets the original mask.
    unsafe {
        let mut signals = std::mem::zeroed();
        let mut prior = std::mem::zeroed();
        libc::sigemptyset(&mut signals);
        for signo in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM] {
            libc::sigaddset(&mut signals, signo);
        }
        if libc::sigprocmask(libc::SIG_BLOCK, &signals, &mut prior) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(prior)
    }
}

fn reap(child: &mut Child) -> io::Result<ExitStatus> {
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    // The child cannot be recycled while unreaped. This also covers an
    // executor interrupted before it has installed its sandbox profile.
    child.kill()?;
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= end {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "workspace Shell child did not exit",
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn supervise(binary: &Path, mut args: impl Iterator<Item = OsString>) -> io::Result<ExitStatus> {
    let owner: i32 = number(&mut args)?;
    let scope = args
        .next()
        .and_then(|v| v.into_string().ok())
        .ok_or_else(invalid)?;
    let scratch = PathBuf::from(args.next().ok_or_else(invalid)?);
    let device = number(&mut args)?;
    let inode = number(&mut args)?;
    let receipt_inode = number(&mut args)?;
    let execution_scope = args.next().ok_or_else(invalid)?;
    let program = PathBuf::from(args.next().ok_or_else(invalid)?);
    let host_shell = match execution_scope.to_str() {
        Some("host") if unsafe { libc::getpgrp() == libc::getpid() } => true,
        #[cfg(target_os = "macos")]
        Some("workspace") if program == Path::new(MACOS_SANDBOX_EXEC) => false,
        _ => return Err(invalid()),
    };
    let tail = scope
        .strip_prefix(&format!("com.achbit.process-scope.{owner}."))
        .ok_or_else(invalid)?;
    let parts: Vec<_> = tail.split('.').collect();
    if owner <= 1
        || parts.len() != 2
        || !parts
            .iter()
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
    {
        return Err(invalid());
    }
    let root = owned_root(&scratch, &scope)?;
    let (_directory, identity) = super::shell_scratch::pin_directory(root)?;
    if identity != (device, inode) {
        return Err(invalid());
    }
    if unsafe { libc::getppid() } != owner || !same_executable(owner, binary)? {
        return Err(invalid());
    }
    let mask = block_terminal_signals()?;
    let owner_exit = exit_wait::watch_pid(owner as u32)?;
    // Recheck parentage *after* installing the exit watch. If the PID was recycled
    // in between, this process is already reparented and must not launch.
    if (cfg!(target_os = "macos") && owner_exit.is_none()) || unsafe { libc::getppid() } != owner {
        remove_owned(root, device, inode)?;
        return Err(io::Error::other("Shell owner exited before launch"));
    }
    let mut launch = receipt::take(&scratch, device, receipt_inode)?;
    let group = host_shell.then(host_group::Group::own);
    let mut cmd = Command::new(program);
    cmd.args(args);
    // Inherit stdin, pipes, foreground group, controlling TTY, working directory
    // and the complete prepared environment unchanged.
    unsafe {
        cmd.pre_exec(move || {
            if libc::sigprocmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut()) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = write!(launch, "could not spawn Shell backend: {e}");
            return Err(e);
        }
    };
    let observed = launch.write_all(b"1").and_then(|_| match owner_exit {
        Some(exit) => exit_wait::wait_for_child_or_fd(&child, &exit),
        None => {
            // Older Linux kernels can lack pidfds. Observe actual parentage
            // and the unreaped child directly, never an archived PID.
            while unsafe { libc::getppid() } == owner && child.try_wait()?.is_none() {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(unsafe { libc::getppid() } != owner)
        }
    });
    let status = reap(&mut child);
    // The exit event can arrive just before the OS updates parentage.
    let owner_gone = matches!(observed, Ok(true)) || unsafe { libc::getppid() } != owner;
    if let Some(group) = group {
        return group.finish(observed.and(status), launch, || {
            let removed = remove_owned(root, device, inode);
            // A live Host retries against the same inode and reports any error.
            if owner_gone {
                removed
            } else {
                Ok(())
            }
        });
    }
    #[cfg(target_os = "macos")]
    {
        let cleanup = terminate_process_scope(&scope).map_err(io::Error::other);
        // Parent-side cleanup stays an idempotent fallback. A normal health check
        // still needs its verification evidence when its child finishes.
        let removed = if cleanup.is_ok()
            && status.is_ok()
            && (scratch == root || owner_gone || unsafe { libc::getppid() } != owner)
        {
            remove_owned(root, device, inode)
        } else {
            Ok(())
        };
        // When the Host is alive it performs both cleanup checks itself and
        // records their errors alongside the original shell outcome.
        if owner_gone || unsafe { libc::getppid() } != owner {
            cleanup?;
            removed?;
        }
    }
    let status = observed.and(status);
    match &status {
        Ok(_) => launch.write_all(b"C")?,
        Err(error) => write!(
            launch,
            "guardian could not observe or reap Shell backend: {error}"
        )?,
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_fast_guardian_failure_cannot_become_the_shells_exit_125() {
        let scope = super::super::new_process_scope_id();
        let temp = super::super::AgentShellTempDir::create(None, &scope).unwrap();
        let launch = Receipt::create(temp.path(), false).unwrap();
        let mut writer =
            receipt::take(temp.path(), temp.identity.0, launch.inode().unwrap()).unwrap();
        writer.write_all(b"1failed to watch child").unwrap();
        launch.confirm(std::process::id()).unwrap();
        let err = Receipt::completed(
            Some(&launch),
            Ok((ExitStatus::from_raw(125 << 8), false, false)),
        )
        .unwrap_err();
        assert!(err.to_string().contains("failed to watch child"));
        assert_eq!(
            Receipt::completed(
                Some(&launch),
                Ok((ExitStatus::from_raw(125 << 8), false, true))
            )
            .unwrap(),
            (ExitStatus::from_raw(125 << 8), false, true)
        );
        let ok = Receipt::create(temp.path(), false).unwrap();
        let mut writer = receipt::take(temp.path(), temp.identity.0, ok.inode().unwrap()).unwrap();
        writer.write_all(b"1C").unwrap();
        assert_eq!(
            Receipt::completed(
                Some(&ok),
                Ok((ExitStatus::from_raw(125 << 8), false, false))
            )
            .unwrap(),
            (ExitStatus::from_raw(125 << 8), false, false)
        );
    }
    #[test]
    fn cleanup_requires_the_exact_created_directory() {
        let scope = super::super::new_process_scope_id();
        let temp = super::super::AgentShellTempDir::create(None, &scope).unwrap();
        let scope = scope.as_str();
        let root = temp.path().join(format!("achbit-agent-shell-{scope}"));
        fs::create_dir(&root).unwrap();
        assert_eq!(owned_root(&root.join("scratch"), scope).unwrap(), root);
        assert!(owned_root(&root.join("unrelated"), scope).is_err());
        let meta = fs::metadata(&root).unwrap();
        fs::rename(&root, temp.path().join("old")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(remove_owned(&root, meta.dev(), meta.ino()).is_err());
        assert!(root.is_dir());
        let mut host_temp = super::super::AgentShellTempDir::create(
            Some(temp.path()),
            &super::super::new_process_scope_id(),
        )
        .unwrap();
        let original = host_temp.path().to_owned();
        fs::rename(&original, temp.path().join("previous")).unwrap();
        fs::create_dir(&original).unwrap();
        fs::write(original.join("keep"), "other ownership").unwrap();
        assert!(host_temp.remove().is_err());
        assert_eq!(
            fs::read_to_string(original.join("keep")).unwrap(),
            "other ownership"
        );
    }
}
