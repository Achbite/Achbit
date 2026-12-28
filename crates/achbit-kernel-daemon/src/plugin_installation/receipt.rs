//! A v1 receipt describes where this Host obtained one installed copy. It grants
//! no permission and makes no assertion of first-party publisher identity.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const RECEIPT: &str = ".achbit-marketplace-v1.json";
const MAX_RECEIPT: u64 = 64 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    pub(super) id: String,
    pub(super) version: String,
    pub(super) sha256: String,
}

// A local import controls only <leaf> and its descendants. Never search those
// for a receipt, even if they contain a convincing nested packages/<id> tree.
fn location<'a>(packages: &Path, plugin: &'a Value) -> Option<(&'a Path, PathBuf)> {
    let path = Path::new(plugin["path"].as_str()?);
    let root = if plugin["kind"] == "guidance" {
        if path.file_name()? != "SKILL.md" {
            return None;
        }
        path.parent()?
    } else {
        path
    };
    let instance = root.parent()?;
    let id = instance.file_name()?.to_str()?;
    if id.len() != 32
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
        || instance.parent()? != packages.canonicalize().ok()?
        || !instance.symlink_metadata().ok()?.is_dir()
        || !root.symlink_metadata().ok()?.is_dir()
        || root.canonicalize().ok()?.as_os_str() != root.as_os_str()
    {
        return None;
    }
    Some((root, instance.join(RECEIPT)))
}

fn identity(plugin: &Value, source: &Source) -> Value {
    json!({
        "schemaVersion": 1,
        "marketplace": source,
        "kind": plugin["kind"],
        "manifestId": plugin["id"],
        "registrationId": plugin["registrationId"],
        "path": plugin["path"]
    })
}

// Frame paths and lengths so neither a rename nor splitting a resource can
// preserve the digest. Limit work even if a registered copy has been edited.
fn digest(root: &Path, identity: &Value) -> io::Result<String> {
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(identity)?);
    let mut remaining = 512_u64 * 1024 * 1024;
    let mut entries = 65_536usize;
    let mut pending = vec![root.to_owned()];
    while let Some(path) = pending.pop() {
        let metadata = path.symlink_metadata()?;
        let relative = path.strip_prefix(root).expect("descendant path");
        let name = relative.to_str().ok_or(io::ErrorKind::InvalidData)?;
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        if metadata.is_dir() {
            hash.update(b"d");
            let start = pending.len();
            for item in fs::read_dir(path)? {
                entries = entries.checked_sub(1).ok_or(io::ErrorKind::InvalidData)?;
                pending.push(item?.path());
            }
            pending[start..].sort_unstable();
        } else if metadata.is_file() {
            let size = metadata.len();
            remaining = remaining
                .checked_sub(size)
                .ok_or(io::ErrorKind::InvalidData)?;
            hash.update(b"f");
            hash.update(size.to_le_bytes());
            if io::copy(&mut fs::File::open(path)?.take(size + 1), &mut hash)? != size {
                return Err(io::ErrorKind::InvalidData.into());
            }
        } else {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn record(packages: &Path, plugin: &mut Value, source: &Source) -> io::Result<()> {
    let (root, path) = location(packages, plugin).ok_or(io::ErrorKind::InvalidData)?;
    let mut receipt = identity(plugin, source);
    receipt["installationSha256"] = json!(digest(root, &receipt)?);
    let bytes = serde_json::to_vec(&receipt)?;
    if bytes.len() as u64 > MAX_RECEIPT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // This new instance is not registered until the settings write succeeds.
    let mut file = fs::File::create_new(path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    plugin["marketplace"] = json!(source);
    Ok(())
}

fn verified(packages: &Path, plugin: &Value) -> Option<Source> {
    let (root, path) = location(packages, plugin)?;
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_RECEIPT {
        return None;
    }
    let bytes = fs::File::open(path).ok()?.take(MAX_RECEIPT + 1);
    let mut receipt: Value = serde_json::from_reader(bytes).ok()?;
    let source: Source = serde_json::from_value(receipt["marketplace"].clone()).ok()?;
    if source.id.trim().is_empty()
        || source.version.trim().is_empty()
        || source.sha256.len() != 64
        || !source.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let hash = receipt.as_object_mut()?.remove("installationSha256")?;
    if receipt != identity(plugin, &source) || hash != digest(root, &receipt).ok()? {
        return None;
    }
    Some(source)
}

// Only the management view requests provenance. Broken or missing evidence
// leaves a normal, manageable registration with its original settings intact.
pub(crate) fn attach_marketplace(packages: &Path, plugin: &mut Value) {
    if let Some(fields) = plugin.as_object_mut() {
        fields.remove("marketplace");
    }
    if plugin.get("error").is_none() {
        if let Some(source) = verified(packages, plugin) {
            plugin["marketplace"] = json!(source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_name_or_package_supplied_receipts_do_not_prove_a_skill_mount() {
        let temp = tempfile::tempdir().unwrap();
        let packages = temp.path().canonicalize().unwrap();
        let directory = packages.join("b".repeat(32));
        let root = directory.join("sample");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("SKILL.md");
        fs::write(&path, "# Sample").unwrap();
        let mut plugin = json!({"kind":"guidance", "id":"Sample", "path":path,
            "registrationId":"guidance:first", "marketplace":{"id":"claimed"}});
        attach_marketplace(&packages, &mut plugin);
        assert!(plugin.get("marketplace").is_none());
        let source = Source {
            id: "sample-skill".into(),
            version: "1.2".into(),
            sha256: "f".repeat(64),
        };
        record(&packages, &mut plugin, &source).unwrap();
        attach_marketplace(&packages, &mut plugin);
        assert_eq!(plugin["marketplace"]["id"], "sample-skill");

        let mut edited = plugin.clone();
        fs::write(&path, "# Change").unwrap();
        attach_marketplace(&packages, &mut edited);
        assert!(edited.get("marketplace").is_none());
        fs::write(&path, "# Sample").unwrap();

        let mut second = plugin.clone();
        second["registrationId"] = json!("guidance:second");
        attach_marketplace(&packages, &mut second);
        assert!(second.get("marketplace").is_none());

        let receipt = directory.join(RECEIPT);
        let bytes = fs::read(&receipt).unwrap();
        let other = packages.join("a".repeat(32));
        fs::create_dir_all(other.join("sample")).unwrap();
        fs::write(other.join(RECEIPT), &bytes).unwrap();
        let copy = other.join("sample/SKILL.md");
        fs::copy(&path, &copy).unwrap();
        let mut moved = plugin.clone();
        moved["path"] = json!(copy);
        attach_marketplace(&packages, &mut moved);
        assert!(moved.get("marketplace").is_none());

        let mut altered: Value = serde_json::from_slice(&bytes).unwrap();
        altered["marketplace"]["version"] = json!("2");
        fs::write(&receipt, altered.to_string()).unwrap();
        attach_marketplace(&packages, &mut plugin);
        assert!(plugin.get("marketplace").is_none());

        // A package can even contain an otherwise valid receipt and a nested
        // package tree. Only the Host-owned instance directory can supply one.
        let nested = root.join("c".repeat(32)).join("sample");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("SKILL.md"), "# Sample").unwrap();
        plugin["path"] = json!(nested.join("SKILL.md"));
        record(&root, &mut plugin, &source).unwrap();
        attach_marketplace(&packages, &mut plugin);
        assert!(plugin.get("marketplace").is_none());
    }
}
