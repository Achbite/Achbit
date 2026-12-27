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
    catalog: &Path,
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
    // The same ID can be edited or registered again between status and confirmation.
    let logout_target = serde_json::json!({
        "instanceId": registration["instanceId"].as_str().unwrap_or("legacy"),
        "expectedRevision": registration["revision"],
    });
    if action == "logout" && input["logoutTarget"] != logout_target {
        return Err("external_account_registration_mismatch".into());
    }
    let program = executable(
        kind,
        registration["executable"]
            .as_str()
            .ok_or("external_account_program_missing")?,
    )?;
    // Hold the owned scope while the CLI starts or reads, so concurrent deletion
    // can drain this member process before removing the vendor profile.
    let _scope_lock = if input["accountTarget"] == "member" {
        let scope = input["scopeSessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("external_account_target_invalid")?;
        Some(super::member_account_lock(catalog, scope).await?)
    } else {
        None
    };
    let (home, profile, member) = match input.get("accountTarget") {
        Some(Value::String(target)) if target == "member" => (
            super::resolve_member_account_home(catalog, data, registration, input)?,
            "managed",
            true,
        ),
        None if input.get("memberId").is_none() && input.get("scopeSessionId").is_none() => (
            registration_home(data, &super::registration_storage_key(registration)?)?,
            registration["accountProfile"].as_str().unwrap_or("managed"),
            false,
        ),
        _ => return Err("external_account_target_invalid".into()),
    };
    #[cfg(unix)]
    if kind == Kind::Dsh
        && !member
        && profile == "official"
        && super::dsh_install::Install::for_member(&program, catalog).is_none()
    {
        return Err("dsh_official_account_installation_unverified".into());
    }
    let mut value = match kind {
        Kind::Codex => {
            account_codex::command(
                &program,
                &home,
                if member
                    && registration["providerProfile"]
                        .as_str()
                        .is_none_or(|p| p == "openai")
                    && registration["expectedEndpoint"].is_null()
                {
                    "member-auto"
                } else if member {
                    "member"
                } else {
                    profile
                },
                action,
                input,
            )
            .await?
        }
        #[cfg(unix)]
        Kind::Dsh
            if member
                && super::dsh_install::Install::for_member(&program, catalog).is_some()
                && registration["expectedEndpoint"].is_null()
                && registration["providerProfile"]
                    .as_str()
                    .is_none_or(|p| p == "deepseek-account") =>
        {
            let key = super::registration_storage_key(registration)?;
            let registration_home = registration_home(data, &key)?;
            let source_profile = registration["accountProfile"].as_str().unwrap_or("managed");
            let file = match super::dsh_identity::credential_path(
                &program,
                catalog,
                &registration_home,
                &home,
                &key,
                source_profile,
            )
            .await?
            {
                Some(path) => path,
                None if source_profile == "official" => super::dsh_identity::personal_login_path()?,
                None => super::session_home::directory(&registration_home, ".dsh".as_ref())
                    .map_err(|e| e.to_string())?
                    .join(".credentials.yaml"),
            };
            let mut receipt =
                account_dsh::shared_command(&program, &registration_home, &file, action, input)
                    .await?;
            receipt["accountProfile"] =
                if Some(&file) == super::dsh_identity::personal_store().as_ref() {
                    "official"
                } else {
                    "managed"
                }
                .into();
            receipt
        }
        Kind::Dsh => account_dsh::command(&program, &home, profile, action, input).await?,
        _ => unreachable!(),
    };
    if member
        && kind == Kind::Dsh
        && value["sharedLogin"] != true
        && (value["state"] == "signedIn" || (action == "login" && value["state"] == "pending"))
    {
        super::member_account::select_dsh_account(&home)?;
    }
    if value["accountProfile"].is_null() {
        value["accountProfile"] = Value::from(profile);
    }
    if member {
        value["accountScope"] = "member".into();
        value["memberId"] = input["memberId"].clone();
        value["scopeSessionId"] = input["scopeSessionId"].clone();
        value["executionBinding"] = "member".into();
    } else {
        value["executionBinding"] = "unavailable".into();
    }
    if value["state"] == "signedIn" && value["canSignOut"] != false {
        value["logoutTarget"] = logout_target;
    }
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

#[cfg(all(test, unix))]
#[tokio::test]
async fn logout_uses_the_registration_that_reported_the_account() {
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("fixture");
    std::fs::write(
        &program,
        r#"#!/bin/sh
read -r init
echo '{"id":1,"result":{}}'
read -r initialized
read -r request
case "$request" in
  *account/logout*) touch signed-out
    echo '{"id":2,"result":{}}'
    read -r status
    echo '{"id":3,"result":{"account":null}}' ;;
  *) echo '{"id":2,"result":{"account":{"type":"chatgpt"}}}' ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let data = root.path();
    let reg = json!({"id":"demo","kind":"codex","executable":program,"revision":1});
    let receipt = command(data, data, &reg, "status", &Value::Null)
        .await
        .unwrap();
    let request = json!({"logoutTarget":receipt["logoutTarget"]});
    let mut changed = reg.clone();
    changed["revision"] = json!(2);
    changed["accountProfile"] = json!("official");
    let mut replaced = reg.clone();
    replaced["instanceId"] = json!("replacement");
    for (current, input) in [
        (&changed, &request),
        (&replaced, &request),
        (&reg, &Value::Null),
    ] {
        assert_eq!(
            command(data, data, current, "logout", input)
                .await
                .unwrap_err(),
            "external_account_registration_mismatch"
        );
    }
    let marker = registration_home(data, "demo").unwrap().join("signed-out");
    assert!(!marker.exists());
    let logged_out = command(data, data, &reg, "logout", &request).await.unwrap();
    assert!(marker.exists());
    assert_eq!(logged_out["state"], "signedOut");
    assert!(logged_out.get("logoutTarget").is_none());
}
