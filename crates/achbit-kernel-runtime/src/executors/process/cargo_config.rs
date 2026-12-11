//! Only registry and source settings belong in the workspace Shell's shared Cargo cache.
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::Mutex,
};
use toml::{Table, Value};

pub(super) fn refresh(user_home: Option<&Path>, cache: &Path) -> io::Result<()> {
    static REFRESH: Mutex<()> = Mutex::new(());
    let _guard = REFRESH.lock().unwrap_or_else(|error| error.into_inner());
    if user_home
        .and_then(|path| path.canonicalize().ok())
        .as_deref()
        == Some(&cache.canonicalize()?)
    {
        // CARGO_HOME was deliberately set to this very directory. These are the user's files.
        return Ok(());
    }
    let mirrors = user_home.and_then(|home| {
        // When both files exist Cargo gives the extensionless file precedence.
        let legacy = home.join("config");
        let source = if legacy.exists() {
            legacy
        } else {
            home.join("config.toml")
        };
        let config = fs::read_to_string(source).ok()?.parse::<Table>().ok()?;
        mirror_settings(config)
    });
    let target = cache.join("config.toml");
    if let Some(mirrors) = mirrors {
        if fs::read_to_string(&target).ok().as_deref() != Some(&mirrors) {
            let mut temp = tempfile::NamedTempFile::new_in(cache)?;
            temp.write_all(mirrors.as_bytes())?;
            temp.persist(&target)?;
        }
    } else {
        remove_if_present(&target)?;
    }
    // Older Hosts copied either filename verbatim. It would override the projection above.
    remove_if_present(&cache.join("config"))
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn mirror_settings(mut config: Table) -> Option<String> {
    let mut mirrors = Table::new();
    for group in ["source", "registries"] {
        let Some(Value::Table(mut entries)) = config.remove(group) else {
            continue;
        };
        entries.retain(|_, entry| {
            let Some(settings) = entry.as_table_mut() else {
                return false;
            };
            settings.retain(|key, value| {
                let Some(text) = value.as_str() else {
                    return false;
                };
                match (group, key) {
                    ("source", "registry" | "git") | ("registries", "index") => {
                        let url = text.strip_prefix("sparse+").unwrap_or(text);
                        reqwest::Url::parse(url).is_ok_and(|url| {
                            url.username().is_empty()
                                && url.password().is_none()
                                && url.query().is_none()
                                && url.fragment().is_none()
                        })
                    }
                    (
                        "source",
                        "replace-with" | "directory" | "local-registry" | "rev" | "branch" | "tag",
                    )
                    | ("registries", "protocol") => true,
                    _ => false,
                }
            });
            !settings.is_empty()
        });
        if !entries.is_empty() {
            mirrors.insert(group.into(), Value::Table(entries));
        }
    }
    (!mirrors.is_empty()).then(|| mirrors.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_cargo_mirrors_follow_source_changes_and_removal() {
        let user = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let source = user.path().join("config.toml");
        let old = user.path().join("config");
        let target = cache.path().join("config.toml");
        let legacy = cache.path().join("config");
        let config = r#"
            [source.crates-io]
            replace-with = "mirror"
            [source.mirror]
            registry = "sparse+https://example.invalid/index/"
            [registries.team]
            index = "https://example.invalid/team"
            token = "fixture-only"
            [registries.private]
            index = "https://fixture-only@example.invalid/index"
            [alias]
            obsolete = "version"
        "#;
        fs::write(&source, config).unwrap();
        fs::write(&legacy, config).unwrap(); // Old Host cache.
        fs::write(&old, "[source.local]\ndirectory = 'vendor'").unwrap();
        let sync = || refresh(Some(user.path()), cache.path()).unwrap();
        sync();
        assert!(!legacy.exists());
        assert_eq!(
            fs::read_to_string(&target)
                .unwrap()
                .parse::<Table>()
                .unwrap()["source"]["local"]["directory"]
                .as_str(),
            Some("vendor")
        );
        fs::remove_file(old).unwrap();
        sync();
        let content = fs::read_to_string(&target).unwrap();
        let actual = content.parse::<Table>().unwrap();
        assert_eq!(
            actual["source"]["crates-io"]["replace-with"].as_str(),
            Some("mirror")
        );
        assert_eq!(
            actual["source"]["mirror"]["registry"].as_str(),
            Some("sparse+https://example.invalid/index/")
        );
        assert_eq!(
            actual["registries"]["team"]["index"].as_str(),
            Some("https://example.invalid/team")
        );
        assert!(!content.contains("fixture-only") && !content.contains("obsolete"));
        fs::write(&source, "malformed = [").unwrap();
        sync();
        assert!(!target.exists());
        fs::write(&source, config).unwrap();
        sync();
        fs::remove_file(&source).unwrap();
        sync();
        sync();
        assert!(!target.exists() && !legacy.exists());
        fs::write(&target, config).unwrap();
        refresh(Some(cache.path()), cache.path()).unwrap();
        assert_eq!(fs::read_to_string(target).unwrap(), config);
    }
}
