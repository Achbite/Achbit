//! Local, advisory inventory before replacing an old CLI. No Host is started
//! and no executable, account or workspace in the old directory is opened.
use achbit_host_connection::UserDirectories;
use serde_json::{json, Value};
use std::{fs, io::Read, path::Path};

fn metadata(path: &Path) -> Result<Option<Value>, String> {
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
    let value: Value =
        serde_json::from_slice(&content).map_err(|e| format!("Invalid {}: {e}", path.display()))?;
    if !value.is_object() {
        return Err(format!("Invalid metadata: {}", path.display()));
    }
    Ok(Some(value))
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
    let known = provider.is_file() && old.as_ref().is_some_and(|item| item["version"].is_string());
    let mut entries = Vec::new();
    for uri in [
        "plugin://pdf@first-party",
        "plugin://documents@builtin",
        "plugin://arxiv@first-party",
        "plugin://github@first-party",
    ] {
        let requires_check = if let Some(plugin) =
            achbit_host_connection::plugin_artifact::NativePlugin::from_uri(uri)
        {
            !plugin.bundled()
                || dirs
                    .data_dir
                    .join(plugin.descriptor().storage)
                    .join("registry-v2.sqlite3")
                    .try_exists()
                    .map_err(|e| e.to_string())?
        } else {
            false
        };
        entries.push(
            json!({"uri":uri,"disabled":disabled.iter().any(|id|id==uri),
               "policy":if requires_check {"checkHostRegistration"} else {"keepBundled"}}),
        );
    }
    Ok(
        json!({"schemaVersion":1,"oldDirectory":previous,"configRoot":dirs.config_dir,"dataRoot":dirs.data_dir,
        "previousVersion":old.as_ref().and_then(|item| item["version"].as_str()),
        "previousPackage":if known {"providerPresent"} else {"unknown"},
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
    fn absent_input_never_creates_a_new_root_or_claims_known_history() {
        let missing =
            std::env::temp_dir().join(format!("achbit-preflight-missing-{}", std::process::id()));
        let result = inventory(&UserDirectories::isolated(&missing), &missing).unwrap();
        assert_eq!(result["previousPackage"], "unknown");
        assert_eq!(result["settingsPresent"], false);
        assert_eq!(result["automaticDownloads"], false);
        assert!(!missing.exists());
    }
}
