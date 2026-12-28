//! Local, advisory inventory before replacing an old CLI. No Host is started
//! and no executable, account or workspace in the old directory is opened.
use achbit_host_connection::{plugin_artifact::NativePlugin, UserDirectories};
use serde_json::{json, Value};
use std::{fs, io::Read, path::Path};

fn read_metadata(path: &Path) -> Result<Option<Vec<u8>>, String> {
    // Reject links and special files before opening old package metadata.
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return Err("Expected a regular metadata file".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
        _ => {}
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Expected a regular metadata file".into());
    }
    let mut content = Vec::new();
    file.take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut content)
        .map_err(|e| e.to_string())?;
    if content.len() > 4 * 1024 * 1024 {
        return Err("Plugin preflight metadata exceeds 4 MiB".into());
    }
    Ok(Some(content))
}

fn metadata(path: &Path) -> Result<Option<Value>, String> {
    let Some(content) = read_metadata(path)? else {
        return Ok(None);
    };
    let value: Value =
        serde_json::from_slice(&content).map_err(|e| format!("Invalid {}: {e}", path.display()))?;
    if !value.is_object() {
        return Err(format!("Invalid metadata: {}", path.display()));
    }
    Ok(Some(value))
}

// Old package metadata is advisory. Only the running Host can verify trust,
// current revocations, per-user overrides and the executable selected for a call.
fn previous_preinstall(
    previous: &Path,
    info: &Value,
    rows: &[Value],
) -> Result<Option<Value>, String> {
    use sha2::{Digest, Sha256};
    let Some(expected) = info["preinstallSha256"].as_str() else {
        return Ok(None);
    };
    let root = previous.join("preinstalled");
    if root.is_symlink() {
        return Err("Invalid preinstall directory".into());
    }
    let bytes = read_metadata(&root.join("preinstall.json"))?
        .ok_or("Missing previous preinstall receipt")?;
    if format!("{:x}", Sha256::digest(&bytes)) != expected {
        return Err("Previous preinstall receipt changed".into());
    }
    let receipt: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    // Windows packages use the distribution name, native manifests use the Host target.
    let target = match info["platform"].as_str() {
        Some("win64") => "windows-x64",
        Some(platform) if !platform.is_empty() => platform,
        _ => return Err("Invalid previous preinstall receipt".into()),
    };
    if receipt["schemaVersion"] != 1 || receipt["target"] != target {
        return Err("Invalid previous preinstall receipt".into());
    }
    for uri in rows {
        let plugin = uri
            .as_str()
            .and_then(NativePlugin::from_uri)
            .ok_or("Unknown plugin")?;
        let item = &receipt["plugins"][plugin.slug()];
        if item["version"].as_str().is_none_or(str::is_empty) || item["target"] != receipt["target"]
        {
            return Err("Missing previous plugin identity".into());
        }
    }
    Ok(Some(receipt))
}

fn inventory(dirs: &UserDirectories, previous: &Path) -> Result<Value, String> {
    let old = metadata(&previous.join("BUILDINFO.json"))?;
    let settings = metadata(
        &dirs
            .config_dir
            .join("user/local/settings/user-settings.json"),
    )?;
    let disabled: Vec<String> = match settings.as_ref().and_then(|s| s.get("plugins.disabled")) {
        Some(Value::String(text)) => serde_json::from_str(text).map_err(|e| e.to_string())?,
        Some(_) => return Err("Invalid plugins.disabled in previous settings".into()),
        None => Vec::new(),
    };
    let provider = previous.join(format!(
        "achbit-first-party-provider{}",
        std::env::consts::EXE_SUFFIX
    ));
    let version = old
        .as_ref()
        .and_then(|info| info["version"].as_str())
        .filter(|v| !v.trim().is_empty());
    let declared = old
        .as_ref()
        .and_then(|info| info.get("bundledNativePlugins"));
    let bundles = declared.and_then(Value::as_array).filter(|rows| {
        let mut seen = std::collections::BTreeSet::new();
        rows.iter().all(|row| {
            row.as_str()
                .is_some_and(|uri| NativePlugin::from_uri(uri).is_some() && seen.insert(uri))
        })
    });
    let preinstall = match (old.as_ref(), bundles) {
        (Some(info), Some(rows)) if !rows.is_empty() => previous_preinstall(previous, info, rows)?,
        _ => None,
    };
    let package = match (version, declared, bundles, provider.is_file()) {
        (Some(_), Some(_), Some(_), false) if preinstall.is_some() => "independentPreinstall",
        (Some(_), None, _, true) => "providerPresent",
        (Some(_), Some(_), Some(rows), false) if rows.is_empty() => "coreOnly",
        (Some(_), Some(_), Some(rows), true) if !rows.is_empty() => "providerPresent",
        _ => "unknown",
    };
    let mut entries = Vec::new();
    for plugin in NativePlugin::ALL {
        let uri = plugin.uri();
        let previously_bundled = bundles
            .filter(|_| package != "unknown")
            .map(|rows| rows.iter().any(|row| row == uri));
        let registry = dirs
            .data_dir
            .join(plugin.descriptor().storage)
            .join("registry-v2.sqlite3")
            .try_exists()
            .map_err(|e| e.to_string())?;
        let check =
            !plugin.bundled() || registry || preinstall.is_some() || package == "providerPresent";
        entries.push(json!({
            "uri":uri, "registrationId":plugin.registration_id(), "disabled":disabled.iter().any(|id|id==uri),
            "previouslyBundled":previously_bundled,
            "previousBundledVersion":preinstall.as_ref().and_then(|receipt|receipt["plugins"][plugin.slug()]["version"].as_str()), "bundled":plugin.bundled(), "registryPresent":registry,
            "policy":if check {"checkHostRegistration"} else {"keepBundled"}
        }));
    }
    Ok(
        json!({"schemaVersion":1,"oldDirectory":previous,"configRoot":dirs.config_dir,"dataRoot":dirs.data_dir,
        "previousVersion":version, "previousPackage":package,
        "settingsPresent":settings.is_some(),"plugins":entries,"automaticDownloads":false,
        "beforeChangingReader":"plugins status native:achbit-pdf"}),
    )
}

pub(crate) fn run(arguments: &[String]) -> Result<Value, String> {
    let [option, path] = arguments else {
        return Err("plugins preflight --previous-dir <old package directory>".into());
    };
    if option != "--previous-dir" || path.is_empty() {
        return Err("Expected --previous-dir <old package directory>".into());
    }
    let dirs = UserDirectories::resolve().map_err(|e| e.to_string())?;
    inventory(
        &dirs,
        &std::path::absolute(path).map_err(|e| e.to_string())?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_package_alias_preserves_preinstall_identity_checks() {
        use sha2::{Digest, Sha256};

        let old =
            std::env::temp_dir().join(format!("achbit-preflight-{:x}", getrandom::u64().unwrap()));
        fs::create_dir(&old).unwrap();
        let dirs = UserDirectories::isolated(&old.join("user"));
        let plugin = NativePlugin::ALL[0];
        fs::create_dir(old.join("preinstalled")).unwrap();
        let receipt = old.join("preinstalled/preinstall.json");
        let write_package = |platform: &str, target: &str, item_target: &str| {
            let bytes = serde_json::to_vec(&json!({
                "schemaVersion": 1, "target": target,
                "plugins": {(plugin.slug()): {"target": item_target, "version": "1.2.3"}}
            }))
            .unwrap();
            fs::write(&receipt, &bytes).unwrap();
            fs::write(
                old.join("BUILDINFO.json"),
                json!({
                    "version": "0.8.13", "platform": platform, "bundledNativePlugins": [plugin.uri()],
                    "preinstallSha256": format!("{:x}", Sha256::digest(&bytes))
                })
                .to_string(),
            )
            .unwrap();
        };
        let inspect = || inventory(&dirs, &old);
        for platform in ["win64", "windows-x64"] {
            write_package(platform, "windows-x64", "windows-x64");
            let report = inspect().unwrap();
            assert_eq!(report["previousPackage"], "independentPreinstall");
            assert_eq!(report["plugins"][0]["previousBundledVersion"], "1.2.3");
            assert_eq!(report["automaticDownloads"], false);
        }
        write_package("win64", "linux-x64", "linux-x64");
        assert_eq!(
            inspect().unwrap_err(),
            "Invalid previous preinstall receipt"
        );
        write_package("win64", "windows-x64", "linux-x64");
        assert_eq!(inspect().unwrap_err(), "Missing previous plugin identity");
        fs::write(receipt, b"altered").unwrap();
        assert_eq!(
            inspect().unwrap_err(),
            "Previous preinstall receipt changed"
        );
        assert!(!old.join("user").exists());
        fs::remove_dir_all(old).unwrap();
    }

    #[test]
    fn absent_input_never_creates_a_new_root_or_claims_known_history() {
        let missing =
            std::env::temp_dir().join(format!("achbit-preflight-missing-{}", std::process::id()));
        let result = inventory(&UserDirectories::isolated(&missing), &missing).unwrap();
        assert_eq!(result["previousPackage"], "unknown");
        assert_eq!(result["settingsPresent"], false);
        assert_eq!(result["automaticDownloads"], false);
        assert!(!missing.exists());
    }

    #[test]
    fn inventories_new_and_legacy_distributions_without_inventing_missing_choices() {
        let old =
            std::env::temp_dir().join(format!("achbit-preflight-{:x}", getrandom::u64().unwrap()));
        fs::create_dir(&old).unwrap();
        let dirs = UserDirectories::isolated(&old.join("user"));
        let meta = old.join("BUILDINFO.json");
        let report = || inventory(&dirs, &old).unwrap();
        fs::write(&meta, r#"{"version":"0.8.12","bundledNativePlugins":[]}"#).unwrap();
        let core = report();
        assert_eq!(core["previousPackage"], "coreOnly");
        assert_eq!(
            core["plugins"].as_array().unwrap().len(),
            NativePlugin::ALL.len()
        );
        assert!(core["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["previouslyBundled"] == false));
        fs::write(
            old.join(format!(
                "achbit-first-party-provider{}",
                std::env::consts::EXE_SUFFIX
            )),
            b"do not execute",
        )
        .unwrap();
        assert_eq!(report()["previousPackage"], "unknown");
        fs::write(&meta, r#"{"version":"0.8.11"}"#).unwrap();
        assert_eq!(report()["previousPackage"], "providerPresent");
        assert!(report()["plugins"][0]["previouslyBundled"].is_null());
        let list = NativePlugin::ALL.map(|p| p.uri());
        fs::write(
            &meta,
            json!({"version":"0.8.12","bundledNativePlugins":list}).to_string(),
        )
        .unwrap();
        assert!(report()["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["previouslyBundled"] == true));
        fs::write(
            &meta,
            json!({"version":"0.8.12","bundledNativePlugins":[list[0],list[0]]}).to_string(),
        )
        .unwrap();
        assert_eq!(report()["previousPackage"], "unknown");
        assert!(!dirs.data_dir.exists());
        fs::remove_dir_all(old).unwrap();
    }
}
