use super::{
    finish,
    os::*,
    profile::{Capabilities, Profile},
    token,
};
use crate::executors::windows_job::ProcessJob;
use std::fs::File;
use std::os::windows::io::FromRawHandle;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    System::{Console::*, Pipes::CreatePipe, Threading::*},
};

#[cfg(feature = "windows-mxc")]
pub(super) mod mxc_terminal;

pub(crate) struct Child {
    process: Handle,
    job: ProcessJob,
    console: Option<Console>,
    pub(crate) stdin: Option<File>,
    pub(crate) stdout: Option<File>,
    pub(crate) stderr: Option<File>,
    active: bool,
}
impl Child {
    pub(crate) fn poll(&self) -> Result<Option<i32>, String> {
        match unsafe { WaitForSingleObject(self.process.0, 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(self.process.0, &mut code) } == 0 {
                    return Err(error("Read sandbox exit code"));
                }
                Ok(Some(code as i32))
            }
            _ => Err(error("Poll sandbox process")),
        }
    }

    pub(crate) fn stop(&mut self) -> Result<(), String> {
        if !self.active {
            return Ok(());
        }
        self.job.terminate().map_err(|error| error.to_string())?;
        if unsafe { WaitForSingleObject(self.process.0, 30_000) } != WAIT_OBJECT_0 {
            return Err(error("Reap sandbox process"));
        }
        self.job.wait_empty().map_err(|error| error.to_string())?;
        self.active = false;
        Ok(())
    }

    /// Output readers must already be running: ClosePseudoConsole drains output.
    pub(crate) fn close_console(&mut self) {
        self.console.take();
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("{error}");
        }
    }
}

struct Console(HPCON);
impl Console {
    fn attach(
        input: &Handle,
        output: &Handle,
        attributes: &Attributes,
        trace: &mut super::Trace<'_>,
    ) -> Result<Self, String> {
        let mut raw = 0;
        let result =
            unsafe { CreatePseudoConsole(COORD { X: 120, Y: 30 }, input.0, output.0, 0, &mut raw) };
        if result < 0 {
            trace.os_error("hresult", Some(result));
            return Err(format!("Create sandbox terminal: HRESULT {result:#x}"));
        }
        let console = Self(raw);
        attributes.add(
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            raw as *const _,
            std::mem::size_of::<HPCON>(),
        )?;
        Ok(console)
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        unsafe {
            ClosePseudoConsole(self.0);
        }
    }
}

struct Attributes {
    _storage: Vec<usize>,
    pointer: LPPROC_THREAD_ATTRIBUTE_LIST,
}
impl Attributes {
    fn new(count: u32) -> Result<Self, String> {
        let mut size = 0;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size);
        }
        let mut storage = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let pointer = storage.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(pointer, count, 0, &mut size) } == 0 {
            return Err(error("Initialize sandbox process attributes"));
        }
        Ok(Self {
            _storage: storage,
            pointer,
        })
    }
    fn add(&self, key: u32, value: *const std::ffi::c_void, size: usize) -> Result<(), String> {
        if unsafe {
            UpdateProcThreadAttribute(
                self.pointer,
                0,
                key as usize,
                value,
                size,
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(error(&format!("Set sandbox process attribute {key:#x}")));
        }
        Ok(())
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.pointer);
        }
    }
}

fn pipe() -> Result<(Handle, Handle), String> {
    let (mut read, mut write) = (null_mut(), null_mut());
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    if unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) } == 0 {
        return Err(error("Create sandbox pipe"));
    }
    Ok((Handle(read), Handle(write)))
}
fn as_file(handle: Handle) -> File {
    let raw = handle.0;
    std::mem::forget(handle);
    unsafe { File::from_raw_handle(raw) }
}

pub(super) fn spawn(
    command: &Command,
    terminal: bool,
    profile: &Profile,
    capabilities: &Capabilities,
    trace: &mut super::Trace<'_>,
    prepare: impl FnOnce(HANDLE, &ProcessJob) -> Result<(), String>,
) -> Result<Child, String> {
    use super::Phase;
    trace.at(Phase::Launch, "prepare");
    let (input_read, input_write) = pipe()?;
    let (output_read, output_write) = pipe()?;
    let mut stderr = None;
    let mut stderr_child = None;
    let mut console = None;
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    let attributes = Attributes::new(3)?;
    let security = capabilities.security(profile);
    attributes.add(
        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
        (&security as *const SECURITY_CAPABILITIES).cast(),
        std::mem::size_of_val(&security),
    )?;
    // LPAC opts out of ALL APPLICATION PACKAGES; ordinary AAP or Everyone
    // permissions must not turn into permission to read the user's other files.
    let opt_out: u32 = 1; // PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT
    attributes.add(
        PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
        (&opt_out as *const u32).cast(),
        std::mem::size_of_val(&opt_out),
    )?;
    let mut flags = CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
    let mut inherited = Vec::new();
    if terminal {
        // Prevent Windows from copying the worker's redirected std handles into
        // the ConPTY client. Null handles are supplied by the pseudoconsole.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        console = Some(Console::attach(
            &input_read,
            &output_write,
            &attributes,
            trace,
        )?);
    } else {
        let (read, write) = pipe()?;
        stderr = Some(read);
        stderr_child = Some(write);
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = input_read.0;
        startup.StartupInfo.hStdOutput = output_write.0;
        startup.StartupInfo.hStdError = stderr_child.as_ref().unwrap().0;
        inherited.extend([
            input_read.0,
            output_write.0,
            stderr_child.as_ref().unwrap().0,
        ]);
        attributes.add(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            inherited.as_ptr().cast(),
            inherited.len() * std::mem::size_of::<HANDLE>(),
        )?;
        flags |= CREATE_NO_WINDOW;
    }
    startup.lpAttributeList = attributes.pointer;
    for handle in [Some(&input_write), Some(&output_read), stderr.as_ref()]
        .into_iter()
        .flatten()
    {
        if unsafe { SetHandleInformation(handle.0, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(error("Configure sandbox pipe inheritance"));
        }
    }
    // cmd.exe parses its own command line and reads "/System32/cmd.exe" in a
    // forward-slash program path as switches; pass the native spelling.
    let program: std::path::PathBuf = std::path::Path::new(command.get_program())
        .components()
        .collect();
    let mut argv = wide(
        std::iter::once(program.as_os_str())
            .chain(command.get_args())
            .map(|arg| quote(&arg.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" "),
    );
    // The caller clears inherited environment and supplies the admitted snapshot.
    let mut entries = command
        .get_envs()
        .filter_map(|(key, value)| value.map(|value| (key, value)))
        .collect::<Vec<_>>();
    entries.sort_by_key(|(key, _)| key.to_string_lossy().to_uppercase());
    let mut environment = Vec::new();
    for (key, value) in entries {
        let mut entry = key.to_os_string();
        entry.push("=");
        entry.push(value);
        environment.extend(wide(entry));
    }
    environment.push(0);
    let cwd = command
        .get_current_dir()
        .ok_or("Sandbox working directory is missing")?;
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    trace.at(Phase::Launch, "spawn");
    if unsafe {
        CreateProcessW(
            wide(&program).as_ptr(),
            argv.as_mut_ptr(),
            null(),
            null(),
            i32::from(!terminal),
            flags,
            environment.as_ptr().cast(),
            process_path(cwd).as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    } == 0
    {
        let error = std::io::Error::last_os_error();
        trace.os_error("win32", error.raw_os_error());
        return Err(format!("Start LPAC Shell: {error}"));
    }
    // The suspended child already owns its handles. Do not keep inheritable
    // pipe ends open in the parent during token checks and ACL preparation.
    drop(input_read);
    drop(output_write);
    drop(stderr_child);
    trace.process_reaped = Some(false);
    let process = Handle(info.hProcess);
    let thread = Handle(info.hThread);
    trace.at(Phase::Launch, "job");
    let job = match ProcessJob::attach_handle(process.0) {
        Ok(job) => job,
        Err(error) => return reject_suspended(process.0, error.to_string(), trace),
    };
    // A packaged executable adds package identity to the actual token. Evaluate
    // runtime access with that token, then install invocation grants before any
    // Shell instruction runs.
    trace.at(Phase::Policy, "token");
    let prepared = token::verified(process.0).and_then(|token| {
        trace.at(Phase::Policy, "acl");
        prepare(token.0, &job)
    });
    if let Err(error) = prepared {
        return reject_suspended(process.0, error, trace);
    }
    // No instruction runs before the complete descendant lifetime is owned.
    trace.at(Phase::Launch, "resume");
    if unsafe { ResumeThread(thread.0) } == u32::MAX {
        let error = std::io::Error::last_os_error();
        trace.os_error("win32", error.raw_os_error());
        return reject_suspended(process.0, format!("Resume LPAC Shell: {error}"), trace);
    }
    Ok(Child {
        process,
        job,
        console,
        stdin: Some(as_file(input_write)),
        stdout: Some(as_file(output_read)),
        stderr: stderr.map(as_file),
        active: true,
    })
}

fn reject_suspended<T>(
    process: HANDLE,
    primary: String,
    trace: &mut super::Trace<'_>,
) -> Result<T, String> {
    let cleanup = terminate_suspended(process);
    if cleanup.is_ok() {
        trace.reaped();
    }
    finish(Err(primary), cleanup)
}

fn terminate_suspended(process: HANDLE) -> Result<(), String> {
    if unsafe { TerminateProcess(process, 1) } == 0 {
        return Err(error("Terminate suspended Shell"));
    }
    if unsafe { WaitForSingleObject(process, 30_000) } != WAIT_OBJECT_0 {
        return Err(error("Reap suspended Shell"));
    }
    Ok(())
}

pub(super) fn probe(profile: &Profile, capabilities: &Capabilities) -> Result<(), String> {
    let system = std::env::var_os("SystemRoot").ok_or("SystemRoot is missing")?;
    let directory = std::path::PathBuf::from(&system).join("System32");
    let mut command = Command::new(directory.join("cmd.exe"));
    command
        .args(["/d", "/c", "exit", "0"])
        .current_dir(&directory)
        .env_clear()
        .env("SystemRoot", &system)
        // CreateProcess requires LOCALAPPDATA to initialize an AppContainer even
        // when the probe itself needs no writable files.
        .env(
            "LOCALAPPDATA",
            std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is missing")?,
        );
    let mut child = spawn(
        &command,
        false,
        profile,
        capabilities,
        &mut super::Trace::native(false),
        |_, _| Ok(()),
    )?;
    child.stdin.take();
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = (|| loop {
        if let Some(code) = child.poll()? {
            return if code == 0 {
                Ok(())
            } else {
                Err(format!("LPAC support check exited with status {code}"))
            };
        }
        if Instant::now() >= deadline {
            return Err("LPAC support check timed out".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    })();
    finish(result, child.stop())
}

// Exercises the same token, Job and anonymous-pipe path as a managed
// non-terminal process. No external executable/configuration is accepted.
#[cfg(feature = "debug-git-verifier")]
pub(super) fn probe_stdio(profile: &Profile, capabilities: &Capabilities) -> Result<(), String> {
    use base64::Engine;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::mpsc::{channel, Receiver};

    fn expect(lines: &Receiver<Result<String, std::io::Error>>, value: &str) -> Result<(), String> {
        let line = lines
            .recv_timeout(Duration::from_secs(10))
            .map_err(|error| format!("Read stdio probe: {error}"))?
            .map_err(|error| format!("Read stdio probe: {error}"))?;
        if line != value {
            return Err(format!("Unexpected stdio reply: {line:?}"));
        }
        Ok(())
    }

    let system = std::env::var_os("SystemRoot").ok_or("SystemRoot is missing")?;
    let directory = std::path::PathBuf::from(&system).join("System32");
    let mut command = Command::new(directory.join("WindowsPowerShell/v1.0/powershell.exe"));
    let source = r#"
        [Console]::Error.WriteLine('diagnostic')
        [Console]::Error.WriteLine(('d' * 131072))
        [Console]::WriteLine('ready')
        if ($env:ACHBIT_DEBUG_STDIO_MODE -eq 'write') {
            Start-Sleep -Seconds 60
            exit 2
        }
        while ($null -ne ($line = [Console]::ReadLine())) {
            [Console]::Write('{"reply":"')
            [Console]::Out.Flush()
            Start-Sleep -Milliseconds 20
            [Console]::WriteLine($line + '"}')
        }
        [Console]::WriteLine('eof')
    "#;
    let encoded = base64::engine::general_purpose::STANDARD.encode(
        source
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &encoded,
        ])
        .current_dir(&directory)
        .env_clear()
        .env("SystemRoot", &system)
        .env(
            "LOCALAPPDATA",
            std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is missing")?,
        );
    for mode in ["eof", "read", "write"] {
        command.env("ACHBIT_DEBUG_STDIO_MODE", mode);
        let mut child = spawn(
            &command,
            false,
            profile,
            capabilities,
            &mut super::Trace::native(false),
            |_, _| Ok(()),
        )?;
        let mut input = child.stdin.take().ok_or("LPAC stdin missing")?;
        let output = child.stdout.take().ok_or("LPAC stdout missing")?;
        let diagnostic = child.stderr.take().ok_or("LPAC stderr missing")?;
        let (out_tx, out_rx) = channel();
        let (err_tx, err_rx) = channel();
        let read = |file, tx: std::sync::mpsc::Sender<_>| {
            std::thread::spawn(move || {
                for line in BufReader::new(file).lines() {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            })
        };
        let stdout_reader = read(output, out_tx);
        let stderr_reader = read(diagnostic, err_tx);
        let result = (|| {
            expect(&err_rx, "diagnostic")?;
            expect(&err_rx, &"d".repeat(131072))?;
            expect(&out_rx, "ready")?;
            if mode == "write" {
                let (started_tx, started_rx) = channel();
                let (done_tx, done_rx) = channel();
                let writer = std::thread::spawn(move || {
                    let payload = vec![b'x'; 1024 * 1024];
                    let _ = started_tx.send(());
                    let _ = done_tx.send(input.write_all(&payload));
                });
                // The acknowledged child does not read stdin at all. Confirm
                // the large write has not completed before stopping its Job.
                let pending = started_rx.recv_timeout(Duration::from_secs(2)).is_ok()
                    && matches!(
                        done_rx.recv_timeout(Duration::from_millis(250)),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    );
                child.stop()?;
                let outcome = done_rx.recv_timeout(Duration::from_secs(5));
                if outcome.is_ok() {
                    writer.join().map_err(|_| "Stdio probe writer panicked")?;
                }
                return if pending && matches!(outcome, Ok(Err(_))) && child.poll()?.is_some() {
                    Ok(())
                } else {
                    Err(format!(
                        "Blocked write cancellation did not complete as expected: pending={pending}, outcome={outcome:?}"
                    ))
                };
            }
            for frame in ["windows-one", "windows-two"] {
                writeln!(input, "{frame}").map_err(|error| error.to_string())?;
                input.flush().map_err(|error| error.to_string())?;
                expect(&out_rx, &format!(r#"{{"reply":"{frame}"}}"#))?;
            }
            if mode == "read" {
                // Leave stdin open: cancellation must stop a child waiting for
                // its next frame, not rely on closing the input first.
                child.stop()?;
                if child.poll()?.is_none() {
                    return Err("Cancelled stdio child was not reaped".into());
                }
                return Ok(());
            }
            drop(input);
            expect(&out_rx, "eof")?;
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match child.poll()? {
                    Some(0) => return Ok(()),
                    Some(code) => return Err(format!("Stdio probe exited {code}")),
                    None if Instant::now() >= deadline => {
                        return Err("Stdio child did not exit after stdin EOF".into());
                    }
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        })();
        let stop = child.stop();
        if stop.is_ok() {
            stdout_reader
                .join()
                .map_err(|_| "Stdio stdout reader panicked")?;
            stderr_reader
                .join()
                .map_err(|_| "Stdio stderr reader panicked")?;
        }
        finish(result, stop)?;
        eprintln!("LPAC stdio probe passed: {mode}");
    }
    probe_bridge(&mut command, profile, capabilities)
}

#[cfg(feature = "debug-git-verifier")]
fn probe_bridge(
    command: &mut Command,
    profile: &Profile,
    capabilities: &Capabilities,
) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .map_err(|e| e.to_string())?;
    for mode in ["eof", "read", "write"] {
        command.env("ACHBIT_DEBUG_STDIO_MODE", mode);
        let mut child = spawn(
            command,
            false,
            profile,
            capabilities,
            &mut super::Trace::native(false),
            |_, _| Ok(()),
        )?;
        let (stream, bridge) = super::member_bridge::Bridge::open(&mut child, runtime.handle());
        let mut wire = BufReader::new(stream);
        let outcome = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(12), async {
                let mut line = String::new();
                wire.read_line(&mut line).await.map_err(|e| e.to_string())?;
                if line.trim_end() != "ready" {
                    return Err("LPAC async bridge readiness not observed".into());
                }
                if mode == "write" {
                    let payload = vec![b'x'; 1024 * 1024];
                    let result = tokio::time::timeout(
                        Duration::from_millis(250),
                        wire.get_mut().write_all(&payload),
                    )
                    .await;
                    return if result.is_err() {
                        Ok(())
                    } else {
                        Err(format!(
                            "Expected pending bridge write, observed {result:?}"
                        ))
                    };
                }
                for frame in ["windows-one", "windows-two"] {
                    wire.get_mut()
                        .write_all(format!("{frame}\n").as_bytes())
                        .await
                        .map_err(|e| e.to_string())?;
                    line.clear();
                    wire.read_line(&mut line).await.map_err(|e| e.to_string())?;
                    if line.trim_end() != format!(r#"{{"reply":"{frame}"}}"#) {
                        return Err(format!("Malformed async bridge reply: {line:?}"));
                    }
                }
                if mode == "eof" {
                    wire.get_mut().shutdown().await.map_err(|e| e.to_string())?;
                    line.clear();
                    wire.read_line(&mut line).await.map_err(|e| e.to_string())?;
                    if line.trim_end() != "eof" {
                        return Err(format!("Missing async bridge EOF final: {line:?}"));
                    }
                    line.clear();
                    if wire.read_line(&mut line).await.map_err(|e| e.to_string())? != 0 {
                        return Err("Unexpected data after async bridge EOF final".into());
                    }
                }
                Ok(())
            })
            .await
            .map_err(|_| "LPAC async bridge test timed out".to_owned())?
        });
        // Keep Wire alive to prove the owner can close blocked pumps even when
        // a caller still retains the async endpoint.
        finish(outcome, bridge.close(&mut child))?;
        if child.poll()?.is_none() {
            return Err("LPAC async bridge Job was not reaped".into());
        }
        eprintln!("LPAC async bridge probe passed: {mode}");
    }
    Ok(())
}
