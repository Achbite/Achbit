use serde_json::Value;
use std::{fs, path::Path};

pub(crate) fn read_best_effort_json_file(path: &Path) -> Option<Value> {
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

pub(crate) fn read_optional_json_file(path: &Path) -> Result<Option<Value>, String> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("read {}: {error}", path.display())),
    };
    serde_json::from_str(&content)
        .map(Some)
        .map_err(|error| format!("parse {}: {error}", path.display()))
}

pub(crate) fn atomic_write_json(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    let content = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp)
        .map_err(|error| format!("open {}: {error}", tmp.display()))?;
    file.write_all(content.as_bytes())
        .map_err(|error| format!("write {}: {error}", tmp.display()))?;
    drop(file);
    fs::rename(&tmp, path).map_err(|error| format!("rename {}: {error}", path.display()))
}

pub(crate) fn merge_object(target: &mut Value, patch: &Value) {
    let Some(target_object) = target.as_object_mut() else {
        return;
    };
    let Some(patch_object) = patch.as_object() else {
        return;
    };
    for (key, value) in patch_object {
        if value.is_null() {
            target_object.remove(key);
        } else {
            target_object.insert(key.clone(), value.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::now_millis;
    use serde_json::json;

    #[test]
    fn optional_json_distinguishes_absence_from_invalid_content() {
        let root = std::env::temp_dir().join(format!(
            "achbit-json-read-{}-{}",
            std::process::id(),
            now_millis()
        ));
        let path = root.join("settings.json");
        assert_eq!(
            read_optional_json_file(&path).expect("missing is valid"),
            None
        );

        std::fs::create_dir_all(&root).expect("create owned temporary root");
        std::fs::write(&path, "{").expect("write invalid json");
        let error = read_optional_json_file(&path).expect_err("invalid JSON must fail");
        assert!(error.contains("parse"), "{error}");

        std::fs::write(&path, r#"{"value":1}"#).expect("write valid json");
        assert_eq!(
            read_optional_json_file(&path).expect("read valid json"),
            Some(json!({"value": 1}))
        );
        std::fs::remove_dir_all(root).expect("remove owned temporary root");
    }
}
