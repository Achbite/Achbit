# Execution environments

Use the run's recorded target, shell and PATH, plus the project's build instructions. A successful built-in file read of the installed operations.md guide supplies `commandPaths` for executables found on that PATH. This is location discovery; actual command results establish runtime dependencies, sandbox access and service readiness. Command-not-found, access denial and an unreachable service are different failures. Host permission changes access, not the selected execution target or shell.

## Workspace Shell

| Need | Interface or rule |
| --- | --- |
| Read/edit project files | File tools and the current workspace/Plan scope |
| Test/build outputs | Plan `writablePaths` for specific output directories, not the project root. An empty list grants no project write directory to the workspace shell. |
| Optional temporary scripts and logs | Session scratch space retains files across calls. Each shell call has its own temporary directory. |
| Additional outside files | `requestFileAccess` with exact paths and a reason |
| Git tags in an ordinary bound repository on native Windows | Shell `requestFileAccess.gitMetadataWrite: ["refs/tags"]` with a reason and approval for this call only. LPAC supports directory entry access. MXC supports creating one lightweight tag. |
| Network in the sandbox | `requestNetworkPermission`; file scope stays unchanged |
| Host execution | `requestHostPermission`; obtain approval before executing |

In a conversation with **Full access**, the built-in `fs.read` can read a named regular file outside the workspace without another prompt. This authorizes that read only; it does not grant the parent directory or create a reusable file approval. Requests for broader file access and external writes still follow their existing approval rules.

Under delegated review, an approved read-only `requestFileAccess` scope can be reused within the current task and file environment. A file grant covers only that file; a directory grant covers its descendants, not siblings or ancestors. Later calls may omit the request or repeat the covered paths without another file approval. Revocation, relevant permission changes and task completion end the grant. Writes, network and Host execution retain their separate gates.

Project files remain read-only to workspace Shell even when file-tool edits are allowed. The session has private scratch space separate from the project. Tools can return their results directly or keep intermediate files there. Shell execution follows the active permission policy. Writable ancestors of protected subtrees such as `.git` are rejected: request narrower output directories.

Workspace Shell HOME is session-managed; it is not the application configuration root. After the built-in file reader reads operations.md from the installed Product guides directory, `Achbit product resources` supplies `achbitCli` and `hostDataDirectory` with the originating message or successful activation/read result when permitted. Use `achbitCli --host-data-dir hostDataDirectory instance`, then the required management command. Submit the Shell call with `requestHostPermission` and a specific reason, including read-only commands such as `plugins status`; the current permission policy handles authorization. These Host paths do not grant workspace-sandbox access. The CLI is unavailable in sessions that disable Host execution.

Workspace Shell is offline by default, including loopback access. Network grants can be per call, task or conversation as offered by the decision. Explicit command deny/ask rules still apply. Host execution uses real host-user permissions, including network and writes outside the sandbox; a working directory is not isolation. With Plan approval enabled or an active Plan, each Host call requires separate approval. An approval or a failed command does not authorize an automatic broader retry.

On macOS, discovered commands contribute read-only access to their executable symlink chain. An entry inside an installed Node package also contributes that package's directory for sibling modules. This does not grant the enclosing `node_modules`, user home, writes or network. Other runtime dependencies retain the normal explicit file-access path. Normal runs and direct Debug tools use the same resolver.

Native workspace Shell uses macOS `sandbox-exec`, Linux Bubblewrap or Windows LPAC by default. Windows also offers experimental MXC. Select an independent execution target explicitly. For example, a configured WSL2 project runs through its Linux worker and Bubblewrap, which requires supported namespaces. WSL1 lacks this support. A native workspace limits local operations but does not provide a separate virtual machine. A controlled operation such as Debug Git fetch has its own policy and grants no additional Shell access.

An unknown execution target, inconsistent saved target or unavailable selected backend never authorizes a switch to another backend, target or Host. Resumed runs retain their recorded target. Changing project settings applies to new runs. Host and independent file tools retain their own permission checks.

On macOS the environment check runs the selected shell with the production profile builder in a disposable project. It must read an allowed file, write an authorized output, fail to change a read-only file and fail to open a readable file outside the project. The Host verifies the samples and the current check's output after exit. Within a process, the environment revision, shell, PATH and file identities of both the shell and system launcher determine whether the result can be reused. If isolation cannot be confirmed, the workspace command does not launch. A report of `sandbox_apply: Operation not permitted` during this check can warrant checking restrictions on the parent process. Refresh the environment after resolving the cause.

Windows LPAC checks the actual token and required grants while each process is still suspended. A cached startup warning does not replace that call's result.

Native macOS and Windows workspace Shell records may carry `output.details.sandbox` (v1). `phase` and `operation` report the observed boundary; `networkGranted` describes the admission, not a connection. Starting a wrapper or resuming a Windows interpreter does not prove the first user instruction ran: `commandStarted` can be `unknown` even when an exit code is known. `processReaped`, `outputArchived` and `tempCleanup` describe only those resources, never rollback of files or revocation of persistent ACLs. Old records without these facts are not reclassified. Script errors, policy errors and unavailable backends remain distinct; stderr alone cannot identify the enforcing rule.

The native macOS workspace Shell can run read-only Git commands such as `git branch --show-current` and `git rev-parse --show-toplevel`. It does not offer the Windows one-call tag-directory grant: `.git` remains protected. A network grant does not change this file policy.

On macOS, `macos_git_tag_lock_reported` means that a standalone `git update-ref` reported a permission error creating the requested tag's lock file in the selected repository. The original exit code and stderr are retained. This describes what Git reported, not which rule caused it or whether approval was denied. It does not indicate a failure to resolve the working directory. If the tag is actually needed, the user can create it outside Achbit, or a separate Host execution can be requested if the session policy permits it. This diagnostic neither authorizes nor retries the command.

## Native Windows

Settings → Tool permissions → Execution environment selects PowerShell 7, Windows PowerShell or Git Bash. Automatic prefers PowerShell 7, then Windows PowerShell 5.1. An explicit choice does not silently fall back. `System32/bash.exe` is WSL, not Git Bash.

In an **offline native Windows workspace** the packaged Kernel puts `libexec/workspace-git/bin` first for that process only. `Get-Command git.exe` identifies the executable and `git --version` distinguishes the `.achbit.4` build. It provides local Git commands. Git Bash and network transports use separately installed tools. The workspace has an isolated `HOME` without the user's Git configuration, SSH keys or credential store. Network-authorized workspace calls and explicitly approved Host calls retain their prepared PATH. If a package component is missing or redirected, repair the installation. No failure automatically moves work to another scope.

In automatic mode, the selector shows the detected shell name. After installing a shell, select **Refresh environment** to detect it.

Both normal and Debug Windows builds offer a Windows workspace sandbox selector under Permissions. LPAC is the default. MXC applies to new native runs. An unavailable backend fails the call without switching backends. Existing runs keep the original backend on restore. A Host pinned by the Debug environment variable hides the selector. For an experimental Debug package with the [private MSYS2 runtime](https://github.com/Achbite/Achbit/blob/main/third-party/windows-git/experiments/README.md), choose MXC and Git Bash and leave the Bash path empty. A custom path takes precedence. Installed Git Bash can fail during MSYS startup. WSL projects use their own Linux environment.

On [affected Windows builds](https://github.com/microsoft/mxc/issues/1467), a program calling `SetCurrentDirectoryW` in a read-only workspace can receive error 5. Use PowerShell 7 `Set-Location -LiteralPath` or the private Bash `cd` before launching a new program. The native child starts in the selected directory. Neither method changes the system policy for an already running program.

In a native MXC PowerShell 7 command you can also start one executable in a workspace subdirectory and keep the shell at its original location. Use an absolute executable path and pass each argument separately.

```powershell
Invoke-AchbitNative -WorkingDirectory 'src' -FilePath (Get-Command tool.exe).Source -ArgumentList @('check', 'file with spaces.txt')
exit $LASTEXITCODE
```

The directory is relative to the original working directory or an absolute path beneath it. Parent traversal and junctions are rejected. The child inherits the same sandbox and console. If the tool changes directories again internally, it may still encounter [error 5](https://github.com/microsoft/mxc/issues/1823). This includes Git searching upward for its worktree. For Git, start from the repository root and use the supported `-C` forms below.

In an ordinary worktree, packaged Git can use a verified subdirectory prefix for `git -C path rev-parse --show-prefix`, `ls-files`, `status`, [simple repository diffs and local config reads](https://github.com/Achbite/Achbit/blob/main/third-party/windows-git/README.md) from the workspace root. Private Bash also handles these offline commands after `cd`. Use the real worktree root for other operations. This compatibility path excludes redirected or nested repositories, reparse points and aliases.

MXC Debug accepts one-call terminal input through ConPTY. Output and error text share one terminal stream. An explicitly configured [local Debug proxy](https://github.com/Achbite/Achbit/blob/main/docs/development.md) applies only to approved MXC network calls. An unavailable proxy does not trigger a direct retry.

For a new lightweight tag, request only `gitMetadataWrite: ["refs/tags"]` with a reason on an offline, non-terminal workspace read call. Use exactly `git tag NAME COMMIT` or `git update-ref refs/tags/NAME COMMIT 0000000000000000000000000000000000000000`. Use a full 40-digit hexadecimal commit ID and a single ASCII name of up to 128 characters starting with a letter or digit. Letters, digits, periods, underscores and hyphens are allowed subject to Git and Windows filename rules. MXC presents the exact tag and lock paths for a single decision. The kernel validates the object offline and creates only that ref. Existing loose or packed tags, lock conflicts, missing objects, expressions and additional permissions stop the operation. This limited transaction does not support hooks, reflogs, signing or shared Git directories.

Use the recorded shell dialect. PowerShell 5.1 has no `&&` / `||`; after a native command, capture `$LASTEXITCODE` and explicitly return it. Achbit runs PowerShell scripts as temporary UTF-8 files without changing machine execution policy.

The recorded `workspaceSandbox` status checks basic startup of the selected Windows shell inside LPAC. Changing the selected shell or refreshing the environment repeats the check. **Check Windows support** also checks the platform's LPAC launch support. Neither check establishes that every child tool or service is compatible. For `*_workspace_sandbox_unavailable`, inspect `workspaceSandbox.reason` and the command's actual error.

On LPAC a workspace Shell may request the **existing** `.git/refs/tags` directory of its selected ordinary repository. The user reviews the exact command and tag directory for this call. Entry access applies to the entire tag directory. Other refs, objects, config, hooks, root lock files (`index.lock`, `FETCH_HEAD`) and redirected/shared metadata are not included. Network requires its own decision. This does not establish that the installed Git can resolve its current directory, or that fetch/commit/push work.

`windows_git_cwd_reported` preserves the process's failure to resolve its working directory on the two native read probes and on a standalone `git update-ref refs/tags/<literal-name> <full-object-id>`. This reports Git's exact error, not an ACL decision. A matching access-denied error while creating that literal tag's lock is reported separately as `windows_git_tag_lock_reported`; it is not evidence of a particular ACL rule. Scripts, pipelines, truncated results, lock contention, and a bare exit 128 are not classified from that alone. The original stderr and native exit code are retained. `windows_msys_init_reported` preserves the distinct MSYS startup report. Neither proves a denied metadata write. The startup probe requires a marker emitted by the selected interpreter, not merely a zero launcher exit.

Git for Windows resolves its directory handle to a normalized DOS path and can then request the long path. On the Windows installation reported in #142 the directory opened successfully and both path queries returned access denied. The long-path query can require access to parent directories. Check native compatibility in the same offline workspace with the two independent reads `git branch --show-current` and `git rev-parse --show-toplevel`, recording the actual branch, root and exit code for each. The controller-only Debug fetch has a separate acceptance test. [Git for Windows directory lookup](https://github.com/git-for-windows/git/blob/83482f6816194cd897e71ccb8e4885f7e8b2ea2c/compat/mingw.c#L1988-L2026) · [Windows long-path requirements](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getlongpathnamew) · [Windows observations](https://github.com/Achbite/Achbit/issues/142#issuecomment-7343384647)

Some native tools require Windows object namespaces that LPAC does not expose. Stock Git Bash/MSYS can fail before executing a script with `NtCreateDirectoryObject` access denied. Native Git can fail resolving its current directory even when that directory is readable. Granting more project files does not resolve these namespace failures. Use an explicitly configured WSL project for Linux Bash/toolchains when needed; the application does not change targets or retry on the Host automatically. An installed Docker command likewise does not prove daemon access.

## Explicit WSL projects

Project → Manage workspace → Runtime shell: select WSL, the distribution, and its installed Linux `achbit-kernel` executable, for example `/opt/achbit/achbit-kernel`. The distribution, compatible Linux worker and files must already exist; a Windows `.exe` is not a Linux worker.

Filesystem tools and Bash use that distribution. Windows paths are translated; WSL UNC paths must belong to it. Conversation and permissions remain with the original Host. Missing workers or paths are errors, not permission to install WSL, move files or use native execution instead.

Offline workspace shells omit the HTTP, HTTPS, ALL and NO proxy variables in both cases. With network approval, a Windows Host can pass proxy names to WSL Bash through per-process [WSLENV mappings](https://learn.microsoft.com/en-us/windows/wsl/filesystems#share-environment-variables-between-windows-and-wsl-with-wslenv). Existing mappings take precedence. Automatic forwarding accepts HTTP(S) and SOCKS endpoints without embedded credentials, paths, queries or fragments. `NO_PROXY` carries the bypass list. Distribution settings and explicit user mappings also apply. Network approval is independent of file access.

In [WSL mirrored mode](https://learn.microsoft.com/en-us/windows/wsl/networking#mirrored-mode-networking), a Windows proxy and WSL service can communicate over IPv4 loopback. In NAT mode, supply an endpoint reachable from the distribution. Achbit does not rewrite loopback to a gateway, open firewall ports or create a system-wide relay. Native MXC has a separate loopback policy. A Windows proxy variable alone does not grant a connection to a Host listener.

## Docker test environments

Use the Containers plugin's discovered schemas for container operations. Inspect the project's existing development container and mount before building. Access grants bind the resolved Docker context/container identity, not just a reusable name.

Temporary test containers mount the project read-only at `/project` and session output at `/work`; copy to `/work` when a build writes into its source tree. Select the required network or `none`. Creation approval includes eventual cleanup of that owned container, not unrelated containers.

Existing containers retain their actual mounts and permissions. The plugin does not start Docker; PATH discovery, socket access and service readiness must be distinguished. Arbitrary Docker commands through Host Shell retain Host approval requirements.

## SSH remote Hosts

In the GUI connection dialog, select POSIX for macOS/Linux or Windows (OpenSSH) for a Windows login shell. Supply the remote `achbit-cli` path and optional user-data root. Local and remote OS may differ.

```sh
achbit-cli ssh configure --host user@host --remote-shell windows --remote-cli 'C:\Program Files\Achbit\achbit-cli.exe' --output windows-host.json
achbit-cli ssh connect --profile windows-host.json
```

The quoting above fits PowerShell/POSIX shells. Profiles use `remoteShell: posix|windows`. Passwords and key passphrases belong in the existing authentication prompts, not logs.

When the remote Host restarts while SSH stays connected, the GUI discovers the replacement in the same user-data directory and restores the open conversation. The window renews its subscriptions in place, keeping message edits, failed submissions and their attachments available. The bridge waits for a stopped Host to start again and does not resend messages. Credentials kept only in memory require a new login after a Host restart.

If an established SSH tunnel closes, leave the window open. The GUI tries immediately, then waits 5, 5, 10 and 10 seconds between attempts. Connection timeouts can extend the total wait. After verifying the new tunnel, the GUI restores the selected conversation and unsent draft without sending it. Remote tasks continue independently. If all five attempts fail or SSH needs your confirmation, choose **Reconnect manually** in that window. If the SSH alias now selects another user, host or port, open a new SSH connection for that destination. Closing the window stops automatic recovery.

## Bindings and update timing

Choose **Manage workspaces** in the project menu to set the project's source folders. The first configured folder is the default working directory (`primary`) for relative file paths and shell commands. A new conversation without source folders starts in its session directory. A file or directory attached to a message supplements the conversation without changing the default. Use the supplied absolute attachment path directly. Keep the listed workspace and path together for relative references, including private snapshots. Plans use a bound directory’s workspace and a relative target to identify the proposed write scope. An external file can include a `planWorkspace` selector for requesting approval to add its parent. Reading the file needs only its path. Cancelling this request leaves the original scope intact. The next relative call without a handle uses `primary` again.

A consumed directory attachment or explicit directory addition becomes addressable; attaching a file does not bind its parent. Neither action grants write permission. Only configured source folders and their ancestors supply automatic project instructions (`AGENTS.md` or `Agents.md`), not the contents of attachments. Editing the project’s source folders changes the project bindings for subsequent requests; already-issued calls keep their captured addresses, and project instructions are read again at the next run.

New runs capture runtime settings. On macOS the Host prepares PATH from the login shell at initialization or explicit environment refresh, not on every tool call. Do not change settings or reinstall tools merely because the current prepared PATH lacks a command.

## Shell diagnostics and output

Command-not-found describes the prepared PATH, not all installed software. Denied filesystem access and an unreachable socket do not prove a service is stopped. Check the actual error and required scope. Keep files needed by later calls in workspace paths; per-call temporary resources are cleaned.

Use PowerShell syntax on Windows; Windows PowerShell 5.1 lacks && and ||. Preserve $LASTEXITCODE for native commands and pipeline failures in Bash. The shell output tail is bounded to 2000 lines or 50 KiB. The model receives command output and its exit code. Timeouts, truncation and recoverable log paths are reported when applicable. Log paths accompany clipped output or a failed command whose archived streams contain additional bytes. The Kernel retains the full record. A terminal supplies bounded stdin once to a temporary PTY and must terminate; omitted terminal closes stdin.

For long commands, dependency waits, one-time review and cancellation, read [managed processes](managed-processes.md).

## Windows troubleshooting

Use the recorded target, shell dialect and original error before changing anything.

| Symptom | Next check |
| --- | --- |
| Command not found | Prepared PATH and selected shell; this is not an inventory of installed software |
| PowerShell syntax failure | PowerShell 5.1 has no `&&` / `||`; use valid syntax and preserve native `$LASTEXITCODE` |
| `powershell_unavailable` | Selected executable/path; choose or install a shell only with authorization |
| Docker connection failure | Socket/access and actual daemon error; changing shells does not start Docker |
| `*_workspace_sandbox_unavailable` | `workspaceSandbox.reason`; Settings → Tool permissions → Execution environment → Check Windows support |
| Linux/WSL sandbox failure | Bubblewrap and namespace support; WSL1 is not supported |
| Missing GUI output | Read the matching tool result before concluding nothing executed |

Automatic native selection prefers PowerShell 7, then Windows PowerShell. Explicit choices do not fall back. Git Bash is opt-in; `System32/bash.exe` is a WSL launcher. For a project requiring Linux, select an explicit WSL distribution and installed Linux Kernel rather than translating commands by guesswork.

New runs capture configuration; explicit environment refresh updates Host paths. Do not reinstall the product, edit Session databases, relax permissions or switch to Host execution as a generic remedy. See `execution-environments.md` in `productDocsPath` for configuration.
