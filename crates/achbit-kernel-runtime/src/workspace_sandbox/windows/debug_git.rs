//! Offline native Git for the Debug fetch verifier. The LPAC gets no repository
//! or controller file capability. All communication with the parent uses pipes.
use super::{acl, grant_kind, profile, runner, state, windows_policy, Trace};
use crate::file_access::{process_visible_path, FileAccessScope};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::windows::{ffi::OsStringExt, fs::MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Com::CoTaskMemFree,
    UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_ProgramFilesX64, FOLDERID_Windows, SHGetKnownFolderPath,
    },
};

const UNAVAILABLE: &str = "git_fetch_worker_unavailable";
const BAD: &str = "git_fetch_verify_failed";
const IO_LIMIT: &str = "git_fetch_verifier_io_limit";

fn folder(id: &windows_sys::core::GUID) -> Result<PathBuf, &'static str> {
    unsafe {
        let mut raw = std::ptr::null_mut();
        let result = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw);
        if result < 0 || raw.is_null() {
            CoTaskMemFree(raw.cast());
            return Err(UNAVAILABLE);
        }
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let path = OsString::from_wide(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw.cast());
        Ok(PathBuf::from(path))
    }
}

fn plain_path(path: &Path) -> Result<PathBuf, &'static str> {
    for ancestor in path.ancestors() {
        let meta = fs::symlink_metadata(ancestor).map_err(|_| UNAVAILABLE)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(UNAVAILABLE);
        }
    }
    path.canonicalize().map_err(|_| UNAVAILABLE)
}

fn read_output(
    file: impl Read,
    limit: usize,
    failed: &AtomicBool,
) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    let read = file.take(limit as u64 + 1).read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > limit {
        failed.store(true, Ordering::Release);
        return Err(IO_LIMIT);
    }
    Ok(bytes)
}

fn command(git: &Path, directory: &Path, args: &[&str]) -> Result<Command, &'static str> {
    let drive = directory.ancestors().last().ok_or(UNAVAILABLE)?;
    if !directory.is_absolute() || directory == drive {
        return Err(BAD);
    }
    let mut cmd = Command::new(git);
    // With a directory operand, init --bare chdirs there and calls getcwd again.
    // With no operand it keeps both the volume-root cwd and the supplied GIT_DIR.
    if args.first() == Some(&"init") {
        cmd.args(args.strip_suffix(&["."]).ok_or(BAD)?);
    } else {
        cmd.args(args);
    }
    cmd.current_dir(drive).env_clear().env("GIT_DIR", directory);
    Ok(cmd)
}

/// Called only for fixed verification subcommands over a controller-created, empty bare repository.
pub fn verify(
    quarantine: &Path,
    args: &[&str],
    input: Option<File>,
    check: &dyn Fn() -> Result<(), &'static str>,
    deadline: Instant,
) -> Result<Vec<u8>, &'static str> {
    check()?;
    let deadline = deadline.min(Instant::now() + Duration::from_secs(20));
    if Instant::now() >= deadline {
        return Err("git_fetch_timeout");
    }
    let quarantine = plain_path(quarantine)?;
    let stage = quarantine.parent().ok_or(BAD)?;
    let bin = folder(&FOLDERID_ProgramFilesX64)?.join(r"Git\mingw64\bin");
    let git = plain_path(&bin.join("git.exe"))?;
    let runtime = git.parent().ok_or(UNAVAILABLE)?;
    let files = FileAccessScope {
        read: vec![runtime.to_owned()],
        ..Default::default()
    };
    let mut grants = windows_policy::grants(&quarantine, "read", None, &quarantine, &git, &files)
        .map_err(|_| UNAVAILABLE)?;
    for grant in &mut grants {
        if grant.path.starts_with(stage) {
            grant.ephemeral = true;
        }
    }
    let state = state::state().map_err(|_| UNAVAILABLE)?;
    let name = format!("{}.GitVerify", state.profile_name(false));
    state.record_profile(&name).map_err(|_| UNAVAILABLE)?;
    let profile = profile::Profile::open(&name).map_err(|_| UNAVAILABLE)?;
    let mut names = Vec::new();
    let mut indices = Vec::new();
    for grant in &grants {
        let name = state.capability_name(
            grant_kind(grant.access),
            (grant.access != windows_policy::Access::Traverse).then_some(grant.path.as_path()),
        );
        let index = names
            .iter()
            .position(|known| known == &name)
            .unwrap_or_else(|| {
                names.push(name);
                names.len() - 1
            });
        indices.push(index);
    }
    let capabilities = profile::Capabilities::derive(&names).map_err(|_| UNAVAILABLE)?;
    let directory = process_visible_path(&quarantine);
    let mut cmd = command(&process_visible_path(&git), &directory, args)?;
    cmd.env("SystemRoot", folder(&FOLDERID_Windows)?)
        .env("LOCALAPPDATA", folder(&FOLDERID_LocalAppData)?)
        .env("PATH", process_visible_path(runtime))
        .env("TEMP", &directory)
        .env("TMP", &directory)
        .env("LC_ALL", "C")
        .env("HOME", &directory)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOC_LIMIT", "64m")
        .env("GIT_CEILING_DIRECTORIES", process_visible_path(stage));
    let mut child = runner::spawn(
        &cmd,
        false,
        &profile,
        &capabilities,
        &mut Trace::native(false),
        |token, job| {
            job.restrict_git_verifier().map_err(|e| e.to_string())?;
            let entries: Vec<_> = grants
                .iter()
                .zip(indices.iter())
                .map(|(g, i)| (g, capabilities.sid(*i)))
                .collect();
            acl::ensure(&entries, token, state)?;
            acl::check_verifier_stage(token, stage, &quarantine)
        },
    )
    .map_err(|_| UNAVAILABLE)?;
    let mut stdin = child.stdin.take().ok_or(UNAVAILABLE)?;
    let stdout = child.stdout.take().ok_or(UNAVAILABLE)?;
    let stderr = child.stderr.take().ok_or(UNAVAILABLE)?;
    let failed = &AtomicBool::new(false);
    std::thread::scope(move |scope| {
        let writer = std::thread::Builder::new()
            .spawn_scoped(scope, move || -> io::Result<()> {
                if let Some(file) = input {
                    const LIMIT: u64 = 8 * 1024 * 1024;
                    if io::copy(&mut file.take(LIMIT + 1), &mut stdin)? > LIMIT {
                        failed.store(true, Ordering::Release);
                        return Err(io::Error::other("verifier input limit"));
                    }
                }
                Ok(())
            })
            .map_err(|_| UNAVAILABLE)?;
        let out = std::thread::Builder::new()
            .spawn_scoped(scope, move || read_output(stdout, 512 * 1024, failed))
            .map_err(|_| UNAVAILABLE)?;
        let err = std::thread::Builder::new()
            .spawn_scoped(scope, move || read_output(stderr, 64 * 1024, failed))
            .map_err(|_| UNAVAILABLE)?;
        let status = loop {
            if let Err(code) = check() {
                break Err(code);
            }
            if Instant::now() >= deadline {
                break Err("git_fetch_timeout");
            }
            if failed.load(Ordering::Acquire) {
                break Err(IO_LIMIT);
            }
            match child.poll() {
                Err(_) => break Err(UNAVAILABLE),
                Ok(Some(0)) => break Ok(()),
                Ok(Some(_)) => break Err(BAD),
                Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            }
        };
        let cleanup = child.stop();
        drop(child); // Close the kill-on-close job before joining the pipe workers.
        if cleanup.is_err() {
            return Err("git_fetch_worker_reap_failed");
        }
        status?;
        writer.join().map_err(|_| BAD)?.map_err(|_| BAD)?;
        err.join().map_err(|_| BAD)??;
        out.join().map_err(|_| BAD)?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_cwd_needs_no_project_access_and_init_targets_only_the_bare_directory() {
        let git = Path::new(r"C:\Program Files\Git\mingw64\bin\git.exe");
        let directory = Path::new(r"D:\private\operation\quarantine");
        let init = command(git, directory, &["init", "--bare", "."]).unwrap();
        assert_eq!(init.get_program(), git);
        assert_eq!(init.get_current_dir(), Some(Path::new(r"D:\")));
        assert!(init.get_args().eq(["init", "--bare"]));
        assert!(init
            .get_envs()
            .any(|(key, value)| key == "GIT_DIR" && value == Some(directory.as_os_str())));
        assert!(command(git, directory, &["init", "--bare", "elsewhere"]).is_err());
        let read = command(git, directory, &["cat-file", "-t", "example"]).unwrap();
        assert_eq!(read.get_args().count(), 3);
        assert_eq!(read.get_current_dir(), init.get_current_dir());
    }

    #[test]
    fn a_full_output_window_is_kept_but_one_extra_byte_stops_collection() {
        let failed = AtomicBool::new(false);
        assert_eq!(read_output(&b"1234"[..], 4, &failed).unwrap(), b"1234");
        assert!(!failed.load(Ordering::Acquire));
        assert_eq!(
            read_output(&b"12345"[..], 4, &failed).unwrap_err(),
            IO_LIMIT
        );
        assert!(failed.load(Ordering::Acquire));
    }
}
