//! One offline protocol transaction in a member's private profile.
//! Do not use an account host or the real project workspace for deletion.
use super::{finish, member_bridge::Bridge, Sandbox, Trace};
use crate::file_access::{process_visible_path, FileAccessScope};
use std::{future::Future, path::Path, process::Command, time::Duration};
use tokio::io::{DuplexStream, Join};

pub fn codex<T, F: Future<Output = Result<T, String>>>(
    program: &Path,
    profile: &Path,
    temp: &Path,
    runtime: tokio::runtime::Handle,
    released: &mut bool,
    request: impl FnOnce(Join<DuplexStream, DuplexStream>) -> F,
) -> Result<T, String> {
    *released = true;
    if ![program, profile, temp].iter().all(|p| p.is_absolute()) {
        return Err("external_cleanup_absolute_paths_required".into());
    }
    let program = program.canonicalize().map_err(|e| e.to_string())?;
    let name = program.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let mut cmd = Command::new(&program);
    if name.eq_ignore_ascii_case("codex.exe") {
        cmd.arg("app-server");
    } else if name.eq_ignore_ascii_case("codex-app-server.exe") {
        cmd.args(["--listen", "stdio://"]);
    } else {
        return Err("external_cleanup_native_codex_required".into());
    }
    let profile = profile.canonicalize().map_err(|e| e.to_string())?;
    let temp = temp.canonicalize().map_err(|e| e.to_string())?;
    if profile.starts_with(&temp) || temp.starts_with(&profile) {
        return Err("external_cleanup_profile_overlaps_scratch".into());
    }
    let workspace = temp.join("empty-project");
    let scratch = temp.join("scratch");
    let roaming = scratch.join("roaming");
    let local = scratch.join("local");
    for path in [&workspace, &scratch, &roaming, &local] {
        std::fs::create_dir(path).map_err(|e| e.to_string())?;
    }
    super::private_temp::prepare(&local, false)?;
    let system = std::env::var_os("SystemRoot").ok_or("SystemRoot is missing")?;
    cmd.current_dir(&scratch)
        .env_clear()
        .env("SystemRoot", &system)
        .env("WINDIR", &system)
        .env("PATH", Path::new(&system).join("System32"))
        .env("HOME", process_visible_path(&scratch))
        .env("USERPROFILE", process_visible_path(&scratch))
        .env("APPDATA", process_visible_path(&roaming))
        .env("LOCALAPPDATA", process_visible_path(&local))
        .env("CODEX_HOME", process_visible_path(&profile))
        .env("TEMP", process_visible_path(&scratch))
        .env("TMP", process_visible_path(&scratch));
    let scope = FileAccessScope {
        home: Some(profile),
        network_access: false,
        ..Default::default()
    };
    let mut trace = Trace::native(false);
    let mut sandbox = Sandbox::prepare(
        &workspace,
        "read",
        None,
        &scratch,
        &program,
        &scope,
        "external-codex-release",
        &mut trace,
    )
    .map_err(|e| e.to_string())?;
    let mut child = match sandbox.spawn(&cmd, false, &mut trace) {
        Ok(child) => child,
        Err(e) => {
            *released = trace.process_reaped != Some(false);
            return finish(Err(e), sandbox.cleanup());
        }
    };
    *released = false;
    let (stream, bridge) = Bridge::open(&mut child, &runtime);
    let result = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(45), request(stream))
            .await
            .map_err(|_| "codex_delete_timeout".to_owned())?
    });
    let stopped = bridge.close(&mut child).and_then(|()| match child.poll()? {
        Some(_) => Ok(()),
        None => Err("external_cleanup_job_still_running".into()),
    });
    *released = stopped.is_ok();
    finish(finish(result, stopped), sandbox.cleanup())
}
