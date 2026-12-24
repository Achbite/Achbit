use super::environment::PRIVATE_HOST_ENV;
#[cfg(target_os = "macos")]
use super::scope::macos_process_group_has_no_live_members;
use super::*;
use portable_pty::CommandBuilder;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::process::Stdio;

#[test]
fn model_shells_drop_ambient_host_credentials_and_retain_other_host_environment() {
    use std::ffi::OsStr;
    let host = || AgentShellEnvironment {
        clear: false,
        values: Vec::new(),
    };
    let mut piped = Command::new("node");
    let mut terminal = CommandBuilder::new("node");
    for name in PRIVATE_HOST_ENV {
        piped.env(name, "synthetic-marker");
        terminal.env(name, "synthetic-marker");
    }
    let marker = "ACHBIT_TEST_ORDINARY_VARIABLE";
    piped.env(marker, "present");
    terminal.env(marker, "present");
    host().apply_to_command(&mut piped);
    host().apply_to_terminal(&mut terminal);
    // Inspect the real child environment without echoing any values.
    piped.arg("-e").arg("process.exit(process.argv.slice(1).every(k => process.env[k] === undefined) && process.env.ACHBIT_TEST_ORDINARY_VARIABLE === 'present' ? 0 : 1)")
        .args(PRIVATE_HOST_ENV);
    assert!(piped.status().unwrap().success());
    for name in PRIVATE_HOST_ENV {
        assert!(terminal.get_env(name).is_none());
    }
    assert_eq!(terminal.get_env(marker), Some(OsStr::new("present")));
}

#[test]
fn workspace_shell_environment_is_shared_and_uses_program_visible_paths() {
    let root = std::env::temp_dir().join(new_process_scope_id());
    let (workspace, scratch, home, cache) = (
        root.join("workspace"),
        root.join("scratch"),
        root.join("home"),
        root.join("cache"),
    );
    for path in [&workspace, &scratch] {
        fs::create_dir_all(path).unwrap();
    }
    let canonical = |path: &Path| path.canonicalize().unwrap();
    let files = crate::file_access::FileAccessScope {
        home: Some(home.clone()),
        cache: Some(cache.clone()),
        ..Default::default()
    };
    let environment = agent_shell_environment(
        Path::new("shell"),
        "workspace",
        false,
        "bin",
        &canonical(&workspace),
        &canonical(&scratch),
        &files,
    )
    .unwrap();
    assert!(environment.clear);
    let value = |key: &str| {
        environment
            .values
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.to_string_lossy().into_owned())
    };
    for key in ["TEMP", "ACHBIT_WORKSPACE_ROOT", "HOME"] {
        let path = value(key).unwrap();
        assert!(!path.starts_with(r"\\?\"), "{key}={path}");
    }
    assert_eq!(value("GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
    assert_eq!(
        value("NPM_CONFIG_CACHE"),
        Some(cache.join("npm").to_string_lossy().into_owned())
    );
    assert_eq!(
        value("CARGO_HOME"),
        Some(cache.join("cargo").to_string_lossy().into_owned())
    );
    assert!(cache.join("pip").is_dir() && home.is_dir());
    let names: Vec<_> = environment
        .values
        .iter()
        .map(|(name, _)| name.to_string_lossy().to_lowercase())
        .collect();
    let mut unique = names.clone();
    unique.sort();
    unique.dedup();
    assert!(
        cfg!(not(windows)) || unique.len() == names.len(),
        "duplicate Windows names: {names:?}"
    );
    let host = agent_shell_environment(
        Path::new("shell"),
        "host",
        false,
        "bin",
        &canonical(&workspace),
        &canonical(&scratch),
        &files,
    )
    .unwrap();
    assert!(!host.clear);
    assert!(!host
        .values
        .iter()
        .any(|(name, _)| name == "HOME" || name == "NPM_CONFIG_CACHE"));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn cleanup_accepts_an_exited_group_without_resignalling_a_reaped_child() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "read ready; exit 7"])
        .stdin(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    #[cfg(target_os = "macos")]
    assert!(!macos_process_group_has_no_live_members(child.id() as i32));
    child.stdin.take().unwrap().write_all(b"ready\n").unwrap();
    // Observe exit without reaping so the group deterministically contains a zombie.
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
    let observed = unsafe {
        libc::waitid(
            libc::P_PID,
            child.id() as libc::id_t,
            info.as_mut_ptr(),
            libc::WEXITED | libc::WNOWAIT,
        )
    };
    let signal_result = signal_process_group(child.id(), UNIX_SIGTERM);
    let result = terminate_child(&mut child);
    let _ = child.wait();
    assert_eq!(observed, 0);
    signal_result.unwrap();
    assert_eq!(result.unwrap().code(), Some(7));
}

#[cfg(unix)]
#[tokio::test]
async fn unix_pipe_drains_final_bytes_without_waiting_for_an_unrelated_writer() {
    use std::os::fd::AsRawFd;

    // Start with blocking descriptors like a child's stdio, not Tokio's nonblocking defaults.
    let (sender, receiver) = tokio::net::unix::pipe::pipe().unwrap();
    let reader = fs::File::from(receiver.into_blocking_fd().unwrap());
    let writer = fs::File::from(sender.into_blocking_fd().unwrap());
    set_raw_fd_nonblocking(reader.as_raw_fd(), "stdout").unwrap();
    assert_pipe_drains_before_eof(reader, writer);
}

#[cfg(windows)]
#[test]
fn windows_pipe_drains_final_bytes_without_waiting_for_an_unrelated_writer() {
    use std::os::windows::io::FromRawHandle;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Pipes::CreatePipe;

    let (mut read, mut write) = (null_mut(), null_mut());
    // Use the same synchronous, anonymous pipe as the workspace launcher.
    assert_ne!(unsafe { CreatePipe(&mut read, &mut write, null(), 0) }, 0);
    let reader = unsafe { fs::File::from_raw_handle(read) };
    let writer = unsafe { fs::File::from_raw_handle(write) };
    assert_pipe_drains_before_eof(output::WindowsPipe(reader), writer);
}

#[cfg(any(unix, windows))]
fn assert_pipe_drains_before_eof(reader: impl Read + Send + 'static, mut writer: fs::File) {
    let extra_writer = writer.try_clone().unwrap();
    let archive = tempfile::NamedTempFile::new().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (started, first_output) = std::sync::mpsc::channel();
    let task = spawn_output_reader(
        reader,
        archive.reopen().unwrap(),
        BASH_OUTPUT_LIMIT_BYTES,
        stop.clone(),
        KernelProgressSink::new(move |_| {
            let _ = started.send(());
        }),
        "stdout",
        false,
    );
    writer.write_all(b"first ").unwrap();
    first_output.recv_timeout(Duration::from_secs(3)).unwrap();
    writer.write_all(b"last").unwrap();
    drop(writer);
    stop.store(true, AtomicOrdering::Release);
    task.thread().unpark();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !task.is_finished() && Instant::now() < deadline {
        thread::sleep(PROCESS_POLL_INTERVAL);
    }
    let finished = task.is_finished();
    // Even on a regression, let the blocked reader exit before failing.
    drop(extra_writer);
    let result = join_output_reader(task, "stdout").unwrap();
    assert_eq!(result.bytes, b"first last");
    assert_eq!(fs::read(archive.path()).unwrap(), result.bytes);
    assert!(finished, "capture waited for EOF after process cleanup");
}

#[test]
fn child_exit_drains_final_output_even_if_a_pipe_stays_open() {
    struct FinishingPipe {
        stop: Arc<AtomicBool>,
        reads: usize,
        stays_open: bool,
    }

    impl Read for FinishingPipe {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            match self.reads {
                1 => {
                    // This read observed an empty pipe before the final writes and child exit.
                    self.stop.store(true, AtomicOrdering::Release);
                    thread::current().unpark();
                    Err(std::io::ErrorKind::WouldBlock.into())
                }
                2 | 3 => {
                    let bytes = if self.reads == 2 {
                        b"final ".as_slice()
                    } else {
                        b"bytes"
                    };
                    buffer[..bytes.len()].copy_from_slice(bytes);
                    Ok(bytes.len())
                }
                _ if !self.stays_open => Ok(0),
                4..=12 => Err(std::io::ErrorKind::WouldBlock.into()),
                _ => Err(std::io::Error::other(
                    "kept polling an empty pipe after child exit",
                )),
            }
        }
    }

    for (stream, stays_open) in [("stdout", true), ("stderr", false)] {
        let stop = Arc::new(AtomicBool::new(false));
        let reader = FinishingPipe {
            stop: stop.clone(),
            reads: 0,
            stays_open,
        };
        let path = std::env::temp_dir().join(new_process_scope_id());
        let handle = spawn_output_reader(
            reader,
            fs::File::create(&path).unwrap(),
            BASH_OUTPUT_LIMIT_BYTES,
            stop,
            KernelProgressSink::default(),
            stream,
            false,
        );
        let result = join_output_reader(handle, stream);
        let archived = fs::read(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(result.unwrap().bytes, b"final bytes", "{stream}");
        assert_eq!(archived, b"final bytes", "{stream} archive");
    }
}

#[test]
fn terminated_processes_report_no_exit_code() {
    let root = std::env::temp_dir().join(new_process_scope_id());
    let context = KernelToolExecutionContext {
        output_directory: Some(root.clone()),
        workspace_root: None,
        workspace_id: None,
        private_resolved_targets: Vec::new(),
        workspace_write_targets: None,
        file_access: Default::default(),
        cancellation: Default::default(),
        progress: Default::default(),
    };
    let archive = || {
        let mut context = context.clone();
        context.output_directory = Some(root.join(new_process_scope_id()));
        let archive = ShellOutputArchive::create(&context).unwrap();
        archive.open("stdout").unwrap();
        archive.open("stderr").unwrap();
        archive
    };
    let empty = || CapturedOutput {
        bytes: Vec::new(),
        truncated: false,
    };
    for (timed_out, cancelled) in [(true, false), (false, true)] {
        let result = complete_shell_output(
            "call".into(),
            "bash",
            Some(1),
            Instant::now(),
            Some(1),
            timed_out,
            cancelled,
            archive(),
            empty(),
            empty(),
        )
        .unwrap();
        assert!(result.output["exitCode"].is_null());
    }
    let exited = complete_shell_output(
        "call".into(),
        "bash",
        None,
        Instant::now(),
        Some(7),
        false,
        false,
        archive(),
        empty(),
        empty(),
    )
    .unwrap();
    assert_eq!(exited.output["exitCode"], 7);
    let signalled = complete_shell_output(
        "call".into(),
        "powershell",
        None,
        Instant::now(),
        None,
        false,
        false,
        archive(),
        empty(),
        empty(),
    )
    .unwrap();
    let error = signalled.error.unwrap();
    assert_eq!(error.code, "powershell_exit_nonzero");
    assert_eq!(
        error.message,
        "powershell command terminated without an exit status."
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn shell_cleanup_preserves_primary_error_and_execution_result() {
    let primary = KernelError::Structured {
        code: "tool_execution_cancelled",
        stage: "execution",
        message: "original cancellation".into(),
        details: serde_json::json!({"invocationId": "call-1"}),
    };
    let error = finish_shell_execution(
        Err(primary),
        Err(KernelError::Other(
            "remove owned directory: permission denied".into(),
        )),
    )
    .unwrap_err();
    let KernelError::Structured {
        code,
        message,
        details,
        ..
    } = error
    else {
        panic!("structured primary error lost")
    };
    assert_eq!(code, "tool_execution_cancelled");
    assert!(message.starts_with("original cancellation"));
    assert!(message.contains("remove owned directory: permission denied"));
    assert_eq!(details["invocationId"], "call-1");

    let result = known_failure(
        "call-2".into(),
        serde_json::json!({"exitCode": 7, "stderr": "native failure"}),
        "bash_exit_nonzero",
        "status 7",
    );
    let error = finish_shell_execution(
        Ok(result),
        Err(KernelError::Other("revoke write grant".into())),
    )
    .unwrap_err();
    let KernelError::Structured {
        code,
        message,
        details,
        ..
    } = error
    else {
        panic!("execution result lost")
    };
    assert_eq!(code, "shell_cleanup_failed");
    assert!(message.contains("bash_exit_nonzero"));
    assert!(message.contains("revoke write grant"));
    assert_eq!(details["executionResult"]["output"]["exitCode"], 7);
    assert_eq!(
        details["executionResult"]["output"]["stderr"],
        "native failure"
    );
}

#[test]
fn workspace_policy_grants_only_the_confirmed_plan_paths() {
    let root = Path::new("/fixture/workspace");
    let temporary = Path::new("/fixture/private-temp");
    let targets = [
        WorkspaceWriteTarget {
            path: PathBuf::from("/fixture/workspace/src/main.cpp"),
            directory: false,
        },
        WorkspaceWriteTarget {
            path: PathBuf::from("/fixture/workspace/build"),
            directory: true,
        },
    ];
    let policy = macos_workspace_profile(
        root,
        temporary,
        "scope-test",
        "write",
        Some(&targets),
        &crate::file_access::FileAccessScope::default(),
        None,
    )
    .unwrap();
    assert!(policy.contains("(allow file-write* (literal \"/fixture/workspace/src/main.cpp\"))"));
    assert!(policy.contains("(allow file-write* (subpath \"/fixture/workspace/build\"))"));
    assert!(!policy.contains("(allow file-write* (subpath \"/fixture/workspace\"))"));
    let read = macos_workspace_profile(
        root,
        temporary,
        "scope-test",
        "read",
        Some(&targets),
        &crate::file_access::FileAccessScope::default(),
        None,
    )
    .unwrap();
    assert!(
        !read.contains("/fixture/workspace"),
        "read mode cannot gain Plan write authority"
    );
    assert!(read.contains("(allow file-read* file-write* (subpath \"/fixture/private-temp\"))"));
    assert!(read.contains("(deny network*)"));
    assert!(read.contains("(deny file-read*)"));
    assert!(read.contains("(allow file-read-data (literal \"/\"))"));
    assert!(!read.contains("(allow file-read* (subpath \"/\"))"));
    assert!(!read.contains("(allow file-read-metadata)"));
    assert!(read.contains("(allow file-read-metadata (literal \"/fixture\"))"));
    assert!(
        !read.contains("USER_TEMP_DIR"),
        "shared host temp is not an Agent resource"
    );
}

#[test]
fn macos_toolchain_dependencies_preserve_absent_probes_and_limit_cache_access() {
    let files = crate::file_access::FileAccessScope {
        read: crate::file_access::macos_system_read_paths(),
        ..Default::default()
    };
    let directory = Path::new("/private/var/folders/test/user/T");
    let policy = macos_workspace_profile(
        Path::new("/fixture/workspace"),
        Path::new("/fixture/private-temp"),
        "scope-test",
        "read",
        None,
        &files,
        Some(directory),
    )
    .unwrap();
    for path in [
        "/etc/gitconfig",
        "/private/etc/gitconfig",
        "/var/select/developer_dir",
        "/private/var/select/developer_dir",
    ] {
        assert!(policy.contains(&format!("(allow file-read* (literal \"{path}\"))")));
    }
    let matcher = regex::Regex::new(&macos_xcrun_cache_pattern(directory).unwrap()).unwrap();
    assert!(policy.contains("(literal \"/private/var/folders/test/user/T/xcrun_db\")"));
    assert!(matcher.is_match("/private/var/folders/test/user/T/xcrun_db-7rNZgfpy"));
    assert!(!matcher.is_match("/private/var/folders/test/user/T/other-file"));
    assert!(!matcher.is_match("/private/var/folders/test/user/T/nested/xcrun_db"));
    assert!(!matcher.is_match("/private/var/folders/test/user/T/xcrun_db-child/nested"));
    assert!(policy.contains("^/var/folders/test/user/T/xcrun_db"));
    assert!(!policy
        .contains("(allow file-read* file-write* (subpath \"/private/var/folders/test/user/T\"))"));
    assert!(policy.contains("(regex #\"^/private/tmp/sh-thd-[0-9]+$\")"));
    assert!(!policy.contains("(subpath \"/private/tmp\")"));
    assert!(!policy.contains("(subpath \"/tmp\")"));
}
