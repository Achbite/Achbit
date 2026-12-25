[Achbit](https://github.com/Achbite/Achbit)

# Use DeepSeek with Achbit (Achbite)

[Achbit](https://github.com/Achbite/Achbit) is an MIT-licensed, local-first coding agent with GUI, TUI, and CLI interfaces. This guide connects **DeepSeek Flash** through the **Responses API** to read a project, run tools, and continue the conversation.

## 1. Install and open Achbit

Download a package offered for your platform from [Achbit Releases](https://github.com/Achbite/Achbit/releases). Read that release's platform notes before choosing an installer or portable archive.

| Platform | Open the GUI | Portable terminal launchers |
| --- | --- | --- |
| macOS Apple Silicon | Install the PKG and open `~/Applications/Achbit.app`, or open `Achbit.app` in the extracted archive. | `./Achbit-CLI.command`, `./Achbit-TUI.command` |
| Windows x64 | Install Windows Setup and use the Start menu, or open the portable `Achbit.exe`. | `.\achbit-cli.bat`, `.\achbit-tui.bat` |
| Linux x64 / ARM64 | Extract the matching archive and run `./Achbit`. | `./achbit-cli`, `./achbit-tui` |

Desktop packages include their Node.js runtime. Windows portable packages require WebView2 and the Linux GUI requires GTK/WebKitGTK. The [minimal Linux CLI and SSH Host](../distribution.md#linux-cli-and-ssh-host) uses the server's Node.js installation.

If you are running Achbit from source instead, follow [Build from a source checkout](operations.md#build-from-a-source-checkout), then continue with the connection setup below.

## 2. Save a DeepSeek connection and model

Get an API key from the [DeepSeek Platform](https://platform.deepseek.com/).

1. Open **Settings → Models & services**. If a **DeepSeek** connection already exists, open it and go to step 3.
2. Choose **+ API connection** and select **DeepSeek** under **Service**. Check that **API address** is `https://api.deepseek.com`, enter the API key, set **First model** to `deepseek-flash` and choose **Create connection**.
3. Open **DeepSeek Flash**. If the connection lacks this model, choose **Add model**, select `deepseek-flash` and confirm.
4. Check the preset below. Press Enter to confirm a value such as **Context window**. Use **Save changes** for pending edits.

| Setting | Value |
| --- | --- |
| Display name | `DeepSeek Flash` |
| Model | `deepseek-flash` |
| API protocol | Responses API |
| Context window | `512000` (default working target) |
| Maximum output | `384000` |
| More options → Thinking | Enabled |
| More options → Reasoning effort | `max` |
| More options → Image input | Enabled |
| Web search | Off |

Use `deepseek-flash` as the API model name. `DeepSeek Flash` is the display label. For changes to the model served under that API name, consult [DeepSeek's updates](https://api-docs.deepseek.com/updates/).

Achbit’s catalog lists a **1,000,000-token capacity** for direct DeepSeek Flash connections. The meter uses the working target. With the default target of 512,000, Achbit checks for [context pressure](model-services.md#context-management) at 500,000 tokens before the next request. It adjusts the output allowance to fit each request. A reply can finish past the working target. To use a larger target, set **Context window** to a value your route supports. Proxies use their configured capacity. Existing profiles keep their saved settings.

The preset enables [Thinking Mode](https://api-docs.deepseek.com/guides/thinking_mode/) and image input and sets reasoning effort to `max`.

The model editor's **Web search** option controls the Responses API's built-in tool. Flash [ignores that tool](https://api-docs.deepseek.com/guides/responses_api/), so this preset leaves it off. Achbit's separate `web.search` tool uses the [DeepSeek Search API](https://api-docs.deepseek.com/guides/search/): `POST https://api.deepseek.com/v1/tools/search`. With an official DeepSeek API connection and no explicit search override, it reuses that connection's API key automatically. It returns search results and summaries directly, without an additional model request. Queries support the service's search operators and must contain at most 128 Unicode characters; the tool's result limit remains 1–10. Search calls follow the existing web-access permissions and are billed separately from model tokens; see [pricing](https://api-docs.deepseek.com/quick_start/pricing/).

The model editor's **Test** action sends a short connection probe and uses API quota. A successful probe confirms that request; continue with a real task below.

## 3. Run a first task, then continue

Select your project folder and the saved DeepSeek model in the conversation's model selector. Select **`max`** there as well: an explicit conversation effort takes precedence over the model profile, and Achbit remembers that choice for the model.

Send:

> Read this project's README and explain its purpose, entry points, and how to run it. Cite the files you actually read. Do not modify files.

Then send a second message in the same conversation:

> Read one source file related to the entry point you identified. Explain how it connects to the README, with a short code excerpt and a table. Do not modify files.

Review any access requests shown by Achbit. The execution history shows which tools ran and what they returned. Keep the same conversation for the second message so the agent can use the first task's context.

## 4. Use the connection in CLI or TUI

GUI, CLI, and TUI share saved model connections. After installing with the macOS PKG or Windows Setup, use `achbit-cli` and `achbit-tui`; reopen the Windows terminal to load the updated PATH. For portable packages, replace these names with the launchers in the installation table.

```bash
achbit-cli connections
achbit-cli --model <profile-id> chat -C /path/to/project
```

Copy `<profile-id>` from the DeepSeek model shown by `connections`. It is the saved Achbit configuration ID, not the API name `deepseek-flash`. Send both prompts in this CLI chat and use `/quit` when finished.

For TUI:

```bash
achbit-tui -C /path/to/project
```

Use `/model` to choose the saved DeepSeek model, or `/model <profile-id>` to select it directly. Its saved `max` profile setting applies when the conversation has no explicit effort override. Use `/sessions` and `/resume` to reopen an existing conversation, and `/` to see available commands. See [terminal window and font behavior](../distribution.md).

Use `/language en-US` or `/language zh-CN` to change the TUI interface language immediately and save the shared preference. Asking the model to answer in English changes its reply, not the interface. You can also start with `achbit-tui --language en-US` to override the saved language for that launch.

## References

- [Achbit models, connections, and usage](model-services.md)
- [DeepSeek Responses API](https://api-docs.deepseek.com/guides/responses_api/)
- [DeepSeek Thinking Mode](https://api-docs.deepseek.com/guides/thinking_mode/)
- [Current models and prices](https://api-docs.deepseek.com/quick_start/pricing/)
