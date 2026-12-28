# Connections, models and usage

## Configure a model

Settings → Models & services contains API connections and Coding Plans. A connection owns the endpoint and credential; profiles select its model, context window, output budget and capabilities. In a connection, **Add model** opens its searchable provider catalog. Select a row and confirm, or choose **Custom model** and enter a model ID and display name. Adding a model does not change the new-conversation default. **Save changes** saves pending text and numeric edits together. Enter in a numeric field saves that field; Enter in a text field saves the text edits. Switches and selectors still save immediately without submitting other drafts. A run keeps its captured configuration.

Leave the API key field blank to keep the current key. Saving a key, even the same value again, invalidates older connection forms. Reopen the connection before editing or deleting it in another window. If automatic task summaries use that connection, open **Settings → Data & storage → Automatically summarize recent tasks**, select **Change model**, check the model and connection, then select **Confirm model** to resume.

Choose a model and reasoning effort in the conversation picker. Each root conversation remembers its own settings. Explicitly changing its model, effort or subagent settings makes that conversation’s complete selection the default for new conversations. Reading or sending a message in an older conversation, including `/focus`, does not change this default. The execution approval model has separate settings; an empty selection uses the run's model in an independent review context. It reviews an execution request, not a Plan or user question.

In a project planning conversation, the coordinator can update a member’s defaults for subsequent assignments. For example, send `把 Pi 复核员的模型切换为 deepseek-v4-pro` or `Set Pi Reviewer model to deepseek-v4-pro and effort to high`. Use `Set Pi Reviewer model to default` to inherit the template or executor model. Each field can also be changed in the member’s section of the project panel. A queued or running attempt keeps its original selection.

Codex Coding Plan supports browser or device authentication through the Host, without requiring an installed Codex CLI. Credentials stay in the local secret store. Login is a user action; do not copy credentials between ordinary and Debug instances without authorization.

If a subscription reports `refresh_token_reused` or another rejected grant, open **Models & services → OpenAI · Codex** and sign in again on that connection. The models and their defaults stay in place. The Host stops retrying a confirmed rejection until the credential changes or the Host restarts. Temporary network and service errors leave the login in place. Give isolated Debug runs their own sign-in so two instances cannot rotate the same grant.

```sh
achbit-cli connections
achbit-cli auth login openai-codex browser
achbit-cli auth login CONNECTION_ID device
achbit-cli auth status
achbit-cli auth logout CONNECTION_ID
achbit-cli quota CONNECTION_ID
achbit-cli --model PROFILE_ID ask "Explain this code."
```

In the TUI, `/model` or `/connection` opens the terminal picker; `/model PROFILE_ID` selects directly. CLI chat and TUI `/model` select the profile to send with subsequent input in that terminal conversation. Neither this terminal override nor `--model … ask` is an edit to the new-conversation default. To explicitly change the default profile from the CLI, use `models default PROFILE_ID`. For DeepSeek setup, see the [DeepSeek setup guide](deepseek.md).

### Sign in over SSH on Linux

Run these commands on the server as the SSH user, with the same user root as the desktop connection. `auth storage` shows the preference for new credentials. If the server has no unlocked Secret Service, choose a mode before adding a key or signing in.

| Command | New API keys and subscription sign-ins |
| --- | --- |
| `achbit-cli auth storage auto` | Default. Use Secret Service and show the available alternatives if it fails. |
| `achbit-cli auth storage keyring` | Require Secret Service. |
| `achbit-cli auth storage file` | Remember credentials across Host restarts using encrypted files on the server. |
| `achbit-cli auth storage ephemeral` | Keep values only in this Host's memory. Connect the GUI first or run `achbit-cli start-host` so the Host stays up between CLI calls. |

Use these commands to remember a subscription on a trusted server.

```sh
achbit-cli auth storage file
achbit-cli auth login openai-codex device
achbit-cli auth status
```

Under SSH, omitting the method selects `device`. The Host checks storage before requesting a code. Open the displayed provider URL in a local browser and enter the one-time code for the sign-in you started. The remote Host receives and refreshes the tokens. When retrying by adapter, the CLI reuses a connection if exactly one is waiting for sign-in and has no credential reference. For a specific account, pass its connection ID instead. Use `achbit-cli auth logout CONNECTION_ID` to clear the login on the server.

The same selection applies to **Models & services** in the connected GUI and to `connections set --api-key-file -`. Supply the key on stdin. Changing the default does not move existing credentials. Refresh uses the original store. To change an existing login's storage, sign in again under the new preference. SSH reconnection to the same Host preserves memory credentials. After a Host restart, sign in again by ID or re-enter the key. The model configuration remains available.

## Configure through the CLI

The configuration CLI requires a native session with a Shell tool and Host execution enabled under the current permission policy. Read the installed [operations guide](operations.md) with the built-in file reader to obtain `achbitCli` and `hostDataDirectory` in **Achbit product resources**. These resources remain in the sent conversation history without changing the Shell tool declaration. `--host-data-dir` attaches to that existing Host and never starts another instance. It overrides inherited ACHBIT_API_URL/ACHBIT_PORT and selects the actual Host data directory even when Shell HOME is task-local. `ACHBIT_USER_ROOT` remains the way to start/select an independent instance outside a task.

In Bash, set `cli` and `dataDir` to the returned `achbitCli` and `hostDataDirectory` paths. Check `instance` first and run only the commands you need on that Host.

```bash
"$cli" --host-data-dir "$dataDir" instance
"$cli" --host-data-dir "$dataDir" services
"$cli" --host-data-dir "$dataDir" connections list
"$cli" --host-data-dir "$dataDir" models list
"$cli" --host-data-dir "$dataDir" connections set --input connection.json --api-key-file /absolute/path/api-key
"$cli" --host-data-dir "$dataDir" models set --input profile.json
"$cli" --host-data-dir "$dataDir" models default PROFILE_ID
"$cli" --host-data-dir "$dataDir" models probe PROFILE_ID
```

`achbit-cli --help` and `achbit-cli models --help` show commands and input shapes without connecting to a Host. The packaged CLI still acquires its installation lease at startup. Submit task Shell calls with `requestHostPermission` and a specific reason, including read-only management queries. `instance` reports the connected process, API address and actual config/data/profile/secret paths without secret contents. `services` lists installed service plugins and their current status, endpoint and state directory. Use `plugin.search` to search callable tools.

`connection.json` is `{ "connection": { "id": "local-web", "name": "Local Web", "adapterId": "custom", "billingMode": "metered", "baseUrl": "http://127.0.0.1:17632/v1", "credentialKind": "apiKey" } }`. Use the actual endpoint returned by `services`. Optional `profile` in the same file creates the first profile atomically with a new connection. Updating an existing connection preserves its credential unless `--api-key-file` is supplied; adapter and authentication kind follow the Host's existing edit rules.

`profile.json` contains one full profile object, for example `{ "id": "local-web-chat", "connectionId": "local-web", "name": "Local Web Chat", "model": "MODEL_ID_FROM_SERVICE", "kind": "openaiCompatible", "providerFlavor": "openai", "enabled": true, "contextWindowTokens": 128000, "maxOutputTokens": 16000, "imageInput": false }`. Choose protocol, limits and capabilities supported by the service; the numbers here are examples, not detected limits. `models set` creates or replaces that profile by ID. `connections remove ID` and `models remove ID` use the same validation and reference rules as the GUI.

`--input -` reads JSON from a pipe. `--api-key-file -` reads a key from a pipe without echoing it; JSON and key cannot both consume stdin. Keys are stored by the Host, never printed. Saving a key only establishes local configuration. `models probe` makes the same real request as the GUI Test button, prints the original result and exits nonzero on failure. Settings take effect for new runs; an active run retains its snapshot. Do not edit live settings/secrets files to bypass this update path.

## External CLI accounts

To obtain a CLI and register its executable, follow [external Agent setup](external-agent-setup.md).

Open **Settings → Agent management**, select a registered Codex or DeepSeek Harness executable, and select **Check sign-in**. **Sign in** starts the vendor's login flow. Complete authorization in the browser on the CLI host. For a remote host, use **Copy sign-in link** and open it there. Returning to the panel shows the account state. The panel reads account information when you ask and polls an in-progress sign-in.

| Registered CLI | Account source | Information from the CLI |
| --- | --- | --- |
| Codex | Select the local official CLI profile to reuse an existing sign-in, or select a dedicated registration profile. Older registrations default to their dedicated profile. | The official app server reports account type, any supplied plan, usage windows and reset times, and available credit fields. Signing out of the local profile also signs out its other CLI users. |
| DeepSeek Harness | The registration uses a dedicated profile by default. Select the local official profile to use the CLI’s existing sign-in. Its Web Host owns browser authorization and credential storage. Signing out of that shared profile also signs out its other CLI users. | The Host checks the profile and returns recharge and bonus wallet balances by currency. Each amount is displayed as returned. |

Member task execution has a separate permission boundary. A successful account check applies to the registered CLI profile. The member session keeps its own execution history and sandbox.

**Models & services** configures the connections used directly by Achbit, including its own Codex Coding Plan login. On macOS and in Linux `file` mode, the Host encrypts its API keys and subscription credentials with AES-256-GCM. The encrypted files live under `config/user/local/secrets/encrypted-credentials/`. The random key lives separately at `data/model-credentials.key` with owner-only permissions. To restore these credentials from a backup, restore the configuration and its matching key. A process with access to both can decrypt them.

An existing macOS Keychain credential moves on first use of its connection. macOS may ask for access to the old item during that step. Achbit reads the encrypted replacement back before removing the old item. If migration fails, the original remains available for retry. New credentials, normal model requests and token refreshes use the local encrypted files. External CLI accounts use the vendor's own credential store.

Windows uses Credential Manager and Linux defaults to Secret Service. On Windows, saving, migrating or rotating a key makes its new entry persistent for the current user on this device. Existing Windows entries retain their original persistence until rotated. Older plaintext configurations on all platforms are removed once every imported value is verified in durable storage. The connection list reports configured references, and a model request verifies access.

## API and Coding Plan selection

Choose **API connection** or **Coding Plan** directly in Models & services. The connection form also lets you switch between these modes. Select the service and region, enter its key (or sign in when account authentication is supported), and choose the first model before creating the connection. Models remain editable afterward. GUI, TUI and CLI share the saved connection and model list.

| Service | API | Coding Plan | Authentication / protocol |
| --- | --- | --- | --- |
| OpenAI / Codex | OpenAI API | Codex | API Key / browser or device-code login; Responses |
| Anthropic Claude | Claude API | No direct subscription login supplied | API Key; Messages |
| Google Gemini | Gemini API | No Google account subscription login supplied | API Key; OpenAI-compatible Chat Completions |
| DeepSeek | DeepSeek API | — | API Key; Responses, Chat Completions or Messages |
| GLM / Z.ai | China and global API | China and global Coding Plan | Separate plan keys and endpoints; Chat Completions |
| Moonshot / Kimi | Moonshot API (Chat Completions) | Kimi Code China and global | Separate plan keys and endpoints; Code supports Responses, Chat Completions and Messages |
| MiniMax | China and global API | China Token Plan and global M / Coding Plan | API Key or Subscription Key; Messages |
| Alibaba Cloud | DashScope API | Coding Plan and Token Plan | Dedicated plan key and endpoint; Chat Completions |
| Volcengine | Ark API | Coding Plan | Dedicated plan key and endpoint; Chat Completions |
| OpenRouter, xAI, Mistral, Groq, SiliconFlow | API presets | — | API Key; Chat Completions |
| Ollama | Local service | — | No key; Ollama protocol |
| Custom | Editable endpoint | — | API Key; Responses, Chat Completions or Messages |

Plan billing does not imply OAuth. API-key plans never enter the Codex login flow. Choose a key and endpoint from the same provider, region and plan. Provider tool eligibility and account permissions still apply; this client does not impersonate another coding tool. Claude, Cursor, GitHub Copilot and Google consumer subscriptions are not interchangeable API credentials and are not advertised as direct subscription integrations here.

To see what is configured on the target Host, run `achbit-cli --host-data-dir DIR connections` for connections and their profiles, or `achbit-cli --host-data-dir DIR models list` for saved profile details. See [Configure through the CLI](#configure-through-the-cli) for the data directory. Neither command queries the provider's model inventory or proves that your account can use a model.

Most new profiles start with a **512,000-token working target**. The two 256K Kimi Code presets start at 262,144. In **Models & services**, edit **Context window** and press Enter to save. You can enter `1000000`. For a recognized direct connection the editor shows the runtime window and keeps your entry even if it exceeds that window. Check your plan before increasing the target. Longer requests and summaries can increase usage. See [Context management](#context-management).

Choose a preset before creating a connection to apply the protocol, image support, output budget and reasoning settings together. If the catalog is empty, enter an ID offered by your account. Kimi and MiniMax start with an editable 32K output budget.

- [GPT-6.3 Astra](https://developers.openai.com/api/docs/models/gpt-6.3-astra) joins 6.2 Astra and Sol, 6 Astra, 6.1 Sol, 6.1 Terra and 6 Luna on OpenAI and Codex. Astra 6.3 starts with medium reasoning. The 6.2 models start at medium on the API and low on Codex. Use Responses for tools. The client omits temperature while GPT-6 reasoning is enabled.
- [GLM-5.4](https://docs.z.ai/guides/llm/glm-5.4) and [GLM-5.3 Flash](https://docs.z.ai/guides/vlm/glm-5.3-flash) accept images. GLM-5.3 remains available for text. These presets require thinking and offer low, high or max effort. FlashX is available on the metered APIs only.
- Kimi Code presets include `k3.1-pro`, `k3.1-pro-highspeed`, `k3`, `k3-256k`, `kimi-for-coding` (K2.8 Preview), and `kimi-for-coding-highspeed` (K2.7 Code Highspeed). New presets use native Responses and support images. K3.1 Pro requires thinking; the K3 and K2 Code variants route to K2.8 Preview without thinking when disabled. K2.7 Code Highspeed has no adjustable effort. Higher-tier plans are required for some models and 1M contexts. The metered Moonshot API presets use `kimi-k3.1-pro`, `kimi-k3.1-pro-highspeed` and `kimi-k3` over Chat Completions.
- Anthropic API presets include Claude Fable 5.2 and the Opus, Sonnet and Haiku 5.5 family with adaptive thinking over Messages.
- [Gemini 4 Neon](https://aistudio.google.com/models/neon), Carbon, Argon and Hydrogen use Chat Completions. Neon and Hydrogen add xhigh to low, medium and high effort.
- The metered DashScope API offers Qwen4-Max with low, high or xhigh effort and [Qwen3.8-Flash](https://www.alibabacloud.com/help/en/model-studio/qwen3-8-flash) with a thinking switch. DeepSeek V4 Pro and Flash use Responses by default.
- [MiniMax M4](https://platform.minimax.io/docs/api-reference/text-anthropic-api), M3.1 Flash and M3 use Messages with image input and adaptive thinking. M4 and M3.1 Flash require thinking.

### Choosing a regional base URL

Use the base URL matching the region that issued your key. Achbit appends the protocol path.

| Service | China | Global |
| --- | --- | --- |
| [Kimi API](https://platform.kimi.com/docs/overview) | `https://api.moonshot.cn/v1` | `https://api.moonshot.ai/v1` |
| Kimi Code | `https://api.kimi.com/coding/v1` | `https://api.kimi.ai/coding/v1` |
| GLM API | `https://open.bigmodel.cn/api/paas/v4` | `https://api.z.ai/api/paas/v4` |
| GLM Coding Plan | `https://open.bigmodel.cn/api/coding/paas/v4` | `https://api.z.ai/api/coding/paas/v4` |
| MiniMax Messages | `https://api.minimax.cn/anthropic` | `https://api.minimax.io/anthropic` |

For [DashScope](https://www.alibabacloud.com/help/en/model-studio/base-url), the shared Beijing endpoint remains available. For a workspace domain, replace `{WorkspaceId}` with the value from Workspace Details in `https://{WorkspaceId}.cn-beijing.maas.aliyuncs.com/compatible-mode/v1` or `https://{WorkspaceId}.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1` (Singapore).

Thinking and effort selectors show the supported choices for these models. Claude Messages distinguishes adaptive thinking from manual token budgets; an explicitly unsupported effort or disabled-thinking choice fails rather than being lowered. Ollama's known `gpt-oss` models use `low` / `medium` / `high` and cannot disable thinking; other Ollama models retain the boolean control rather than receiving an unsupported level. An incompatible saved selection remains visible with a warning until you change it. Title generation uses low effort for models that require thinking. The **Test** button sends a real short request and reports its error unchanged. Protocol tests do not prove account access, quota or every model-specific feature.

Codex exposes a provider quota snapshot. Other plan presets show recorded request/token usage; absence of a quota API is not a zero balance. Plan usage does not display a made-up per-token bill. Gemini tool-call thought signatures are retained through the journal and sent back on subsequent Chat Completions requests.

Provider references for model IDs and supported protocols: [GPT-6.2 Astra](https://developers.openai.com/api/docs/models/gpt-6.2-astra) · [GPT-6.2 Sol](https://developers.openai.com/api/docs/models/gpt-6.2-sol) · [Claude](https://platform.claude.com/docs/en/models/overview) · [Gemini](https://aistudio.google.com/docs/openai) · [Qwen4-Max](https://help.aliyun.com/zh/model-studio/qwen4-max) · [DeepSeek](https://api-docs.deepseek.com/quick_start/pricing) · [Metered Kimi](https://platform.kimi.ai/docs/models).

Model and parameter references: [OpenAI models](https://developers.openai.com/codex/models), [GPT-6 parameters](https://developers.openai.com/api/docs/guides/latest-model), [GLM-5.3](https://docs.z.ai/guides/llm/glm-5.3), [Kimi Code models](https://www.kimi.com/code/docs/en/kimi-code/models.html), [MiniMax models](https://platform.minimax.io/docs/guides/text-generation).

Endpoint references: [GLM](https://docs.bigmodel.cn/cn/coding-plan/quick-start), [Z.ai](https://zcode.z.ai/en/docs/configuration), [Kimi Code](https://www.kimi.com/code/docs/en/), [MiniMax Global](https://platform.minimax.io/docs/m-plan/other-tools), [MiniMax China](https://platform.minimax.cn/docs/api-reference/text-anthropic-api), [Alibaba Cloud](https://help.aliyun.com/en/model-studio/base-url), [Volcengine](https://docs.volcengine.com/docs/ark/coding-plan-personal-faq?lang=zh), [Gemini](https://ai.google.dev/gemini-api/docs/openai), [Claude API](https://platform.claude.com/docs/en/api/overview).

## Context management

- `/focus <topic>` summarizes earlier work around the focus you give. To continue without a summary, just send a message. A failed summary does not replace history; compaction cannot execute tools.
- Settings → Agent behavior: `agent.contextManagement.enabled` defaults to off; `agent.contextManagement.thresholdTokens` defaults to `500000`. The threshold measures estimated next input, not cumulative billing tokens.
- Automatic checks occur at task boundaries. Capacity pressure can still trigger a summary between requests when automatic management is off.
- For a 512,000-token target on a larger route, the default pressure threshold is 500,000 tokens. Achbit checks the next input estimate and the last compatible input plus output measurement since the last summary. An answer can finish past the target.
- For a 1,000,000-token target with an output ceiling of up to 200,000, Achbit reserves the full output within the route’s total and input limits. Larger adjustable ceilings use an adaptive reserve.
- The usage meter uses the smaller of the saved target and the known direct model window. Custom endpoints, proxies and unknown models use the configured window. Explicit child budgets still apply. The output ceiling must be below the effective target. Editing other settings preserves older profiles.
- On Responses routes without hosted tools, the summary request can reuse the built-in presentation header from the same model's last completed conversation request. The handoff instruction comes last and asks for text only. A change of model, active stage, tool set or visible history can reduce cache hits. A short output budget takes priority over prefix reuse. Resuming after a summary starts a different prefix.
- For consecutive summaries on these routes, Achbit can include earlier checkpoints already seen by that request as background. It asks the model to record only new work, changed decisions and open or resolved items from the new range. Each checkpoint keeps its own source range. Repeating `/focus` without new work reads the original range again. Older cumulative summaries stay out of the background.
- Original history remains queryable through `session.read`. Ollama currently cannot use the retained-tool-definition summary path.

Codex subscription requests omit `max_output_tokens`. Entering `1000000` on a listed Codex model keeps that saved value. The effective target is 872,000 and the pressure point with a 128,000 output allowance is 744,000. A task boundary can trigger an earlier summary if automatic management is enabled. Anthropic manual thinking requires at least 1,025 output tokens.

### Direct model windows

These are local limits for the listed presets. Account or plan access can be lower. For services that publish only “1M”, Achbit uses 1,000,000 conservatively. A separate provider input limit still applies when the output allowance is reduced.

| Connection and presets | Runtime window | Additional constraints |
| --- | ---: | --- |
| [Codex](https://learn.chatgpt.com/docs/models) GPT-6 family | 872,000 | Codex catalog maximum for the seven bundled models |
| [OpenAI API](https://developers.openai.com/api/docs/models/gpt-6.3-astra) GPT-6 family | 1,050,000 | 922,000 input on 6.3 Astra, [6.2 Astra](https://developers.openai.com/api/docs/models/gpt-6.2-astra) and [6.2 Sol](https://developers.openai.com/api/docs/models/gpt-6.2-sol) |
| [Kimi API](https://platform.kimi.ai/docs/pricing/chat) and [Kimi Code](https://www.kimi.com/code/docs/en/kimi-code/models.html) | 1,048,576 | Higher tiers may be required. `k3-256k` and `kimi-for-coding-highspeed` use 262,144 |
| [Gemini 4](https://ai.google.dev/gemini-api/docs/models/gemini-4-neon) and [3.8 Flash](https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash) | 1,048,576 | Gemini 4 shares the window across input and output. For 3.8 Flash Achbit conservatively reserves output within the published input limit |
| [DeepSeek](https://api-docs.deepseek.com/quick_start/pricing), [GLM](https://docs.z.ai/guides/llm/glm-5.4), [Claude](https://platform.claude.com/docs/en/models/overview) and [MiniMax](https://platform.minimax.io/docs/guides/text-generation) | 1,000,000 | Output budgets vary by preset |
| DashScope [Qwen4-Max](https://help.aliyun.com/zh/model-studio/qwen4-max), [Qwen3.8-Flash](https://www.alibabacloud.com/help/en/model-studio/qwen3-8-flash) and [Qwen3.7-Plus](https://help.aliyun.com/zh/model-studio/qwen3-7-plus) | 1,000,000 | 983,616 input by default or with thinking enabled, 991,808 with thinking explicitly disabled |

### Child context configuration

Read `agent` → `models` for current schemas. Children inherit context/compaction defaults; no override is required. A child receives its assigned context, not the full parent conversation.

With **Full configuration** enabled, the main conversation can pass optional overrides to `spawn`: `context: {id:"journal", parameters:{maxTokens:...}}` and `loop.compaction: {id:"summary", parameters:{enabled:..., thresholdTokens:..., pressureRatio:...}}`. `maxTokens` includes the output reserve and is capped by the selected model's context window; leave enough room for input. `pressureRatio` is greater than zero and at most one. Disabling automatic management does not disable pressure compaction.

For an existing child:

```json
{"action":"compact","agentId":"RETURNED_CHILD_ID","focus":"Preserve unresolved findings and evidence."}
```

This schedules compaction at a safe boundary; it does not launch an idle task or answer a pending decision. A scheduled receipt is not completion.

## Usage

```sh
achbit-cli usage          # all connections, last 30 days
achbit-cli usage all 7    # all connections, last 7 days
achbit-cli usage my-connection 7
```

The syntax is `usage [connection-id|all] [days]`. Both arguments are positional: put the connection ID or `all` before the number of days. Days defaults to 30 and accepts integers from 1 to 366; `days=7` and `--days 7` are not supported forms.

The GUI defaults to the last 30 local dates, not a calendar month. CLI date ranges use UTC. Usage records count physical Provider calls, including known retry usage; missing usage or unknown prices remain unavailable/partial, not zero.

| Quantity | Scope |
| --- | --- |
| Models & services → Usage trends | Choose one connection or all connections, then group token counts by connection or by the full requested model ID. Across all connections, an identical requested model ID shares one line. Hiding a line changes the graph only. The range totals and the count of calls with reported usage still include the entire selection. The connection picker shows reported tokens for each connection in the displayed period. The table opens with the period totals. Move horizontally anywhere in the plot or use the arrow keys to inspect a day or hour. The guide, input (including cache hits, misses and unknowns), output, shares and call counts follow the same time point. Leave the plot to return to the overview, or select a day to see hours. |
| Models & services → Usage: cache hit | Cached input / input for calls that reported a cache-read count, including explicit zero hits. The selected period, each day and each hour use the same weighted rate. The chart uses compact units on the axis. Hover or focus a day or hour for exact token counts: input cache hits, input cache misses, and output. Input with unknown cache status stays separate from misses. |
| Context indicator | Single-window usage from an Agent request. If the latest response has no single-window measurement (for example, after hosted search), the GUI shows **Last measured** for the same run. Reopening a completed conversation restores that reading from its request history; without a measured request the indicator stays empty. |
| GUI total cache indicator | Current Session and descendants, counted once each, including closed members |
| Own-session usage | This Session only; do not add it to a child-inclusive total |
| Quota | Timestamped provider response, not a local token estimate |

When a Provider reports reasoning output tokens, the request receipt retains them as an optional subset of output tokens. Session totals retain the known subset and its reporting coverage; an absent count is unknown, not zero. Reasoning tokens are not added to total output or charged a second time. Not every Provider supplies this counter.

Title generation, reviews and compaction may have their own Provider usage. Tool activation, images and compression can change prefix reuse. A low cache ratio alone does not diagnose a Loop failure.

Prices are local per-call estimates from the configured catalog, not invoices. Unknown models/endpoints remain unpriced. Subscription fees and provider tool charges are not included. Stored costs are USD; the optional CNY display uses a fixed 1 USD = 7 CNY estimate. Historical calls retain their price snapshot.

## Diagnose requests

Use `session.read` → `context` with an exact `providerRequestId` to inspect each send, its error and any recorded usage. A long request alone cannot tell you whether the Loop has stopped.

The Provider transport allows 10 seconds to connect and up to 300 seconds of read inactivity, including the wait for response headers. Once a stream opens, it also allows 300 seconds for the next complete event. Each new stream starts with a full 300 seconds. A complete SSE event with a data payload, including a keepalive, restarts this wait. Comments and partial frames leave the deadline unchanged. For Ollama, each complete nonempty JSON line restarts the wait. A stream of complete keepalives can keep the request open without producing text. There is no total generation deadline.

For transient network failures, including a stream timeout or an early end of stream without a completion marker, Session automatically retries the same logical request until recovery or cancellation. Retry delays increase from one second to at most 60 seconds. The delay between attempts does not count against the next stream's 300 seconds.

For a temporary rate limit with Retry-After, Session waits until the upstream deadline and resends the original model context. Each send retains its error. Session discards partial drafts and preserves completed tool results. An explicit NO_MORE_RETRY ends that run. In the GUI, click Continue once to schedule a successor after the deadline. Stop cancels the scheduled run. Exhausted quota and incomplete output retain their original failure. Protocol errors, tool errors and cancellations remain separate outcomes. CLI waits have no default total deadline. Set `ACHBIT_CLI_RUN_TIMEOUT_MS` to a non-negative integer to limit how many milliseconds the caller waits. Zero ends the wait immediately. A command that waits for a run rejects an invalid value before submission. A CLI timeout does not cancel the run.

Anthropic continuation preserves ordered native text, thinking/signature, redacted-thinking and tool-use blocks in the existing history. Those blocks cannot be replayed through a different protocol. Unsupported native block types or incomplete blocks retain their original protocol failure instead of being discarded. Tool-result error indicators follow recorded terminal outcomes, not interpretation of result text.

Hosted search citations need a source-to-URL mapping. An unresolved `[?]` cannot be repaired by inventing a URL; obtain source evidence if needed. Original Provider output remains in the recorded history.

## Image attachments

Attach supported PNG/JPEG/WebP/GIF files through Files and folders or CLI `--file`. The profile must support image input; enable the capability for a custom model only when its service supports it. Images up to and including 8 MiB keep their original bytes. For pasted and selected static images over 8 MiB and up to 32 MiB, the Host prepares a local copy: it preserves aspect ratio and transparency, caps the long edge at 2048 pixels, and reduces it further only if needed to fit 8 MiB. JPEG stays JPEG; other oversized static formats use PNG. Selected files are never overwritten. Oversized animations are rejected instead of silently dropping frames. Oversized images above 32 megapixels or 16384 pixels on either axis require manual resizing. These are attachment limits, not a change to tool output or the model’s total request budget.

Pixels enter one successful logical request, including its retries. Later requests carry archived references; reopen exact current-session images with `session.read` → `images` for comparison. A filename, live preview or archived resource alone is not visual evidence. In both full and minimal mode, an image-capable model can also reread a supported image with the built-in file reader. Use the exact path supplied for the image. When a private image such as a pasted screenshot has a relative path, include its workspace handle to distinguish identically named files. File attachment does not grant access to its parent directory.

## Reply preferences

In **Settings → Agent behavior**, the controls below Response language adjust tone, warmth, enthusiasm, emoji, visual answers, and headings and lists. Expand **More options** for detail and examples or emphasis and dividers. Each choice is independent. **Emoji → Less**, for example, asks the model to limit emoji, decorative icons in headings and repeated checkmarks in lists and tables.

All eight preferences start at **Default**. With no selections, Achbit adds no style instructions. Changing a preference applies to the next eligible task. Choose **Default** for a preference to remove its guidance. Active tasks, saved replies, Response language and the system prompt saved under **Custom instructions** keep their existing values.

These preferences guide user-facing answers in the main conversation and public coordinator replies and acceptance reports. They require Full mode with `achbit.conversation-format` selected. Internal coordination, delegated work, external executors, Minimal mode and compaction requests receive no style instruction. Explicit output requirements take priority. Visual preferences grant no tools or permissions.

## Task tool selection

**Settings → Agent behavior → Minimal mode** (`agent.minimalMode`, off by default) selects a coding context for new conversations without an explicit recipe. The model sees `read`, `bash` (or `powershell`), `edit`, and `write`. Reads use one-based `offset` and `limit`. Shell commands run in the foreground and return command output or an error. The shared Loop executes the requested tools, returns their results, and settles when the model answers and no new user input is pending. The preset installs no Session controls or product guidance: `/plan` requires an explicit recipe with Plan controls. It installs no context compactor, managed process control or background title generator. Its standard Loop uses parallel tool batches, with same-file modifications queued in call order; a failed modification does not automatically skip later calls, which still pass their own permission checks. A truncated response with identifiable tool calls executes none of them and returns error results to the model for a new request. Plain-text truncation terminates with its original failure. Transport and rate-limit recovery use the shared Session policy. Kernel permissions and command rules still apply. Project and session working directories keep their existing lifecycles.

A recipe can combine the `coding` context with the `standard` controls, `summary` compaction or installed tools. Each component contributes to the same Loop. Existing sessions retain their recorded tool aliases and model history.

A Session recipe may select `tools.kernel` (canonical built-in Kernel tool names), `tools.controls` (Session controls), and `tools.plugins` (a boolean allowing extension activation). Omitted groups keep the inherited selection; an empty array installs none. `tools.kernel` does not filter extension tools, and `tools.plugins` is not a per-plugin allowlist. A child may narrow this selection but cannot expand its parent's tools or plugin access. New children do not copy the parent's active plugin selections; discovery and activation remain separate. This selection does not grant filesystem, process or external permissions.

A recipe can select Host-installed `productComponents`. With the list omitted, a top-level Full conversation uses `achbit.conversation-format` for user replies. It follows explicit language and format requests and suggests concise answers, comparisons, steps, examples, links, math and diagrams where useful. This slice stays out of Minimal mode, handoff reads, pending Plan publication and project assignments. Internal summaries may retain a previously sent header for cache reuse while following their own handoff format. An explicit list takes precedence, including `[]`. Setting `tools.plugins` to `false` turns off default selection. Children inherit explicit selections unless they supply another.

Opt-in text includes `achbit.collaboration`, `achbit.work-method`, `achbit.verification`, `achbit.delivery` and `achbit.rich-replies` (tables and diagrams). The shared interface describes interactive previews on the active delivery control. `achbit.product-operations` attaches product paths to the result of reading the installed operations guide with the built-in file reader. `achbit.conversation-title` enables the separate background model request for naming new conversations and adds no model instruction or tool. A callable workspace Shell can batch-read files without a prior `read`. Both routes keep their own permission checks.

Automatic Skill references carry short descriptions and reachable addresses. The Session checks these reminders against the current tool view, including after compaction. Reading an entry supplies its contents. A search result describes an available plugin. Extension tools and their usage appear only for a selected plugin with a callable binding in the current stage. Actual user messages and completed tool results remain historical evidence.

Ordinary requests project the current tool contracts directly. Run status, wait queues, timers, unpaired progress snapshots, and tool catalog changes stay in the journal. Actual user decisions and the results of requested operations are preserved.

The Host installs product contributions in the Session configuration registry. The Session freezes their selected text in the run snapshot and continues to compose the same stage-specific tool contracts and journal. Internal compaction uses the shared prefix and accepts only text. The Host checks the creation recipe before scheduling a model-generated title. Ordinary first-message and manual titles use the catalog directly.

The built-in `analysis` preset selects `{"kernel":["fs.read"],"controls":["agent","session"],"plugins":false}`. Give it a reading task and exact file references; it can send findings or questions to its task owner and wait for replies. An assignment, including one to a retained member, identifies the sender but does not grant access to that or any other conversation's history. Share task evidence through readable files or archived resources; only a human input that names a historical session selects it for `session.read`. Use `collaboration` for editing and teamwork with inherited installed capabilities. `fs.read` reads known paths.

A root conversation stores its subagent configuration alongside its model choice. New conversations start with the configuration from the last explicit edit. Sending a message in another conversation does not overwrite this default; that conversation continues to use its own saved selection. Each run freezes that conversation's configuration through later requests and delegation. A delegated child starts with its assigning run’s settings; child model/effort overrides do not write back to the user's new-conversation defaults.

Full subagent configuration is off by default. The model selects a template and an allowed profile. Enabling **Full configuration** (`agent.subagents.allowFullConfiguration`) exposes per-task model effort, context, controls, compaction, tools, capabilities, installed runner, product components, permission policy and sandbox choices to the coordinator through `agent` → `models`. This setting is independent of the **Full access** execution-permission preset. The built-in runner is `standard`; additional runners must already be installed, and recipes do not load executable code. Children retain the parent tool and permission limits. Explicit saved settings are preserved. Configuration catalogs and current contacts stay in discovery results; tool declarations remain stable while task progress changes.

The default limits are four active tasks and four open members across the family, and sixteen dispatches per calling run. `agent` → `models` reports current usage and limits. An `assign` reuses a retained member, so it costs a dispatch and an execution slot but not a new member slot. A `requestCapacity` reason on the actual `spawn` or `assign` can request a one-dispatch exception. See [temporary subagent capacity and human decisions](operations.md#agent-delegation-and-reader).

The team view follows the member’s current assignment. When a failed assignment has finished and the member can take more work, it appears idle. Reassignment shows the new task as running. The conversation retains the earlier failure and its reason. Opening history lets you review the failure without replaying its temporary notification.

### Project collaboration

In the sidebar, choose **Chat** or **Team** for the next run. **Team** keeps the main conversation visible. Select **Open project collaboration** on the **Project collaboration** card to inspect members, assignments and the conversation bus. The main Agent can use authorized tools directly or delegate. Name the member and task in your message to request a specific handoff. Project-triggered coordinator runs retain their evidence-reading and coordination scope.

**Settings → Agent management** holds local registrations and reusable team templates. Each main conversation has its own members, runs and bus. A change to a member’s defaults applies to subsequent assignments in that conversation. Existing work keeps the settings it started with. Use the gear on the collaboration card for that conversation’s settings.

Use the `agent` tool's `models` action for the available operations. Use `projectMembers` to discover current project contacts. A successful `projectAssign` or `projectSend` returns a durable receipt. Continue independent work and use `projectWait` with the receipt's dependency identifier when an answer is needed. For a direct question use the returned message ID. Reply with `projectSend` using the original message ID in `replyTo`. An idle member can take an assigned task or an enabled duty. An informational message can remain in its inbox until the next run.

The assigned supervisor can use `projectInspect` with the task and attempt IDs to read the failure and its original evidence. A recoverable cause can be retried with `projectRetry` against that attempt. Wait using the dependency identifier returned by the retry. Earlier attempts keep their own outcome. Conflicting or uncertain effects need an explicit decision. Local registration probes, receipt of a message, and approval of a finished attempt each have separate evidence.

### Task-local teams

With **Full configuration**, the root can use a template unchanged, override it for one `spawn`, or pass `preset: null` to compose a fresh instance. Omission still selects `analysis` for ordinary unscoped callers. Fresh instances inherit permitted components and default to owner messaging, continuation, and no delegation. No choice here edits saved templates.

Give root-created workers `capabilities.messaging: true` and the same `peerGroup` to open a direct channel for this root run. A grouped worker and an ungrouped or differently grouped peer cannot discover or message one another. Their helpers do not join the group. Contact with an actual task owner and management of owned work are separate. Independent `send` operations can accompany ordinary tools in one Provider turn, with at most one `todo.update`. Each delivery still checks the caller's current run, relationship and the destination's availability; it is not an assignment or authorization. Sending to an idle member still does not start a task. Start a new team for a new root run; reassigning an old member retains its recipe, not the old peer channel in a new run.

For example, create the front end with `preset: "collaboration"`, `peerGroup: "orders"`, and `helpers: []`. Spawn the back end with the same group and this additional field (use an actual inherited project `workspaceId` returned by `agent` → `models`):

```json
{"helpers":[{"id":"test-writer","preset":"collaboration","maxCalls":1,"recipe":{"tools":{"kernel":["fs.read","fs.write","fs.edit"],"controls":["agent","session"],"plugins":false},"fileScope":{"workspaceId":"workspace:example","read":["protocol","src"],"write":["tests"]}}}]}
```

Member delegation must be enabled to grant a nonempty `helpers` menu. The worker chooses `preset: "test-writer"` and supplies only a task, name and delivery. Discovery and admission use the same menu; its per-entry budget counts admitted creations for that worker run, including a later failed start. A helper contacts its task owner, not its owner's peers. It cannot create another helper unless its own entry has a nested menu. Existing family-wide capacity limits still apply. Omitting the menu preserves previous template behavior.

`fileScope` is a **ceiling, not a grant**. Paths are files or subtrees relative to one already bound workspace. `.` means its root; `[]` selects no paths. Writes also permit reading the selected targets. A scoped recipe uses only selected built-in file tools and no plugins, Shell or Host tools. Kernel checks the actual resolved target even if a broader Plan exists; inside the ceiling the ordinary permission, Plan, and revocation checks still apply. File paths and workspace bindings are not transferable permission receipts.

Kernel prepares only the selected callable bindings. Session sends those tools, the task, relevant file addresses and active usage guidance to the model. Unstarted modules, disabled tools, plugin registration lists and internal policy/runtime configuration remain diagnostic facts, not model instructions. Enabled delegation retains proactive delegation guidance. Managed process activity and plugin activation are optional Session contributions over the same Loop and journal; container and other extension tools use the existing Kernel catalog disposal lifecycle.
