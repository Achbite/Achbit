//! Verify explicit policy using the CLI's composed configuration before a prompt.
#[cfg(unix)]
use super::account::AccountProcess;
#[cfg(unix)]
use achbit_host_connection::process::spawn_owned_host_process;
#[cfg(unix)]
use std::{
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
#[cfg(unix)]
use tokio::io::AsyncReadExt;

pub(super) const DSH_ROWS: [&str; 8] = [
    "subagent",
    "agent-team",
    "tool-agent-team",
    "subagent-spawn-in-process",
    "subagent-fork-in-process",
    "tool-subagent-control",
    "tool-subagent",
    "tool-subagent-fork",
];
#[cfg(unix)]
pub(super) fn dsh_patch(temp: &Path, allow: bool) -> Result<String, String> {
    let body = DSH_ROWS
        .iter()
        .map(|id| format!("- id: {id}\n  disabled: {}\n", !allow))
        .collect::<String>();
    let path = temp.join("achbit-subagent-policy.yml");
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}
/// Children of this ACP process already inherit the Host-enforced workspace
/// sandbox. macOS rejects a second sandbox_init inside that process.
#[cfg(target_os = "macos")]
pub(super) fn dsh_host_shell_patch(temp: &Path) -> Result<String, String> {
    let path = temp.join("achbit-workspace-shell.yml");
    std::fs::write(&path, "- id: bash-sandbox\n  disabled: true\n- insert:\n    - id: achbit-bash\n      name: '@deepseek-ai/dsh-bash-local'\n").map_err(|e|e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

pub(super) fn effective(config: &str, allow: bool) -> bool {
    // The official --dump-config has a flat, composed row per extension.
    // Verify the exact plugin identity and a literal activation value.
    DSH_ROWS.iter().all(|id| {
        let package = if *id == "tool-subagent-fork" {
            "tool-subagent"
        } else {
            id
        };
        plugin_enabled(config, id, &format!("@deepseek-ai/dsh-{package}"), allow)
    })
}

pub(super) fn plugin_enabled(config: &str, id: &str, name: &str, enabled: bool) -> bool {
        let marker = format!("- id: {id}");
        let lines = config
            .lines()
            .skip_while(|line| *line != marker)
            .skip(1)
            .take_while(|line| !line.starts_with("- id:"));
        let mut owned = false;
        let mut disabled = Some(false);
        for line in lines {
            if let Some(raw) = line.strip_prefix("  name: ") {
                owned = raw.trim_matches(['\'', '"']) == name;
            }
            if let Some(raw) = line.strip_prefix("  disabled: ") {
                disabled = raw.parse::<bool>().ok();
            }
        }
        owned && disabled == Some(!enabled)
}
#[cfg(unix)]
pub(super) async fn verify_dsh(mut command: Command, allow: bool) -> Result<(), String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut owner =
        AccountProcess::new(spawn_owned_host_process(&mut command).map_err(|e| e.to_string())?);
    let mut reader = tokio::process::ChildStdout::from_std(
        owner
            .0
            .child
            .stdout
            .take()
            .ok_or("dsh_config_unavailable")?,
    )
    .map_err(|e| e.to_string())?
    .take(2 * 1024 * 1024);
    let mut config = String::new();
    tokio::time::timeout(Duration::from_secs(18), reader.read_to_string(&mut config))
        .await
        .map_err(|_| "dsh_subagent_config_timeout")?
        .map_err(|e| e.to_string())?;
    if config.len() >= 2 * 1024 * 1024 || !effective(&config, allow) {
        return Err("dsh_subagent_policy_unverified".into());
    }
    Ok(())
}
