use achbit_host_connection::loopback_http::parse_port;
use achbit_kernel_abi::{
    HOST_INSTANCE_ID_ENV, HOST_INSTANCE_ID_PREFIX, HOST_SHELL_TOKEN_ENV, HOST_SHELL_TOKEN_PREFIX,
    HOST_TOKEN_ENTROPY_BYTES, HOST_UI_TOKEN_ENV, HOST_UI_TOKEN_PREFIX,
};
use std::ffi::OsStr;
use std::process::Command;

fn web_host() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_achbit-host-web"));
    command
        .env("ACHBIT_HOST", "127.0.0.1")
        .env("ACHBIT_DAEMON_HOST", "127.0.0.1")
        .env("ACHBIT_PORT", "0")
        .env_remove("ACHBIT_CLIENT_DIST")
        .env_remove("ACHBIT_DAEMON_PORT")
        .env_remove("ACHBIT_HOST_WEB_SPAWN_DAEMON");
    command
}

fn assert_invalid_port(key: &str, value: &OsStr, reason: &str) {
    let output = web_host().env(key, value).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{key}: {stderr}");
    assert!(
        stderr.contains(&format!("host_port_invalid: {key}: {reason}")),
        "{stderr}"
    );
}

#[test]
fn invalid_ports_stop_startup_with_the_original_parse_error() {
    for value in ["", "invalid", "65536"] {
        let reason = parse_port(value).unwrap_err().to_string();
        for key in ["ACHBIT_PORT", "ACHBIT_DAEMON_PORT"] {
            assert_invalid_port(key, OsStr::new(value), &reason);
        }
    }
}

#[cfg(unix)]
#[test]
fn non_unicode_ports_are_not_omitted() {
    use std::os::unix::ffi::OsStrExt;
    let value = OsStr::from_bytes(b"\xff");
    let reason = std::env::VarError::NotUnicode(value.into()).to_string();
    for key in ["ACHBIT_PORT", "ACHBIT_DAEMON_PORT"] {
        assert_invalid_port(key, value, &reason);
    }
}

#[test]
fn only_an_omitted_daemon_port_is_derived_from_the_web_port() {
    let fixture_id = |prefix: &str| format!("{prefix}{}", "a1".repeat(HOST_TOKEN_ENTROPY_BYTES));
    for (configured, expected) in [(None, 1), (Some("0"), 0), (Some("65535"), 65535)] {
        let mut command = web_host();
        if let Some(port) = configured {
            command.env("ACHBIT_DAEMON_PORT", port);
        }
        let output = command
            .env("ACHBIT_HOST_WEB_SPAWN_DAEMON", "0")
            .env(HOST_INSTANCE_ID_ENV, fixture_id(HOST_INSTANCE_ID_PREFIX))
            .env(HOST_UI_TOKEN_ENV, fixture_id(HOST_UI_TOKEN_PREFIX))
            .env(HOST_SHELL_TOKEN_ENV, fixture_id(HOST_SHELL_TOKEN_PREFIX))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let target = format!("Kernel daemon at http://127.0.0.1:{expected}");
        assert!(
            stdout.lines().any(|line| line.ends_with(&target)),
            "{stdout}"
        );
    }
}
