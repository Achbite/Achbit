//! User-authorized account operations for a saved external CLI registration.
use super::{account_codex, account_dsh, executable, protocol::Kind, worker::registration_home};
use achbit_host_connection::process::{terminate_owned_process_tree_until, OwnedHostProcess};
use serde_json::Value;
use std::path::Path;

pub(super) fn cli_command(kind: Kind, program: &Path) -> Result<std::process::Command, String> {
    #[cfg(windows)]
    {
        super::windows_cli::command(kind, program)
    }
    #[cfg(not(windows))]
    {
        let _ = kind;
        Ok(std::process::Command::new(program))
    }
}

pub(super) struct AccountProcess(pub(super) OwnedHostProcess, bool);

impl AccountProcess {
    pub(super) fn new(process: OwnedHostProcess) -> Self {
        Self(process, false)
    }
    pub(super) fn stop(&mut self) -> Result<(), String> {
        if !self.1 {
            terminate_owned_process_tree_until(
                &mut self.0,
                std::time::Instant::now() + std::time::Duration::from_secs(4),
            )
            .map_err(|_| "external_account_process_cleanup_failed")?;
            self.1 = true;
        }
        Ok(())
    }
}
impl Drop for AccountProcess {
    fn drop(&mut self) {
        if self.stop().is_err() {
            eprintln!("external_account_process_cleanup_failed");
        }
    }
}

pub(crate) async fn command(
    data: &Path,
    registration: &Value,
    action: &str,
    input: &Value,
) -> Result<Value, String> {
    let id = registration["id"]
        .as_str()
        .ok_or("external_account_registration_invalid")?;
    let provider = registration["kind"]
        .as_str()
        .ok_or("external_account_registration_invalid")?;
    let kind = Kind::parse(provider)?;
    if !matches!(kind, Kind::Codex | Kind::Dsh) {
        return Err("external_account_provider_unsupported".into());
    }
    let program = executable(
        kind,
        registration["executable"]
            .as_str()
            .ok_or("external_account_program_missing")?,
    )?;
    let home = registration_home(data, &super::registration_storage_key(registration)?)?;
    let mut value = match kind {
        Kind::Codex => {
            let profile = registration["accountProfile"].as_str().unwrap_or("managed");
            let mut value = account_codex::command(&program, &home, profile, action, input).await?;
            value["accountProfile"] = Value::from(profile);
            value
        }
        Kind::Dsh => account_dsh::command(&program, &home, action, input).await?,
        _ => unreachable!(),
    };
    value["executionBinding"] = Value::from("unavailable");
    value["registrationId"] = Value::from(id);
    value["provider"] = Value::from(provider);
    Ok(value)
}

/// The registry operation lock blocks new calls while account managers drain. Use the
/// canonical Host root even when the private directory was already removed on disk.
pub(crate) async fn release_registration_account(
    data: &Path,
    storage_key: &str,
) -> Result<(), String> {
    let root = data.canonicalize().map_err(|e| e.to_string())?;
    let home = super::account_home_path(&root, storage_key);
    account_dsh::release(&home).await?;
    account_codex::release(&home).await
}
