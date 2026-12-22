use achbit_kernel_runtime::shell_environment::{self, ShellProgram};
use serde_json::{json, Value};
use std::path::PathBuf;

/// Only a fresh native run can opt in. Restores keep the recorded backend.
pub(crate) fn workspace_backend() -> Result<&'static str, String> {
    #[cfg(all(windows, feature = "debug-control"))]
    if let Some(value) = std::env::var_os("ACHBIT_DEBUG_WINDOWS_SANDBOX") {
        return match value.to_str() {
            Some("windows-lpac") => Ok("windows-lpac"),
            #[cfg(feature = "windows-mxc")]
            Some("windows-mxc") => Ok("windows-mxc"),
            _ => Err(
                "Unsupported ACHBIT_DEBUG_WINDOWS_SANDBOX selection for this Debug build".into(),
            ),
        };
    }
    Ok(achbit_kernel_runtime::workspace_sandbox::native_backend_id())
}

/// A pinned Debug Host keeps the selection used by automation. Otherwise the
/// user's choice applies to new native runs only, never to WSL or restores.
pub(crate) fn selectable_windows_sandbox() -> bool {
    cfg!(all(windows, feature = "windows-mxc"))
        && (!cfg!(feature = "debug-control")
            || std::env::var_os("ACHBIT_DEBUG_WINDOWS_SANDBOX").is_none())
}

fn native_run_backend(settings: &Value) -> Result<&'static str, String> {
    if selectable_windows_sandbox() {
        match settings
            .get("agent.windows.sandbox")
            .and_then(Value::as_str)
        {
            Some("windows-mxc") => return Ok("windows-mxc"),
            Some("windows-lpac") | None => {}
            _ => return Err("Unsupported Windows workspace sandbox backend".into()),
        }
    }
    workspace_backend()
}

/// Session and direct Debug calls must both execute the probed backend. Keep
/// an explicit experimental selection on resume, even if no longer installed.
pub(crate) fn bound_workspace_backend(environment: &Value, requested: &str) -> Option<String> {
    let captured = environment["workspaceSandbox"]["backend"].as_str()?;
    (requested != "platform-default" || captured == "windows-mxc").then(|| captured.to_owned())
}

/// Recheck basic facts at each new run. A resumed run keeps its journaled snapshot.
pub(crate) fn prepare(
    settings: &Value,
    previous: Option<&Value>,
    restoring: bool,
) -> Result<Value, String> {
    validate_settings(settings)?;
    let configuration = json!({
        "executionTarget": settings.get("_executionTarget").cloned().unwrap_or_else(|| json!({"kind":"native"})),
        "responseLanguage": response_language_setting(settings)?,
        "windowsShell": settings.get("agent.windows.shell").and_then(Value::as_str).unwrap_or("auto"),
        "gitBashPath": settings.get("agent.windows.gitBashPath").and_then(Value::as_str).unwrap_or(""),
        "revision": settings.get("agent.environmentRevision").and_then(Value::as_u64).unwrap_or(0),
    });
    if let Some(saved) = previous {
        if restoring {
            validate_snapshot(saved)?;
            return Ok(saved.clone());
        }
    }
    let target = &configuration["executionTarget"];
    validate_execution_target(target)?;
    if target["kind"] == "wsl" {
        let wsl = achbit_kernel_runtime::wsl_execution::WslExecution {
            distribution: target["distribution"]
                .as_str()
                .ok_or("WSL distribution missing")?
                .into(),
            worker: target["worker"]
                .as_str()
                .ok_or("WSL worker missing")?
                .into(),
        };
        let mut worker_settings = settings.clone();
        worker_settings
            .as_object_mut()
            .ok_or("Settings must be an object")?
            .remove("_executionTarget");
        let mut environment = wsl
            .describe(&worker_settings)
            .map_err(|error| error.to_string())?;
        validate_snapshot(&environment)?;
        environment["executionTarget"] = target.clone();
        environment["configuration"] = configuration;
        return Ok(environment);
    }
    let locale = system_locale();
    let preference = response_language_setting(settings)?;
    let backend = native_run_backend(settings)?;
    let shell = selected_shell(settings, backend)?;
    let execution_path = host_execution_path(configuration["revision"].as_u64().unwrap_or(0))?;
    let path_directories = std::env::split_paths(&execution_path).collect::<Vec<_>>();
    let command_paths: serde_json::Map<String, Value> = [
        "git", "rg", "node", "npm", "pnpm", "python", "python3", "cargo", "rustc", "go", "java",
        "dotnet", "cmake", "make", "ninja", "gcc", "clang", "cl", "docker", "podman", "colima",
    ]
    .into_iter()
    .filter_map(|name| {
        shell_environment::find_command_in(name, &path_directories)
            .map(|path| (name.to_string(), json!(path)))
    })
    .collect();
    let commands: Vec<_> = command_paths.keys().cloned().collect();
    let sandbox = achbit_kernel_runtime::workspace_sandbox::probe_for_backend(
        backend,
        configuration["revision"].as_u64().unwrap_or(0),
        &shell,
        &execution_path.to_string_lossy(),
    );
    let kernel_path = std::env::current_exe().map_err(|error| error.to_string())?;
    let executable_dir = kernel_path
        .parent()
        .ok_or("Kernel executable has no directory")?;
    let docs = achbit_host_connection::runtime_root(executable_dir)
        .map_err(|error| error.to_string())?
        .join("docs/product");
    let product_docs_path = match std::fs::metadata(&docs) {
        Ok(metadata) if metadata.is_dir() => Some(docs),
        Ok(_) => return Err("Packaged product documentation path is not a directory".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    let mut runtime_executables = json!({ "kernel": kernel_path });
    if let Some(directory) = kernel_path.parent() {
        let cli = directory.join(if cfg!(windows) {
            "achbit-cli.exe"
        } else {
            "achbit-cli"
        });
        if cli.is_file() {
            runtime_executables["cli"] = json!(cli);
        }
    }
    Ok(json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "locale": locale,
        "responseLanguage": if preference == "auto" { locale.as_deref() } else { Some(preference) },
        "userShell": std::env::var(if cfg!(windows) { "COMSPEC" } else { "SHELL" }).ok(),
        "configuration": configuration,
        "executionTarget": { "kind": "native" },
        "shellAvailable": shell.executable.is_file(),
        "shell": shell,
        "developerCommands": commands,
        "commandPaths": command_paths,
        "runtimeExecutables": runtime_executables,
        "hostDataDirectory": achbit_host_connection::UserDirectories::resolve()
            .map_err(|error| error.to_string())?.data_dir,
        "productDocsPath": product_docs_path,
        "executionPath": execution_path.to_string_lossy(),
        "workspaceShellSupported": sandbox.available,
        "workspaceSandbox": sandbox,
    }))
}

/// The macOS GUI does not inherit the user's terminal startup environment.
/// Capture its PATH once per Host refresh, then share it between discovery and execution.
pub(crate) fn host_execution_path(_revision: u64) -> Result<std::ffi::OsString, String> {
    #[cfg(target_os = "macos")]
    {
        use std::sync::{Mutex, OnceLock};
        type CapturedPath = Option<(u64, Result<std::ffi::OsString, String>)>;
        static USER_PATH: OnceLock<Mutex<CapturedPath>> = OnceLock::new();
        let mut captured = USER_PATH
            .get_or_init(|| Mutex::new(None))
            .lock()
            .map_err(|error| error.to_string())?;
        if captured
            .as_ref()
            .is_none_or(|(revision, _)| *revision != _revision)
        {
            let path = std::env::var_os("SHELL")
                .ok_or_else(|| "host_shell_environment_failed: user SHELL is not set".to_string())
                .and_then(|shell| {
                    shell_environment::login_shell_path(std::path::Path::new(&shell))
                        .map_err(|error| error.to_string())
                });
            *captured = Some((_revision, path));
        }
        let path = captured
            .as_ref()
            .expect("captured user PATH")
            .1
            .as_ref()
            .map_err(Clone::clone)?;
        shell_environment::resolved_agent_shell_path_from(Some(path))
            .map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    shell_environment::resolved_agent_shell_path().map_err(|error| error.to_string())
}

fn valid_wsl_target(target: &Value) -> bool {
    target.as_object().is_some_and(|object| object.len() == 3)
        && target["kind"] == "wsl"
        && ["distribution", "worker"].iter().all(|key| {
            target[key]
                .as_str()
                .is_some_and(|value| !value.trim().is_empty() && !value.contains('\0'))
        })
}

// Project settings are normalized before becoming an execution target. Unknown
// targets cannot be implemented by quietly taking the native Shell branch.
fn validate_execution_target(target: &Value) -> Result<(), String> {
    if (target["kind"] == "native" && target.as_object().is_some_and(|obj| obj.len() == 1))
        || valid_wsl_target(target)
    {
        return Ok(());
    }
    Err("Unsupported or invalid execution target. Choose native or a configured WSL worker.".into())
}

fn validate_snapshot(snapshot: &Value) -> Result<(), String> {
    // Compare only the saved run's facts. A later project setting applies to new runs.
    if let Some(target) = snapshot.get("executionTarget") {
        validate_execution_target(target)?;
    }
    if let Some(captured) = snapshot["configuration"].get("executionTarget") {
        if snapshot.get("executionTarget") != Some(captured) {
            return Err("Saved execution target does not match the prepared configuration.".into());
        }
    }
    let shell: ShellProgram =
        serde_json::from_value(snapshot["shell"].clone()).map_err(|error| error.to_string())?;
    if !matches!(shell.tool.as_str(), "bash" | "powershell")
        || !snapshot["os"].is_string()
        || !snapshot["arch"].is_string()
        || !snapshot["shellAvailable"].is_boolean()
        || !snapshot["executionPath"].is_string()
        || !snapshot["workspaceShellSupported"].is_boolean()
        || !snapshot["developerCommands"]
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string))
    {
        return Err("Saved execution environment is invalid.".into());
    }
    Ok(())
}

#[cfg(test)]
fn capture(settings: &Value) -> Result<Value, String> {
    prepare(settings, None, false)
}

fn selected_shell(settings: &Value, _backend: &str) -> Result<ShellProgram, String> {
    let choice = settings
        .get("agent.windows.shell")
        .and_then(Value::as_str)
        .unwrap_or("auto");
    if cfg!(windows) && choice == "gitBash" {
        if let Some(path) = settings
            .get("agent.windows.gitBashPath")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Ok(ShellProgram {
                tool: "bash".into(),
                executable: PathBuf::from(path),
                dialect: "bash".into(),
            });
        }
        #[cfg(all(windows, feature = "windows-mxc"))]
        if _backend == "windows-mxc" {
            if let Some(root) = shell_environment::packaged_msys2().map_err(|e| e.to_string())? {
                return Ok(ShellProgram {
                    tool: "bash".into(),
                    executable: root.join("usr/bin/bash.exe"),
                    dialect: "bash".into(),
                });
            }
        }
    }
    let tool = if cfg!(windows) && choice != "gitBash" {
        "powershell"
    } else {
        "bash"
    };
    let selected = if cfg!(windows) && choice == "powershell7" {
        shell_environment::find_powershell7().map(|executable| ShellProgram {
            tool: tool.into(),
            executable,
            dialect: "powershell7".into(),
        })
    } else if cfg!(windows) && choice == "windowsPowerShell" {
        shell_environment::find_windows_powershell().map(|executable| ShellProgram {
            tool: tool.into(),
            executable,
            dialect: "windowsPowerShell".into(),
        })
    } else {
        shell_environment::discover(tool).ok()
    };
    Ok(selected.unwrap_or_else(|| ShellProgram {
        tool: tool.into(),
        executable: PathBuf::new(),
        dialect: choice.into(),
    }))
}

pub(crate) fn validate_settings(settings: &Value) -> Result<(), String> {
    // Older Hosts accepted non-string project maps. Keep settings readable for
    // repair, but reject the wrong type at publication and project selection.
    if settings
        .get("agent.projectEnvironments")
        .is_some_and(Value::is_string)
    {
        project_environments(settings)?;
    }
    if settings
        .get("agent.windows.sandbox")
        .is_some_and(|v| !matches!(v.as_str(), Some("windows-lpac" | "windows-mxc")))
    {
        return Err("Windows 工作区沙箱必须为 windows-lpac 或 windows-mxc。".into());
    }
    if settings.get("agent.windows.shell").is_some_and(|value| {
        !matches!(
            value.as_str(),
            Some("auto" | "powershell7" | "windowsPowerShell" | "gitBash")
        )
    }) {
        return Err(
            "agent.windows.shell must be auto, powershell7, windowsPowerShell, or gitBash.".into(),
        );
    }
    if settings
        .get("agent.windows.gitBashPath")
        .is_some_and(|value| value.as_str().is_none_or(|s| s.contains('\0')))
    {
        return Err("Git Bash path must be a valid string.".into());
    }
    if settings
        .get("agent.environmentRevision")
        .is_some_and(|value| value.as_u64().is_none())
    {
        return Err("Environment refresh version must be a non-negative integer.".into());
    }
    Ok(())
}

pub(crate) fn project_environment_setting(settings: &Value) -> Result<&str, &'static str> {
    match settings.get("agent.projectEnvironments") {
        // A null patch removes the setting.
        None | Some(Value::Null) => Ok("{}"),
        Some(Value::String(encoded)) => Ok(encoded),
        Some(_) => Err("agent.projectEnvironments must be a JSON-encoded string. Correct it in settings before running a project."),
    }
}

pub(crate) fn project_environments(settings: &Value) -> Result<Value, String> {
    let value: Value = serde_json::from_str(project_environment_setting(settings)?)
        .map_err(|error| format!("Invalid project execution settings: {error}"))?;
    let projects = value
        .as_object()
        .ok_or("Project execution settings must be an object")?;
    for target in projects.values() {
        let object = target
            .as_object()
            .ok_or("Project execution environment must be an object")?;
        match target["kind"].as_str() {
            Some("native")
                if object
                    .keys()
                    .all(|key| ["kind", "shell", "gitBashPath"].contains(&key.as_str()))
                    && target.get("shell").is_none_or(|value| {
                        matches!(
                            value.as_str(),
                            Some("auto" | "powershell7" | "windowsPowerShell" | "gitBash")
                        )
                    })
                    && target.get("gitBashPath").is_none_or(|value| {
                        value.as_str().is_some_and(|path| !path.contains('\0'))
                    }) => {}
            Some("wsl") if valid_wsl_target(target) => {}
            _ => {
                return Err(
                    "Choose native, or WSL with a distribution and Linux Kernel worker path."
                        .into(),
                )
            }
        }
    }
    Ok(value)
}

pub(crate) fn apply_project_environment(settings: &mut Value, target: &Value) {
    if target["kind"] == "native" {
        settings["_executionTarget"] = json!({"kind":"native"});
        if let Some(shell) = target.get("shell") {
            settings["agent.windows.shell"] = shell.clone();
        }
        if target["shell"] == "gitBash" {
            settings["agent.windows.gitBashPath"] = target
                .get("gitBashPath")
                .cloned()
                .unwrap_or_else(|| json!(""));
        }
    } else {
        settings["_executionTarget"] = target.clone();
    }
}

pub(crate) fn response_language_setting(settings: &Value) -> Result<&str, String> {
    match settings.get("agent.responseLanguage") {
        None => Ok("auto"),
        Some(Value::String(value)) if matches!(value.as_str(), "auto" | "zh-CN" | "en-US") => {
            Ok(value)
        }
        Some(_) => Err("agent.responseLanguage must be auto, zh-CN or en-US.".into()),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn system_locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .and_then(|value| posix_locale(&value))
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
fn posix_locale(value: &str) -> Option<String> {
    let language = value.split(['.', '@']).next()?.trim();
    if language.is_empty() || matches!(language, "C" | "POSIX") {
        None
    } else {
        Some(language.replace('_', "-"))
    }
}

#[cfg(target_os = "windows")]
fn system_locale() -> Option<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(locale_name: *mut u16, locale_name_size: i32) -> i32;
    }
    let mut buffer = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH, including the NUL.
    let length = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    (length > 1)
        .then(|| String::from_utf16(&buffer[..length as usize - 1]).ok())
        .flatten()
}

#[cfg(target_os = "macos")]
fn system_locale() -> Option<String> {
    use std::ffi::{c_char, c_void, CStr};
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut c_char,
            size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(value: *const c_void);
    }
    // Desktop launches may inherit C.UTF-8; use the user's macOS preference.
    unsafe {
        let languages = CFLocaleCopyPreferredLanguages();
        if languages.is_null() {
            return None;
        }
        let mut buffer = [0 as c_char; 256];
        let language = if CFArrayGetCount(languages) > 0 {
            let first = CFArrayGetValueAtIndex(languages, 0);
            if !first.is_null()
                && CFStringGetCString(
                    first,
                    buffer.as_mut_ptr(),
                    buffer.len() as isize,
                    0x08000100,
                ) != 0
            {
                CStr::from_ptr(buffer.as_ptr())
                    .to_str()
                    .ok()
                    .map(str::to_owned)
            } else {
                None
            }
        } else {
            None
        };
        CFRelease(languages);
        language
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_target_cannot_fall_back_to_native_or_change_during_restore() {
        let settings = json!({});
        let saved = capture(&settings).unwrap();
        for target in [
            json!({"kind":"future-vm"}),
            json!({"kind":"wsl","distribution":"Ubuntu","worker":""}),
            Value::Null,
        ] {
            let error = capture(&json!({"_executionTarget":target})).unwrap_err();
            assert!(error.contains("execution target"), "{error}");
            let mut invalid = saved.clone();
            invalid["executionTarget"] = target.clone();
            invalid["configuration"]["executionTarget"] = target;
            assert!(prepare(&settings, Some(&invalid), true).is_err());
        }
        let wsl = json!({"kind":"wsl","distribution":"Ubuntu","worker":"/opt/achbit/kernel"});
        let mut mismatched = saved.clone();
        mismatched["configuration"]["executionTarget"] = wsl.clone();
        assert!(prepare(&settings, Some(&mismatched), true).is_err());
        mismatched["executionTarget"] = wsl.clone();
        mismatched["executionTarget"]["distribution"] = json!("Another");
        assert!(prepare(&settings, Some(&mismatched), true).is_err());
        assert_eq!(
            prepare(&json!({"_executionTarget":wsl}), Some(&saved), true).unwrap(),
            saved
        );
    }

    #[test]
    fn project_shell_configuration_is_scoped_and_keeps_native_execution_target() {
        let settings =
            json!({"agent.windows.shell":"auto","agent.windows.gitBashPath":"global-bash"});
        let mut project = settings.clone();
        apply_project_environment(
            &mut project,
            &json!({"kind":"native","shell":"gitBash","gitBashPath":"project-bash"}),
        );
        assert_eq!(project["agent.windows.shell"], "gitBash");
        assert_eq!(project["agent.windows.gitBashPath"], "project-bash");
        assert_eq!(project["_executionTarget"], json!({"kind":"native"}));
        assert_eq!(settings["agent.windows.shell"], "auto");
        assert!(project_environments(
            &json!({"agent.projectEnvironments":r#"{"p":{"kind":"native","shell":"powershell7"}}"#})
        )
        .is_ok());
        assert!(project_environments(
            &json!({"agent.projectEnvironments":r#"{"p":{"kind":"native","shell":"unknown"}}"#})
        )
        .is_err());
    }

    #[cfg(windows)]
    #[test]
    fn store_shell_snapshot_refreshes_for_new_runs_but_not_during_restore() {
        let settings = json!({});
        let mut saved = capture(&settings).unwrap();
        saved["shell"] = json!({"tool":"powershell", "dialect":"powershell7",
            "executable":r"C:\Users\user\AppData\Local\Microsoft\WindowsApps\pwsh.exe"});
        let refreshed = prepare(&settings, Some(&saved), false).unwrap();
        assert_ne!(refreshed["shell"], saved["shell"]);
        assert_eq!(refreshed["configuration"], saved["configuration"]);
        assert_eq!(prepare(&settings, Some(&saved), true).unwrap(), saved);
    }

    #[test]
    fn locale_without_a_human_language_is_not_invented() {
        assert_eq!(posix_locale("C.UTF-8"), None);
        assert_eq!(posix_locale("POSIX"), None);
        assert_eq!(posix_locale("zh_CN.UTF-8"), Some("zh-CN".into()));
        assert_eq!(posix_locale("fr_FR@euro"), Some("fr-FR".into()));
    }

    #[test]
    fn response_preference_does_not_rewrite_observed_environment() {
        let automatic = capture(&json!({})).unwrap();
        assert_eq!(automatic["responseLanguage"], automatic["locale"]);
        assert_eq!(automatic["os"], std::env::consts::OS);
        let explicit = capture(&json!({"agent.responseLanguage": "zh-CN"})).unwrap();
        assert_eq!(explicit["responseLanguage"], "zh-CN");
        assert_eq!(explicit["locale"], automatic["locale"]);
        assert!(capture(&json!({"agent.responseLanguage": false})).is_err());
    }

    #[test]
    fn saved_environment_changes_only_at_an_explicit_run_boundary() {
        let mut saved = capture(&json!({})).unwrap();
        saved["developerCommands"] = json!(["previously-observed-command"]);
        let rechecked = prepare(&json!({}), Some(&saved), false).unwrap();
        assert_ne!(rechecked["developerCommands"], saved["developerCommands"]);
        assert_eq!(rechecked["configuration"], saved["configuration"]);
        for (name, path) in rechecked["commandPaths"].as_object().unwrap() {
            let directories = std::env::split_paths(std::ffi::OsStr::new(
                rechecked["executionPath"].as_str().unwrap(),
            ))
            .collect::<Vec<_>>();
            assert_eq!(
                Some(PathBuf::from(path.as_str().unwrap())),
                shell_environment::find_command_in(name, &directories)
            );
        }
        assert_eq!(
            prepare(&json!({}), Some(&rechecked), false).unwrap(),
            rechecked
        );
        let settings = json!({"agent.environmentRevision":1});
        let refreshed = prepare(&settings, Some(&saved), false).unwrap();
        assert_ne!(refreshed["developerCommands"], saved["developerCommands"]);
        assert_eq!(refreshed["configuration"]["revision"], 1);
        assert_eq!(prepare(&settings, Some(&saved), true).unwrap(), saved);
        let changed_language = prepare(
            &json!({"agent.responseLanguage":"en-US"}),
            Some(&saved),
            false,
        )
        .unwrap();
        assert_eq!(changed_language["responseLanguage"], "en-US");
    }

    #[test]
    fn project_environment_requires_an_explicit_distribution_and_worker() {
        assert!(project_environments(&json!({"agent.projectEnvironments":r#"{"p":{"kind":"wsl","distribution":"Ubuntu","worker":"/opt/achbit/kernel"}}"#})).is_ok());
        assert!(project_environments(
            &json!({"agent.projectEnvironments":r#"{"p":{"kind":"wsl","distribution":""}}"#})
        )
        .is_err());
    }
}
