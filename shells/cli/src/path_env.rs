//! Offline, opt-in registration. No Host, administrator privileges or global runtime variables.
use std::{env, path::Path};
#[cfg(unix)]
const USAGE: &str = "achbit path status|install|remove [--shell bash|zsh|fish|sh]";
#[cfg(windows)]
const USAGE: &str = "achbit path status|install|remove";

fn field(label: &str, value: impl ToString) {
    println!("{}", crate::language().format(label, &[value.to_string()]));
}

pub fn run(args: &[String]) -> Result<(), String> {
    if matches!(
        args.first().map(String::as_str),
        Some("--help" | "-h" | "help")
    ) {
        println!("{USAGE}");
        return Ok(());
    }
    let action = args.first().map(String::as_str).unwrap_or("status");
    if !matches!(action, "status" | "install" | "remove") {
        return Err(USAGE.into());
    }
    let shell = match args {
        [] | [_] => None,
        [_, flag, value] if flag == "--shell" => Some(value.as_str()),
        _ => return Err(USAGE.into()),
    };
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    platform(action, shell, &exe)
}
#[cfg(windows)]
fn platform(action: &str, shell: Option<&str>, exe: &Path) -> Result<(), String> {
    if shell.is_some() {
        return Err(USAGE.into());
    }
    use std::process::Command;
    let root = exe.parent().ok_or("program_root_missing")?;
    let libexec = root.join("libexec");
    let bin = libexec.join("commands");
    field("terminal.pathDirectory", bin.display());
    let script = libexec.join("windows-register-path.ps1");
    if !script.is_file() || !bin.join("achbit.cmd").is_file() {
        return Err("Use the normal Windows installer or run the command from the extracted normal package.".into());
    }
    let ps = std::path::PathBuf::from(env::var_os("SystemRoot").ok_or("SystemRoot missing")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut command = Command::new(ps);
    // Invoke the bundled helper like Setup. The execution policy applies to this process only.
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .arg(action);
    if action == "status" {
        let out = command
            .stderr(std::process::Stdio::inherit())
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("User PATH status: {}", out.status));
        }
        let [user, current]: [bool; 2] =
            serde_json::from_slice(&out.stdout).map_err(|e| format!("User PATH status: {e}"))?;
        field("terminal.pathUser", user);
        field("terminal.pathCurrent", current);
    } else {
        let status = command.status().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("User PATH registration: {status}"));
        }
        println!("{}", crate::language().text("terminal.pathRestart"));
    }
    Ok(())
}
#[cfg(unix)]
fn platform(action: &str, shell: Option<&str>, exe: &Path) -> Result<(), String> {
    use std::path::PathBuf;
    let home = PathBuf::from(env::var_os("HOME").ok_or("HOME missing")?);
    let login = env::var("SHELL").unwrap_or_default();
    let shell = shell
        .or_else(|| Path::new(&login).file_name().and_then(|v| v.to_str()))
        .unwrap_or("sh");
    let profile = match shell {
        "zsh" => env::var_os("ZDOTDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.clone())
            .join(".zshrc"),
        "bash" if cfg!(target_os = "macos") => home.join(".bash_profile"),
        "bash" => home.join(".bashrc"),
        "sh" => home.join(".profile"),
        "fish" => env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("fish/conf.d/achbit-command-path.fish"),
        _ => return Err(format!("{USAGE}: unsupported shell {shell}")),
    };
    let bin = home.join(".local/share/achbit/commands");
    field("terminal.pathDirectory", bin.display());
    field("terminal.pathProfile", profile.display());
    let registered = unix::registration(action, shell, &profile, &bin, exe)?;
    field("terminal.pathRegistered", registered);
    field(
        "terminal.pathCurrent",
        env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|p| p == bin),
    );
    if action != "status" {
        println!("{}", crate::language().text("terminal.pathRestart"));
    }
    Ok(())
}
#[cfg(unix)]
mod unix {
    use std::{
        env, fs,
        io::{self, Write},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        path::Path,
    };
    const MARK: &str = "# Achbit user command PATH";
    const SIG: &str = "#!/bin/sh\n# Achbit managed command v1\n";
    fn quote(p: &Path) -> io::Result<String> {
        let s = p
            .to_str()
            .filter(|s| !s.contains(['\n', '\r']))
            .ok_or_else(|| io::Error::other("unsupported launcher path"))?;
        Ok(format!("'{}'", s.replace('\'', "'\\''")))
    }
    fn files(exe: &Path) -> io::Result<Vec<(&'static str, String)>> {
        let dir = exe
            .parent()
            .ok_or_else(|| io::Error::other("program_root_missing"))?;
        let resources = if cfg!(target_os = "macos") && dir.ends_with("Contents/MacOS") {
            dir.parent().unwrap().join("Resources")
        } else {
            dir.into()
        };
        if let Ok(s) = fs::read(resources.join("BUILDINFO.json")) {
            let info: serde_json::Value = serde_json::from_slice(&s)?;
            if info["debugControl"] == true || info["buildKind"] == "debug" {
                return Err(io::Error::other(
                    "Debug packages do not register production commands",
                ));
            }
        }
        // The minimal Linux archive runs achbit-cli.bin through its achbit-cli
        // launcher. A missing TUI in a full package is still an installation error.
        let minimal = cfg!(target_os = "linux") && exe.ends_with("achbit-cli.bin");
        let appimage = env::var_os("APPIMAGE")
            .filter(|_| cfg!(target_os = "linux") && !minimal)
            .map(fs::canonicalize)
            .transpose()?;
        let mut out = vec![];
        for (name, tui) in [
            ("achbit", false),
            ("achbit-cli", false),
            ("achbit-tui", true),
        ] {
            if minimal && tui {
                continue;
            }
            let target = if let Some(image) = &appimage {
                format!("{} {}", quote(image)?, if tui { "--tui" } else { "--cli" })
            } else if tui && cfg!(target_os = "macos") && dir.ends_with("Contents/MacOS") {
                format!(
                    "{} {}",
                    quote(&resources.join("node/bin/node").canonicalize()?)?,
                    quote(&resources.join("tui/window.mjs").canonicalize()?)?
                )
            } else {
                quote(
                    &dir.join(if tui { "achbit-tui" } else { "achbit-cli" })
                        .canonicalize()?,
                )?
            };
            out.push((name, format!("{SIG}exec {target} \"$@\"\n")))
        }
        Ok(out)
    }
    fn existing(p: &Path) -> io::Result<Option<String>> {
        match fs::symlink_metadata(p) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
            Ok(m) if !m.is_file() => Err(io::Error::other(format!(
                "Refusing a symlink or non-file: {}",
                p.display()
            ))),
            Ok(_) => fs::read_to_string(p).map(Some),
        }
    }
    fn atomic(p: &Path, text: &str, mode: u32) -> io::Result<()> {
        let parent = p
            .parent()
            .ok_or_else(|| io::Error::other("parent missing"))?;
        fs::create_dir_all(parent)?;
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
        let tmp = parent.join(format!(".achbit-path-{:016x}", u64::from_ne_bytes(random)));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let r = (|| {
            f.write_all(text.as_bytes())?;
            f.set_permissions(fs::Permissions::from_mode(mode))?;
            f.sync_all()?;
            fs::rename(&tmp, p)
        })();
        if r.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        r
    }
    pub(super) fn registration(
        action: &str,
        shell: &str,
        profile: &Path,
        bin: &Path,
        exe: &Path,
    ) -> Result<bool, String> {
        let r = (|| -> io::Result<bool> {
            let line = if shell == "fish" {
                format!("if not contains -- \"$HOME/.local/share/achbit/commands\" $PATH; set -gx PATH \"$HOME/.local/share/achbit/commands\" $PATH; end {MARK}")
            } else {
                format!("case \":$PATH:\" in *\":$HOME/.local/share/achbit/commands:\"*) ;; *) export PATH=\"$HOME/.local/share/achbit/commands:$PATH\" ;; esac {MARK}")
            };
            let old = existing(profile)?.unwrap_or_default();
            if old.lines().any(|s| s.contains(MARK) && s != line) {
                return Err(io::Error::other(
                    "PATH entry was modified; leaving it untouched",
                ));
            }
            let has = old.lines().any(|s| s == line);
            if action == "status" {
                return Ok(has);
            }
            let install = action == "install";
            if install {
                let wrappers = files(exe)?;
                for (name, body) in &wrappers {
                    let p = bin.join(name);
                    if existing(&p)?.is_some_and(|s| s != *body) {
                        return Err(io::Error::other(format!(
                            "Existing command has another owner or target: {}",
                            p.display()
                        )));
                    }
                }
                for (name, body) in wrappers {
                    let p = bin.join(name);
                    if existing(&p)?.is_none() {
                        atomic(&p, &body, 0o755)?
                    }
                }
            }
            if has != install {
                let next = if install {
                    format!(
                        "{old}{}{line}\n",
                        if old.is_empty() || old.ends_with('\n') {
                            ""
                        } else {
                            "\n"
                        }
                    )
                } else {
                    old.split_inclusive('\n')
                        .filter(|s| s.trim_end_matches(['\r', '\n']) != line)
                        .collect()
                };
                let mode = fs::metadata(profile).map_or(0o600, |m| m.permissions().mode());
                atomic(profile, &next, mode)?
            }
            // Commands may be shared by other login shells. Remove only this shell's PATH registration.
            Ok(install)
        })();
        r.map_err(|e| format!("{}: {e}", profile.display()))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn minimal_package_registers_only_cli_launchers() {
        let root = env::temp_dir().join(format!("achbit path {:016x}", getrandom::u64().unwrap()));
        fs::create_dir(&root).unwrap();
        let profile = root.join(".bashrc");
        let bin = root.join("commands");
        let launcher = root.join("achbit-cli");
        let exe = root.join("achbit-cli.bin");
        fs::write(&launcher, "").unwrap();
        fs::write(&exe, "").unwrap();
        fs::write(&profile, "export PRIOR=1\n").unwrap();
        let register = |action| registration(action, "bash", &profile, &bin, &exe);
        assert!(register("install").unwrap());
        let installed = fs::read(&profile).unwrap();
        assert!(register("install").unwrap());
        assert_eq!(fs::read(&profile).unwrap(), installed);
        let expected = format!(
            "{SIG}exec {} \"$@\"\n",
            quote(&launcher.canonicalize().unwrap()).unwrap()
        );
        for name in ["achbit", "achbit-cli"] {
            assert_eq!(fs::read_to_string(bin.join(name)).unwrap(), expected);
        }
        assert!(!bin.join("achbit-tui").exists());
        assert!(!register("remove").unwrap());
        assert_eq!(fs::read_to_string(profile).unwrap(), "export PRIOR=1\n");
        fs::remove_dir_all(root).unwrap();
    }
}
