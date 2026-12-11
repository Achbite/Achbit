//! Resolve the registered Windows CLI to a native image and individual arguments.
//! The account Host does not need a command interpreter for npm shims.
use super::protocol::Kind;
use serde::Deserialize;
use std::{
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[cfg(windows)]
pub(super) fn command(kind: Kind, registered: &Path) -> Result<Command, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    resolve(kind, registered, std::env::split_paths(&path))
}

#[cfg(windows)]
pub(super) fn member_command(kind: Kind, registered: &Path) -> Result<Command, String> {
    if kind != Kind::Dsh {
        return command(kind, registered);
    }
    // Match the account adapter's package resolution, but a member uses the
    // Node executable delivered with this Host instead of consulting PATH.
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let root = achbit_host_connection::runtime_root(
        current.parent().ok_or("member_runtime_directory_missing")?,
    )
    .map_err(|e| e.to_string())?;
    let node = root.join("node/bin/node.exe");
    let resolved = resolve(
        kind,
        registered,
        node.parent().map(Path::to_owned).into_iter(),
    )?;
    let entry = member_entry(&resolved)?;
    let package = entry
        .parent()
        .and_then(Path::parent)
        .ok_or("external_agent_windows_package_bin_invalid")?;
    let manifest: serde_json::Value = serde_json::from_reader(
        fs::File::open(package.join("package.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if manifest["name"] != "@deepseek-ai/dsh"
        || manifest["version"] != "0.2.2-rc.5"
        || entry != package.join("lib/bin.js")
    {
        return Err("external_agent_windows_dsh_entry_unverified".into());
    }
    let mut cmd = Command::new(
        node.canonicalize()
            .map_err(|e| format!("external_agent_windows_node_unavailable: {e}"))?,
    );
    cmd.arg(entry);
    Ok(cmd)
}

#[cfg(windows)]
pub(super) fn member_entry(cmd: &Command) -> Result<&Path, String> {
    let mut args = cmd.get_args();
    let entry = args
        .next()
        .map(Path::new)
        .ok_or("external_agent_windows_expected_package_entry")?;
    if args.next().is_some() || !entry.is_absolute() {
        return Err("external_agent_windows_expected_package_entry".into());
    }
    Ok(entry)
}

#[cfg(windows)]
pub(super) fn pin_entry(entry: &Path) -> Result<Vec<fs::File>, String> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    };
    let parent = entry
        .parent()
        .ok_or("external_agent_windows_expected_package_entry")?;
    let mut pins = Vec::new();
    for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        pins.push(
            crate::windows_publish::pin_directory(dir)
                .map_err(|e| format!("external_agent_windows_install_directory: {e}"))?,
        );
    }
    let file = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(entry)
        .map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("external_agent_windows_invalid_package_entry".into());
    }
    pins.push(file);
    Ok(pins)
}

fn extension_is(file: &Path, name: &str) -> bool {
    file.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(name))
}

#[derive(Deserialize)]
struct Manifest {
    name: String,
    bin: serde_json::Value,
}

fn package_entry(root: &Path, package: &str, command: &str) -> Option<PathBuf> {
    let manifest: Manifest =
        serde_json::from_reader(fs::File::open(root.join("package.json")).ok()?).ok()?;
    if manifest.name != package {
        return None;
    }
    let relative = Path::new(
        manifest
            .bin
            .as_str()
            .or_else(|| manifest.bin.get(command)?.as_str())?,
    );
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let bin = root.join(relative);
    (bin.is_file()
        && bin
            .canonicalize()
            .ok()?
            .starts_with(root.canonicalize().ok()?))
    .then_some(bin)
}

fn resolve(
    kind: Kind,
    selected: &Path,
    node_dirs: impl Iterator<Item = PathBuf>,
) -> Result<Command, String> {
    let (command, package) = match kind {
        Kind::Codex => ("codex", "@openai/codex"),
        Kind::Dsh => ("dsh", "@deepseek-ai/dsh"),
        Kind::Pi => ("pi", "@earendil-works/pi-coding-agent"),
        _ => return Err("external_account_provider_unsupported".into()),
    };
    if !selected.is_absolute() || !selected.is_file() {
        return Err("external_account_windows_entry_unavailable".into());
    }
    if extension_is(selected, "exe") {
        return Ok(Command::new(selected));
    }
    let parent = selected
        .parent()
        .ok_or("external_account_windows_entry_unavailable")?;
    let entry = if extension_is(selected, "cmd") || extension_is(selected, "ps1") {
        if !selected
            .file_stem()
            .is_some_and(|s| s.eq_ignore_ascii_case(command))
        {
            return Err("external_account_windows_npm_shim_name_invalid".into());
        }
        let modules = if parent
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(".bin"))
        {
            parent
                .parent()
                .ok_or("external_account_windows_package_not_found")?
                .to_owned()
        } else {
            parent.join("node_modules")
        };
        package_entry(&modules.join(package), package, command)
    } else {
        // Other package managers can register the package's bin directly.
        let selected_bin = selected
            .canonicalize()
            .map_err(|_| "external_account_windows_entry_unavailable")?;
        parent
            .ancestors()
            .find_map(|dir| package_entry(dir, package, command))
            .filter(|bin| bin.canonicalize().is_ok_and(|path| path == selected_bin))
    }
    .ok_or("external_account_windows_package_bin_invalid")?;
    if extension_is(&entry, "exe") {
        return Ok(Command::new(entry));
    }
    if !["js", "mjs", "cjs"]
        .iter()
        .any(|ext| extension_is(&entry, ext))
    {
        return Err("external_account_windows_bin_type_unsupported".into());
    }
    let node = std::iter::once(parent.to_owned())
        .chain(node_dirs)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("node.exe"))
        .find(|path| path.is_file())
        .ok_or("external_account_windows_node_exe_unavailable")?;
    let mut cmd = Command::new(node);
    cmd.arg(entry);
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_native_or_official_npm_bins_as_separate_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("CLI tools & settings");
        let modules = base.join("node_modules");
        let shim_dir = modules.join(".bin");
        let dsh = modules.join("@deepseek-ai/dsh");
        let codex = modules.join("@openai/codex");
        for dir in [&shim_dir, &dsh.join("lib"), &codex.join("bin")] {
            fs::create_dir_all(dir).unwrap();
        }
        let dsh_js = dsh.join("lib/bin.js");
        let codex_exe = codex.join("bin/codex.exe");
        let global_shim = base.join("codex.CMD");
        let local_shim = shim_dir.join("dsh.ps1");
        let node = base.join("node.exe");
        for p in [&node, &dsh_js, &codex_exe, &global_shim, &local_shim] {
            fs::write(p, []).unwrap();
        }
        fs::write(
            dsh.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","bin":{"dsh":"./lib/bin.js"}}"#,
        )
        .unwrap();
        fs::write(
            codex.join("package.json"),
            r#"{"name":"@openai/codex","bin":{"codex":"bin/codex.exe"}}"#,
        )
        .unwrap();
        for selected in [&global_shim, &codex_exe] {
            let cmd = resolve(Kind::Codex, selected, std::iter::empty()).unwrap();
            assert_eq!(Path::new(cmd.get_program()), codex_exe);
            assert_eq!(cmd.get_args().count(), 0);
        }
        let codex_js = codex.join("bin/codex.js");
        fs::write(&codex_js, []).unwrap();
        fs::write(
            codex.join("package.json"),
            r#"{"name":"@openai/codex","bin":{"codex":"bin/codex.js"}}"#,
        )
        .unwrap();
        let cmd = resolve(Kind::Codex, &global_shim, std::iter::empty()).unwrap();
        assert_eq!(Path::new(cmd.get_program()), node);
        assert_eq!(
            cmd.get_args().map(Path::new).collect::<Vec<_>>(),
            [codex_js.as_path()]
        );
        for selected in [&local_shim, &dsh_js] {
            let cmd = resolve(Kind::Dsh, selected, std::iter::once(base.clone())).unwrap();
            assert_eq!(Path::new(cmd.get_program()), node);
            assert_eq!(
                cmd.get_args().map(Path::new).collect::<Vec<_>>(),
                [dsh_js.as_path()]
            );
        }
        assert!(resolve(Kind::Codex, &local_shim, std::iter::once(base.clone())).is_err());
        assert!(resolve(Kind::Dsh, &local_shim, std::iter::empty()).is_err());
        fs::write(
            dsh.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","bin":"../outside.js"}"#,
        )
        .unwrap();
        assert!(resolve(Kind::Dsh, &local_shim, std::iter::once(base)).is_err());
    }
}
