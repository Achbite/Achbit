//! Resolve the installed public npm entry before an automatic account lookup.
//! Registration type, a shim's filename and its emitted ACP messages are not identity proofs.
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    process::Command,
};

pub(super) struct Install {
    pub entry: PathBuf,
    pub modules: PathBuf,
    pub node: PathBuf,
}

fn manifest(package: &Path, name: &str) -> Option<Value> {
    let file = fs::File::open(package.join("package.json")).ok()?;
    let data: Value = serde_json::from_reader(file.take(256 * 1024)).ok()?;
    (data["name"] == name).then_some(data)
}

fn native_binary(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
        return false;
    }
    let mut magic = [0; 4];
    fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && matches!(
            magic,
            [0x7f, b'E', b'L', b'F']
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xca, 0xfe, 0xba, 0xbf]
                | [0xbe, 0xba, 0xfe, 0xca]
                | [0xbf, 0xba, 0xfe, 0xca]
        )
}

fn node_for(modules: &Path) -> Option<PathBuf> {
    // The official archived distribution places a symlink to npm's standalone Node beside dsh.
    // Never run a script merely because it was named node next to the registered executable.
    #[cfg(target_os = "macos")]
    if let Ok(node) = modules.join(".bin/node").canonicalize() {
        if let Some(package) = node.parent().and_then(Path::parent) {
            if node==package.join("bin/node") && package.parent()?.file_name()?=="node_modules"
                && manifest(package,"node").is_some_and(|m| m["bin"]["node"]=="bin/node") && native_binary(&node)
                && Command::new("/usr/bin/codesign").args(["--verify","--strict","-R",r#"=anchor apple generic and certificate leaf[subject.OU] = "HX7739G8FX" and identifier "node""#])
                    .arg(&node).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
                    .status().is_ok_and(|status|status.success()) {
                return Some(node);
            }
        }
    }
    let candidate = achbit_kernel_runtime::shell_environment::find_command("node")?;
    let node = candidate.canonicalize().ok()?;
    (!candidate.starts_with(modules) && !node.starts_with(modules) && native_binary(&node))
        .then_some(node)
}

impl Install {
    pub fn resolve(program: &Path) -> Option<Self> {
        let entry = program.canonicalize().ok()?;
        let modules = entry
            .ancestors()
            .find(|d| d.file_name().is_some_and(|n| n == "node_modules"))?;
        let package = modules.join("@deepseek-ai/dsh");
        let cli = manifest(&package, "@deepseek-ai/dsh")?;
        let bin = Path::new(cli["bin"]["dsh"].as_str()?);
        if bin.is_absolute()
            || bin
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            || package.join(bin).canonicalize().ok()? != entry
            || !entry.starts_with(package.canonicalize().ok()?)
        {
            return None;
        }
        for name in [
            "dsh-llm",
            "dsh-deepseek-account",
            "dsh-authorization",
            "dsh-credentials-local",
            "dsh-llm-deepseek-account",
        ] {
            let id = format!("@deepseek-ai/{name}");
            let plugin = modules.join(&id).canonicalize().ok()?;
            let package = manifest(&plugin, &id)?;
            // npm owns version resolution. Readiness is negotiated with the selected modules.
            let entry = package["exports"]["."]["default"]
                .as_str()
                .or_else(|| package["exports"]["."].as_str())
                .or_else(|| package["exports"].as_str())
                .or_else(|| package["main"].as_str())
                .unwrap_or("index.js");
            let actual = plugin.join(entry).canonicalize().ok()?;
            if !actual.starts_with(&plugin) || !actual.is_file() {
                return None;
            }
        }
        let node = node_for(modules)?;
        Some(Self {
            entry: entry.clone(),
            modules: modules.to_owned(),
            node,
        })
    }
    pub fn for_member(program: &Path, catalog: &Path) -> Option<Self> {
        let install = Self::resolve(program)?;
        let runtime = catalog.parent()?.canonicalize().ok()?;
        (!install.modules.starts_with(&runtime) && !install.node.starts_with(&runtime))
            .then_some(install)
    }
    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.node);
        command.arg(&self.entry);
        command
    }
}

/// Old custom DSH transports can still expose their private account interface. They see their
/// dedicated member directory and registered runtime, just like the interactive member process.
pub(super) fn private_command(program: &Path, home: &Path) -> Result<Command, String> {
    use achbit_kernel_runtime::{
        executors::{new_process_scope_id, workspace_agent_command},
        file_access::{system_read_paths, FileAccessScope},
        shell_environment::unix_runtime_read_roots,
    };
    let mut files = FileAccessScope {
        read: system_read_paths(),
        network_access: true,
        ..Default::default()
    };
    files.read.push(home.into());
    files
        .read
        .extend(unix_runtime_read_roots(program).map_err(|e| e.to_string())?);
    let canonical = program.canonicalize().map_err(|e| e.to_string())?;
    if let Some(tree) = canonical
        .ancestors()
        .find(|d| d.file_name().is_some_and(|n| n == "node_modules"))
    {
        files.read.push(tree.into());
    }
    if let Some(node) = achbit_kernel_runtime::shell_environment::find_command("node") {
        files
            .read
            .extend(unix_runtime_read_roots(&node).map_err(|e| e.to_string())?);
    }
    if let Some(node) = program
        .parent()
        .map(|dir| dir.join("node"))
        .filter(|p| p.is_file())
    {
        files
            .read
            .extend(unix_runtime_read_roots(&node).map_err(|e| e.to_string())?);
    }
    workspace_agent_command(program, &[], home, home, &new_process_scope_id(), &files)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dsh_custom_shim_next_to_official_packages_gets_no_shared_account_source() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let modules = temp.path().join("node_modules");
        let package = modules.join("@deepseek-ai/dsh");
        fs::create_dir_all(package.join("lib")).unwrap();
        let regular = package.join("lib/bin.js");
        fs::write(&regular, "// isolated fixture").unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","version":"test","bin":{"dsh":"lib/bin.js"}}"#,
        )
        .unwrap();
        for name in [
            "dsh-llm",
            "dsh-deepseek-account",
            "dsh-authorization",
            "dsh-credentials-local",
            "dsh-llm-deepseek-account",
        ] {
            let dir = modules.join("@deepseek-ai").join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("index.js"), "// npm package fixture").unwrap();
            fs::write(
                dir.join("package.json"),
                serde_json::json!({"name":format!("@deepseek-ai/{name}"),"version":"independent-test-version"})
                    .to_string(),
            )
            .unwrap();
        }
        let node = modules.join("node");
        fs::create_dir_all(node.join("bin")).unwrap();
        fs::write(
            node.join("package.json"),
            r#"{"name":"node","bin":{"node":"bin/node"}}"#,
        )
        .unwrap();
        // A harmless native executable suffices to exercise layout resolution. Neither CLI is run.
        fs::copy("/bin/sh", node.join("bin/node")).unwrap();
        let bin = modules.join(".bin");
        fs::create_dir(&bin).unwrap();
        symlink(node.join("bin/node"), bin.join("node")).unwrap();
        symlink(&regular, bin.join("dsh")).unwrap();
        fs::write(bin.join("custom"), "#!/bin/sh\nexit 1").unwrap();
        let allowed = Install::resolve(&bin.join("dsh")).unwrap();
        assert_eq!(allowed.entry, regular.canonicalize().unwrap());
        assert_eq!(allowed.command().get_program(), allowed.node.as_os_str());
        assert_eq!(
            allowed.command().get_args().next().unwrap(),
            allowed.entry.as_os_str()
        );
        assert!(Install::resolve(&bin.join("custom")).is_none());
        assert!(Install::for_member(&regular, &temp.path().join("catalog.sqlite3")).is_none());
    }
}
