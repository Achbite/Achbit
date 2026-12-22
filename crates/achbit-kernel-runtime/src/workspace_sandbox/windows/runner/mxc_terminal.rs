//! ConPTY belongs to a short-lived, job-owned copy of the Debug kernel.
//! Only MXC launches the admitted shell. Its console never carries control data.
use super::*;
use crate::executors::KernelCancellationToken;
use crate::workspace_sandbox::{
    diagnostics::{Phase, Trace},
    windows::LAUNCH_CANCELLED,
    windows_mxc::{self, Invocation},
};
use mxc_sdk::v1::{self, SpawnExtendedOptions, SpawnStdio, WaitResult};
use serde::{Deserialize, Serialize};
use std::io::{BufReader, IsTerminal, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};

#[derive(Serialize, Deserialize)]
enum Reply {
    Ready,
    Started(Vec<String>),
    Exited(i32),
    Failed(String),
}

pub(crate) struct MxcTerminal {
    pub(crate) child: Child,
    replies: Receiver<Reply>,
    startup_deadline: Option<Instant>,
}

// The helper may decode the request and configure its console, but only
// this final byte authorizes the SDK call. EOF is never an authorization.
const DISPATCH: u8 = 1;

fn authorize(
    replies: &Receiver<Reply>,
    mut control: impl Write,
    cancel: &KernelCancellationToken,
    deadline: Instant,
) -> Result<(), String> {
    loop {
        if cancel.is_cancelled() {
            return Err(LAUNCH_CANCELLED.into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match replies.recv_timeout(remaining.min(Duration::from_millis(20))) {
            Ok(Reply::Ready) => {
                if cancel.is_cancelled() {
                    return Err(LAUNCH_CANCELLED.into());
                }
                if Instant::now() >= deadline {
                    return Err("Wait for MXC terminal startup: timed out".into());
                }
                return control
                    .write_all(&[DISPATCH])
                    .map_err(|e| format!("Dispatch MXC terminal: {e}"));
            }
            Ok(Reply::Failed(e)) => return Err(e),
            Ok(_) => return Err("Unexpected MXC reply before dispatch".into()),
            Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
            Err(e) => return Err(format!("Wait for MXC terminal startup: {e}")),
        }
    }
}

impl MxcTerminal {
    pub(crate) fn spawn(
        frame: Vec<u8>,
        cancel: &KernelCancellationToken,
        trace: &mut Trace<'_>,
    ) -> Result<Self, String> {
        let (request_in, request_out) = pipe()?;
        let (reply_in, reply_out) = pipe()?;
        let (input_read, input_write) = pipe()?;
        let (output_read, output_write) = pipe()?;
        for h in [
            &request_out,
            &reply_in,
            &input_write,
            &output_read,
            &input_read,
            &output_write,
        ] {
            if unsafe { SetHandleInformation(h.0, HANDLE_FLAG_INHERIT, 0) } == 0 {
                return Err(error("Protect ConPTY pipes"));
            }
        }
        let attrs = Attributes::new(2)?;
        let control = as_file(request_out);
        let mut writer = control
            .try_clone()
            .map_err(|e| format!("Clone MXC request pipe: {e}"))?;
        let console = Console::attach(&input_read, &output_write, &attrs, trace)?;
        drop((input_read, output_write));
        let handles = [request_in.0, reply_out.0];
        attrs.add(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            handles.as_ptr().cast(),
            std::mem::size_of_val(&handles),
        )?;
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        // ConPTY emits the initial title in the VT stream. Avoid inserting
        // the full path of the host executable into the command's output.
        let mut title = wide("Achbit");
        startup.StartupInfo.lpTitle = title.as_mut_ptr();
        startup.StartupInfo.cb = std::mem::size_of_val(&startup) as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.lpAttributeList = attrs.pointer;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut argv = wide(format!(
            "{} --mxc-terminal-worker {} {}",
            quote(&exe.to_string_lossy()),
            request_in.0 as usize,
            reply_out.0 as usize
        ));
        let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe {
            CreateProcessW(
                wide(&exe).as_ptr(),
                argv.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT,
                null(),
                process_path(exe.parent().ok_or("Missing kernel directory")?).as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        } == 0
        {
            return Err(error("Start MXC terminal owner"));
        }
        drop((request_in, reply_out));
        trace.at(Phase::Launch, "mxcHandshake");
        trace.process_reaped = Some(false);
        let process = Handle(info.hProcess);
        let thread = Handle(info.hThread);
        let job = match ProcessJob::attach_handle(process.0) {
            Ok(job) => job,
            Err(e) => return reject_suspended(process.0, e.to_string(), trace),
        };
        if cancel.is_cancelled() {
            return reject_suspended(process.0, LAUNCH_CANCELLED.into(), trace);
        }
        if unsafe { ResumeThread(thread.0) } == u32::MAX {
            return reject_suspended(process.0, error("Resume MXC terminal owner"), trace);
        }
        let mut child = Child {
            process,
            job,
            console: Some(console),
            stdin: Some(as_file(input_write)),
            stdout: Some(as_file(output_read)),
            stderr: None,
            active: true,
        };
        let (sender, replies) = mpsc::channel();
        // Drain replies independently of stdout, including errors before the
        // SDK has a process. A stalled helper cannot block the caller forever.
        std::thread::spawn(move || {
            if let Err(e) = writer.write_all(&frame) {
                let _ = sender.send(Reply::Failed(format!("Write MXC terminal request: {e}")));
                return;
            }
            drop(writer);
            let reader = BufReader::new(as_file(reply_in));
            for message in serde_json::Deserializer::from_reader(reader).into_iter::<Reply>() {
                let reply = message
                    .unwrap_or_else(|e| Reply::Failed(format!("Read MXC terminal result: {e}")));
                if sender.send(reply).is_err() {
                    break;
                }
            }
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        if let Err(reason) = authorize(&replies, control, cancel, deadline) {
            drop(child.stdout.take());
            let cleanup = child.stop();
            if cleanup.is_ok() {
                trace.reaped();
            }
            return finish(Err(reason), cleanup);
        }
        // From dispatch onward the command may already have executed. Use
        // the ordinary output, cancellation and Job cleanup path even if the
        // helper has not yet reported Started.
        Ok(Self {
            child,
            replies,
            startup_deadline: Some(deadline),
        })
    }

    pub(crate) fn poll(&mut self, warnings: &mut Vec<String>) -> Result<Option<i32>, String> {
        loop {
            match self.replies.try_recv() {
                Ok(Reply::Started(items)) if self.startup_deadline.take().is_some() => {
                    *warnings = items
                }
                Ok(Reply::Exited(code)) if self.startup_deadline.is_none() => {
                    return Ok(Some(code))
                }
                Ok(Reply::Failed(e)) => return Err(e),
                Ok(_) => return Err("Unexpected MXC terminal reply after dispatch".into()),
                Err(TryRecvError::Empty)
                    if self
                        .startup_deadline
                        .is_some_and(|end| Instant::now() >= end) =>
                {
                    return Err("Wait for MXC terminal startup: timed out".into())
                }
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => {
                    return Err("MXC terminal owner exited without a result".into())
                }
            }
        }
    }
}

fn inherited_pipe(raw: usize) -> Result<File, String> {
    use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE};
    let handle = raw as HANDLE;
    if unsafe { GetFileType(handle) } != FILE_TYPE_PIPE
        || unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0
    {
        return Err("Invalid MXC terminal control pipe".into());
    }
    Ok(as_file(Handle(handle)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_handshake_never_authorizes_a_queued_ready() {
        let (sender, replies) = mpsc::channel();
        sender.send(Reply::Ready).unwrap();
        let mut sent = Vec::new();
        let error = authorize(
            &replies,
            &mut sent,
            &KernelCancellationToken::default(),
            Instant::now(),
        )
        .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        assert!(sent.is_empty());
    }

    #[test]
    fn cancellation_interrupts_a_stalled_handshake_without_sending_dispatch() {
        let (sender, replies) = mpsc::channel();
        let cancel = KernelCancellationToken::default();
        let token = cancel.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            token.cancel();
            // Keep the channel open but never send Ready.
            sender
        });
        let mut sent = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        let error = authorize(&replies, &mut sent, &cancel, deadline).unwrap_err();
        let sender = worker.join().unwrap();
        assert!(error.contains("cancelled"), "{error}");
        assert!(Instant::now() < deadline);
        sender.send(Reply::Ready).unwrap();
        assert!(authorize(&replies, &mut sent, &cancel, deadline).is_err());
        assert!(sent.is_empty());
    }
}

// Ctrl+C is delivered to every process on the pseudoconsole. The owner must
// stay alive to reap the sandbox and forward its exit status. A null handler
// would also disable Ctrl+C in the child through inheritance.
unsafe extern "system" fn owner_control(event: u32) -> i32 {
    i32::from(event == windows_sys::Win32::System::Console::CTRL_C_EVENT)
}

fn run(request: File, reply: &mut File) -> Result<i32, String> {
    if !std::io::stdin().is_terminal()
        || !std::io::stdout().is_terminal()
        || !std::io::stderr().is_terminal()
    {
        return Err("MXC owner did not receive a console".into());
    }
    // This dedicated worker exits immediately after its single invocation.
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    if unsafe { SetConsoleCtrlHandler(Some(owner_control), 1) } == 0 {
        return Err(error("Register MXC terminal owner control handler"));
    }
    let mut request = BufReader::new(request);
    let invocation =
        Invocation::deserialize(&mut serde_json::Deserializer::from_reader(&mut request))
            .map_err(|e| format!("Decode MXC terminal invocation: {e}"))?;
    if invocation.bundled_bash {
        // Preserve pre-supplied control characters until MSYS has installed
        // its own input mode. This pseudoconsole belongs to one call only.
        use windows_sys::Win32::System::Console::{
            GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_PROCESSED_INPUT, STD_INPUT_HANDLE,
        };
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let mut mode = 0;
        if unsafe { GetConsoleMode(handle, &mut mode) } == 0
            || unsafe { SetConsoleMode(handle, mode & !ENABLE_PROCESSED_INPUT) } == 0
        {
            return Err(error("Prepare MSYS terminal input"));
        }
    }
    let mut options = SpawnExtendedOptions::default();
    options.stdio = SpawnStdio::Inherit;
    let policy = invocation.request();
    serde_json::to_writer(&mut *reply, &Reply::Ready).map_err(|e| e.to_string())?;
    let mut dispatch = [0];
    request
        .read_exact(&mut dispatch)
        .map_err(|e| format!("Read MXC terminal dispatch: {e}"))?;
    if dispatch != [DISPATCH] {
        return Err("Invalid MXC terminal dispatch".into());
    }
    let mut process =
        v1::spawn_with_extended_options(policy, options).map_err(windows_mxc::sdk_error)?;
    serde_json::to_writer(reply, &Reply::Started(process.warnings())).map_err(|e| e.to_string())?;
    match process.wait_detailed().map_err(windows_mxc::sdk_error)? {
        WaitResult::Exited(code) => Ok(code),
        WaitResult::TimedOut => Err("Unexpected timeout in MXC terminal owner".into()),
    }
}

/// Early entry point for the Windows Debug executable, before daemon startup.
pub fn run_mxc_terminal_worker() -> i32 {
    let args: Vec<_> = std::env::args_os().skip(2).collect();
    let [input, output] = args.as_slice() else {
        return 2;
    };
    let parse = |s: &std::ffi::OsString| s.to_str()?.parse::<usize>().ok();
    let (Some(input), Some(output)) = (parse(input), parse(output)) else {
        return 2;
    };
    if input == output {
        return 2;
    }
    let Ok(mut reply) = inherited_pipe(output) else {
        return 2;
    };
    let result = inherited_pipe(input).and_then(|request| run(request, &mut reply));
    let message = match result {
        Ok(code) => Reply::Exited(code),
        Err(e) => Reply::Failed(e),
    };
    if serde_json::to_writer(reply, &message).is_err() {
        return 1;
    }
    0
}
