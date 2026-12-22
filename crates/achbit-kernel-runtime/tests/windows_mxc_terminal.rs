//! Opt-in native probe for the packaged Debug terminal worker. The one-shot
//! Shell API cannot synchronize input on the foreground process's output.
#![cfg(windows)]

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT},
    System::Console::{SetConsoleCtrlHandler, CTRL_C_EVENT},
};

unsafe extern "system" fn stay_alive(event: u32) -> i32 {
    i32::from(event == CTRL_C_EVENT)
}

const PACKAGE: &str = "ACHBIT_MXC_TEST_PACKAGE";
const CASE: &str = "ACHBIT_MXC_TEST_CASE";

/// The private console needs a client to pass inheritable control pipes to
/// the packaged worker. The client itself must survive console broadcasts.
#[test]
#[ignore = "child of foreground_signals"]
fn console_client() {
    let Ok(case) = env::var(CASE) else { return };
    let root = env::current_dir().unwrap();
    assert!(root.ends_with("project") && root.join("marker").is_file());
    let scratch = root.parent().unwrap().join("scratch");
    let package = PathBuf::from(env::var_os(PACKAGE).unwrap());
    let tools = package.join("libexec/workspace-msys2");
    let bin = tools.join("usr/bin");
    let (script, expected) = match case.as_str() {
        "withdraw" => ("echo started > $TEMP/should-not-exist", 0),
        "read" => (
            "trap 'echo int-ok; exit 77' INT; echo ready-now; read -r value; exit 42",
            77,
        ),
        "job" => (
            "set -m; echo ready-now; sleep 12; echo unexpected-completion",
            130,
        ),
        // A direct MSYS exec reports the native wait status. No shell is
        // left to translate the signal into 128 + SIGINT.
        "exec" => ("echo ready-now; exec /usr/bin/sleep 12", 2 << 8),
        "interactive" | "suspend" => ("exec /usr/bin/bash --noprofile --norc -i", 31),
        _ => panic!("unexpected fixture"),
    };
    let mut vars = vec![
        ("SystemRoot", env::var("SystemRoot").unwrap()),
        ("PATH", bin.display().to_string()),
        ("TERM", "xterm-256color".to_owned()),
        ("ACHBIT_AGENT_SHELL", "1".to_owned()),
        ("ACHBIT_WORKSPACE_ROOT", root.display().to_string()),
    ];
    for name in ["TEMP", "TMP", "TMPDIR", "HOME", "LOCALAPPDATA"] {
        vars.push((name, scratch.display().to_string()));
    }
    let invocation = json!({
        "command": format!("\"{}\" --noprofile --norc -c \"{}\"", bin.join("bash.exe").display(),script),
        "cwd":root, "environment":vars, "read":[root, bin, tools.join("etc")], "write":[scratch],
        "denied":[root.parent().unwrap()], "network":"Offline", "powershell":false, "bundled_bash":true
    });
    let (input, mut writer) = io::pipe().unwrap();
    let (reader, output) = io::pipe().unwrap();
    let mut command = Command::new(package.join("achbit-kernel.exe"));
    command.arg("--mxc-terminal-worker");
    assert_ne!(unsafe { SetConsoleCtrlHandler(Some(stay_alive), 1) }, 0);
    for h in [input.as_raw_handle(), output.as_raw_handle()] {
        assert_ne!(
            unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) },
            0
        );
        command.arg((h as usize).to_string());
    }
    let mut worker = command.spawn().unwrap();
    drop((input, output));
    serde_json::to_writer(&mut writer, &invocation).unwrap();
    let mut messages = serde_json::Deserializer::from_reader(reader).into_iter::<Value>();
    assert_eq!(messages.next().unwrap().unwrap(), json!("Ready"));
    if case == "withdraw" {
        drop(writer);
        let failure = messages.next().unwrap().unwrap();
        assert!(failure["Failed"].as_str().unwrap().contains("dispatch"));
        assert!(messages.next().is_none());
        assert!(worker.wait().unwrap().success());
        assert!(!scratch.join("should-not-exist").exists());
        println!("dispatch-withdrawn");
        return;
    }
    writer.write_all(&[1]).unwrap();
    drop(writer);
    let replies = messages.collect::<Result<Vec<_>, _>>().unwrap();
    assert!(worker.wait().unwrap().success());
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert!(replies[0]["Started"].is_array(), "{replies:?}");
    assert_eq!(replies[1], json!({"Exited":expected}));
}

fn exercise(case: &str, package: &Path) {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("project");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("marker"), "sample").unwrap();
    fs::create_dir(temp.path().join("scratch")).unwrap();
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut command = CommandBuilder::new(env::current_exe().unwrap());
    command.args(["--exact", "console_client", "--ignored", "--nocapture"]);
    command.env(CASE, case);
    command.env(PACKAGE, package);
    command.cwd(&work);
    let mut reader = pair.master.try_clone_reader().unwrap();
    let mut input = pair.master.take_writer().unwrap();
    let mut child = pair.slave.spawn_command(command).unwrap();
    drop(pair.slave);
    let (sender, receiver) = mpsc::channel();
    let output = thread::spawn(move || {
        let mut bytes = [0; 4096];
        while let Ok(n) = reader.read(&mut bytes) {
            if n == 0 || sender.send(bytes[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let start = Instant::now();
    let interactive = matches!(case, "interactive" | "suspend");
    let (mut launched, mut signalled, mut resumed) = (false, false, false);
    let mut data = Vec::new();
    while start.elapsed() < Duration::from_secs(15) {
        if let Ok(chunk) = receiver.recv_timeout(Duration::from_millis(100)) {
            data.extend_from_slice(&chunk);
        }
        let s = String::from_utf8_lossy(&data);
        if interactive && !launched && s.contains("bash-") {
            // Avoid matching the terminal echo of this line as readiness.
            input.write_all(b"echo ready-$((4+5)); sleep 12\r").unwrap();
            launched = true;
        }
        if !signalled && s.contains(if interactive { "ready-9" } else { "ready-now" }) {
            thread::sleep(Duration::from_millis(450));
            input
                .write_all(if case == "suspend" { b"\x1a" } else { b"\x03" })
                .unwrap();
            signalled = true;
        }
        if interactive && signalled && !resumed && s.matches("bash-").count() >= 2 {
            let next = if case == "suspend" {
                "jobs -l; bg %1 && kill %1 && echo resumed-$((4+5)); exit 31\r"
            } else {
                "echo status-$?; echo live-$((4+5)); exit 31\r"
            };
            input.write_all(next.as_bytes()).unwrap();
            resumed = true;
        }
        if child.try_wait().unwrap().is_some() {
            break;
        }
    }
    if child.try_wait().unwrap().is_none() {
        child.kill().unwrap();
    }
    let status = child.wait().unwrap();
    drop((input, pair.master));
    output.join().unwrap();
    for chunk in receiver.try_iter() {
        data.extend_from_slice(&chunk);
    }
    let s = String::from_utf8_lossy(&data);
    if case == "withdraw" {
        assert!(
            status.success() && s.contains("dispatch-withdrawn"),
            "{case}: {s}"
        );
        return;
    }
    assert!(
        signalled && status.success() && start.elapsed() < Duration::from_secs(10),
        "{case}: {s}"
    );
    let ok = match case {
        "read" => s.contains("int-ok"),
        "job" => !s.contains("unexpected-completion"),
        "interactive" => s.contains("status-130") && s.contains("live-9"),
        "suspend" => s.contains("Stopped") && s.contains("resumed-9"),
        "exec" => true,
        _ => unreachable!(),
    };
    assert!(ok, "{case}: {s}");
    println!("{case} passed");
}

#[test]
#[ignore = "needs an extracted Windows MXC Debug package and native ConPTY"]
fn foreground_signals() {
    let package = PathBuf::from(env::var_os(PACKAGE).expect("Set ACHBIT_MXC_TEST_PACKAGE"));
    assert!(package.is_absolute());
    let meta: Value =
        serde_json::from_slice(&fs::read(package.join("BUILDINFO.json")).unwrap()).unwrap();
    assert_eq!(meta["buildKind"], "debug");
    assert_eq!(meta["debugControl"], true);
    assert!(package
        .join("libexec/workspace-msys2/usr/bin/bash.exe")
        .is_file());
    for case in ["withdraw", "read", "job", "exec", "interactive", "suspend"] {
        exercise(case, &package);
    }
}
