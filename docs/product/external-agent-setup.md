# Set up an external Agent for Achbit

When a user says “帮我配置 Codex CLI”, “帮我接入这个本地 Agent 仓库” or “set up an external agent”, follow the steps below on the Host that runs the executor. A new installation lists Achbit as its bundled executor. External recommendations help choose a setup path. The program comes from the user's installation, their source checkout or the publisher.

## Choose the source and destination

1. Identify the target Host and operating system. Inspect existing registrations in **Settings → Agent management** and look for the requested CLI on that Host using `command -v` or PowerShell `Get-Command`. Reuse a suitable installation at its resolved path. A program inside WSL, a container or an SSH client machine requires a compatible execution environment on the target Host.
2. If the user supplies a repository folder, use that checkout. Inspect its README, build manifest, lockfile, current revision and local changes. Reuse a suitable build or follow the build instructions for that revision. Preserve the user's changes and branch. If the folder contains several CLIs, resolve which output matches the requested Agent.
3. Use the user's chosen destination. If an installation is needed and no location was specified, propose a persistent user-owned folder and ask before downloading or building. For example, ask “建议把 Pi 安装在 `~/Developer/agents/pi`，以后这个目录可以单独更新。用这里，还是你有指定目录？” On Windows, suggest a path such as `%LOCALAPPDATA%\Programs\ExternalAgents\pi`. Keep executables and supporting files together, outside the Achbit application bundle, disposable session directories and account credential directories. If a vendor installer chooses its own location, tell the user the actual destination before proceeding.
4. When the user requests GitHub source, use the upstream links below or the repository they specify. Resolve the release tag or commit and read its build instructions before running them. For a publisher-distributed CLI, identify the installer and ask whether the official distribution meets a source-build request. Check the OS and architecture against the release. Verify publisher checksums/signatures when provided.
5. Use the available file and Shell tools to carry out the agreed installation. For the running Host's Shell and access rules, read [product operations](operations.md) with the built-in file reader and consult [execution environments](execution-environments.md). Request the permissions needed for that source and destination. A valid build leaves a stable executable, with its runtime dependencies installed. Resolve its absolute path and run the vendor's local version or help command.

For example, if the user asks to build DeepSeek Harness in an empty folder they have chosen, clone `https://github.com/deepseek-ai/deepseek-harness.git` into that folder at the selected release tag. In that checkout the upstream README uses `pnpm install` and `pnpm run build`. Inspect the built CLI package's `bin` entry, resolve the launcher and run its help from a different working directory. Register the launcher path. When the user supplies an existing checkout, begin with its README and revision at the same build step. [DeepSeek build instructions](https://github.com/deepseek-ai/deepseek-harness#run-from-source)

## Choose a registration

| Agent | Where to get the program | How to connect it |
| --- | --- | --- |
| Codex CLI | Build the Rust workspace from the requested revision or use an official release for the target Host. [OpenAI repository and build guide](https://github.com/openai/codex/blob/main/docs/install.md) | Select **Codex CLI** and the `codex` executable. Achbit speaks the Codex app-server protocol. |
| DeepSeek Harness | The official repository provides a pnpm install/build workflow and publishes `@deepseek-ai/dsh`. Locate the installed or built `dsh` entry that works outside the checkout's working directory. [DeepSeek upstream](https://github.com/deepseek-ai/deepseek-harness) | Select **DeepSeek Harness**. The member driver uses its ACP profile. The web profile handles official browser sign-in. |
| Pi | Build the coding-agent package using the repository's development instructions or install its official CLI. [Pi source](https://github.com/earendil-works/pi) · [Pi installation](https://pi.dev/) | Select **Pi CLI** and the `pi` executable. Achbit speaks Pi RPC. |
| Claude Code | Install Anthropic's official distribution for the target OS. [Claude Code setup](https://code.claude.com/docs/en/setup) | Consult its [programmatic CLI](https://code.claude.com/docs/en/headless). Check the installed version's input, output and sign-in behavior before choosing a one-shot adapter. |
| Antigravity | Install Google's official `agy` CLI for the target OS. [Antigravity CLI setup](https://antigravity.google/docs/cli/tutorial) | Consult Google's [headless interface](https://antigravity.google/docs/cli/headless). Keep credentials inside the vendor's client. Use only documented interfaces permitted for the account. |
| Hermes | Use the upstream checkout and its documented environment or official installer. [Hermes source](https://github.com/NousResearch/hermes-agent) · [Installation](https://hermes-agent.nousresearch.com/docs/getting-started/installation) | Consult the [Hermes CLI reference](https://hermes-agent.nousresearch.com/docs/reference/cli-commands) and confirm the installed command's stdin and quiet output behavior before choosing a one-shot adapter. |

Codex, DeepSeek Harness and Pi have dedicated Achbit drivers. For the other recommendations or a user-supplied repository, use **Custom** only with a compatible local program or adapter. The one-shot contract is one task as UTF-8 text on stdin, EOF, a nonempty UTF-8 answer on stdout, and a successful exit. Keep diagnostics on stderr and supply fixed arguments separately. An interactive TUI, an ACP server or a JSON event stream needs an adapter unless the CLI also provides the required plain-text mode. If there is no compatible entry, report what was installed and which interface is still needed. Keep the executable unregistered until a working entry is identified.

## Register from a conversation

Use the installed `achbit-cli` on the Host when the user's task and the current session permit Host administration. First read the installed [operations guide](operations.md) with the built-in file reader. The returned **Achbit product resources** gives `achbitCli` and `hostDataDirectory` for this run when available. Submit Host Shell calls with `requestHostPermission` and a reason that identifies the operation and instance. Use the two returned paths, including `--host-data-dir` on every call. A sandbox's HOME or an unrelated CLI on PATH can point to a different instance.

1. Run `executors list` and check the ID, driver kind, name and executable path of existing registrations. Reuse a matching installation. A matching display name alone can refer to a different installation. For a new registration, choose an unused stable ID and keep it for registration, retries and verification.
2. Run `executors register --input FILE` with a UTF-8 JSON object, or `executors register --input -` with the same JSON on stdin. Use `expectedRevision: 0` for creation. New external registrations in the GUI and operator CLI default to disabled when `enabled` is omitted. The example sets `enabled: false` explicitly. For an authorized update of the same ID, take its exact nonzero revision from the latest list or registration receipt. Send only the fields the user wants to change. The CLI preserves omitted configuration and the Host atomically checks the revision. For example, to enable the verified Pi registration at revision 1, send `{"expectedRevision":1,"entity":{"id":"pi-workstation","enabled":true}}` and verify the saved revision. A list summary can omit arguments or account details. If saving conflicts or the reply is interrupted, list again. If the intended values are already present, continue from that record. If another edit changed the target, resolve that change before writing again.
3. Read back the saved registration and run `executors verify ID` for that ID. Record its current revision and probe result, or the actual error. Registration, verification, sign-in and a successful member dispatch have separate outcomes.

For example, this is a new Pi registration after locating its launcher. Replace the ID and absolute path with the values established on the actual Host. For a Windows launcher in a JSON file, use forward slashes or JSON-escaped backslashes. For a custom program, set `kind` to `custom`, include `"transport": "oneshot-stdio"`, supply the adapter's absolute executable path and encode fixed arguments as an `args` array. Keep credential material in the vendor profile.

```json
{
  "expectedRevision": 0,
  "entity": {
    "id": "pi-workstation",
    "name": "Pi CLI",
    "kind": "pi",
    "executable": "/absolute/path/to/pi",
    "enabled": false,
    "networkAccess": false
  }
}
```

Run each command after inspecting the previous result. In Bash, set `cli` and `dataDir` to the returned Host paths and `requestFile` to the prepared file's absolute path. This example passes its bytes as stdin.

```bash
"$cli" --host-data-dir "$dataDir" executors list
"$cli" --host-data-dir "$dataDir" executors register --input - < "$requestFile"
"$cli" --host-data-dir "$dataDir" executors list
"$cli" --host-data-dir "$dataDir" executors verify pi-workstation
```

In PowerShell, use the call operator with the same three variables and pass the UTF-8 JSON file directly. Use JSON encoded as UTF-8 without a byte-order mark for compatibility with Windows PowerShell. Check `$LASTEXITCODE` and the response after each call.

```powershell
& $cli --host-data-dir $dataDir executors list
& $cli --host-data-dir $dataDir executors register --input $requestFile
& $cli --host-data-dir $dataDir executors list
& $cli --host-data-dir $dataDir executors verify pi-workstation
```

## Register in Settings and check readiness

A user can complete registration in Settings, and a session with desktop access can operate the same form. After CLI registration, select the existing row and continue with any outstanding verification, sign-in or dispatch check.

1. Open **Settings → Agent management → Add external Agent** on the target Host. Select the Agent or the custom entry, then choose the source.
   - **Use an installed program** opens a path picker on that Host. Enter a name, the executable's absolute path and, for a custom adapter, its fixed arguments. Choose **Save and verify**. If verification reports a missing program, repair the path on the existing registration and verify again.
   - **Set up from local source** accepts a repository directory. **Install from the official source** uses the publisher's distribution. Both accept an optional installation directory. Choose **Preview setup message**, edit the instructions, then choose **Send and start setup**. That action opens an independent Achbit conversation and sends the reviewed text. The user can continue there or reopen it from conversation history or **Setup chats**. A session that already has the user's setup request can follow this guide directly.
2. Select the saved row and choose **Verify program**, which also works for a disabled registration. Record the result for the current revision and executable. A dedicated driver checks its protocol. For a custom executor, the CLI verification receipt has a top-level `"scope": "installation-only"`. It confirms that the executable exists and passes the platform’s file checks. An actual dispatch checks its stdin, stdout and exit status. On Windows the Host supports Codex and DeepSeek account operations. Managed dispatch on Windows supports only a custom native `.exe` with `oneshot-stdio`. Interactive drivers require the Unix backend. Program verification and sign-in alone do not establish dispatch support.
3. For Codex and DeepSeek Harness, use **Check sign-in** on the registered executor. If sign-in is required, use **Sign in** and let the user complete the vendor's browser confirmation. Read back the status through the same registration. New Codex registrations in the GUI and operator CLI default to the local official CLI profile when the account source is omitted (`accountProfile: "official"`). Select a dedicated registration profile if the user wants a separate vendor login. DeepSeek defaults to a dedicated profile and also supports selecting the local official profile to use an existing vendor sign-in. Keep passwords, tokens and `auth.json` in the official client. For other CLIs, use the publisher's supported login/status procedure. More on [external CLI accounts](model-services.md#external-cli-accounts).
4. When the user wants to dispatch work and the program check succeeds, choose **Enable runner** and verify the new revision. Select this executor for an enabled member of the intended conversation. To verify actual execution, dispatch a harmless task with known expected output and read the result in the member's session.
5. Give the user the source and revision/version, install path, registration name, enabled state, probe result and any observed sign-in or dispatch outcome. If a step fails, identify the failed step, preserve the original error after removing secrets and retain the completed work. Retry from that step. A registration and its verification apply to that Host. Team membership, member execution permissions and each conversation's history have their own scope.

To remove an external registration, open its detail, choose **… → Remove registration** and review any references. Reassign the listed members, defaults or templates and allow active work to settle before confirming. Removal clears the Achbit-managed registration and its private directory. The executable, source checkout, shared official login and conversation history belong to their respective owners. Adding the same ID creates a fresh registration identity.

### macOS collaboration sessions

New Pi, Codex and DeepSeek Harness registrations use the CLI's own account, project working directory and tool permissions. The registration editor can select the Achbit-managed environment for an existing workflow. Existing registrations keep their saved behavior. A protocol verification records the adapter's supported operations. One-shot registrations report an empty list of in-turn requests.

Choose **Team** in the sidebar. On the **Project collaboration** card, use **Open project collaboration** to manage members or the gear to open **Collaboration settings** for this conversation. Enable full member configuration there to allow the coordinator to create members from registered executors. When appointing a member, the coordinator can name previously appointed teammates as reciprocal contacts. It can also connect two of its appointees later with `projectConnectMembers`. These links apply to this conversation and follow each member’s message-type permissions. The same page holds its failure reviewer, message review routes and duty sources. A task addressed to a member goes to that member. The coordinator can delegate by role and, with the conversation’s custom-member permission, appoint an installed CLI or a registered executor. A private built-in driver uses its installed name (`pi`, `codex` or `dsh`). Use a registration to select an installation at another path.

Business messages wait in the recipient’s inbox. A running member receives them through a new vendor turn after its current turn finishes. A question from the running CLI appears in the main conversation and the member’s execution. Answering it resolves the original request on the active protocol connection. Open a bus event for its full message and receipt, then follow its member and attempt to the execution history. After an interrupted process, a new attempt may use a saved checkpoint. A live vendor turn can only receive answers while its original connection exists.

### Deleting the owning conversation

Deleting a conversation cleans only the member histories that Achbit owns for that conversation, not an executor's shared login or an unrelated conversation. A member still executing or awaiting a reply can block deletion. After a reply transfers execution to another attempt, the earlier waiting segment remains in history; it does not block deletion once the rest of the work has settled and process release is confirmed. If a CLI cannot confirm release, Achbit reports the cleanup failure instead of marking the histories deleted.

Codex release uses its app-server on supported Unix hosts. DeepSeek and Pi cleanup removes the conversation's managed local history; it does not claim to erase copies kept by a vendor service. Closing a running vendor session and removing its saved history are different operations.
