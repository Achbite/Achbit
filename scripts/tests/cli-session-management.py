#!/usr/bin/env python3
"""Exercise CLI mutations against an owned Host with disposable sessions only."""
import http.server
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading

spec = importlib.util.spec_from_file_location("storage", Path(__file__).with_name("conversation-storage.py"))
storage = importlib.util.module_from_spec(spec)
spec.loader.exec_module(storage)
f = storage.fixture
require = f.require


def exercise(daemon, provider, blocked, release):
    environment = f.shell_environment(daemon)
    environment.update(PYTHONUTF8="1", LC_ALL="en_US.UTF-8")
    cli = [str(f.CLI_BINARY), "--api", daemon.base_url, "--no-auto-start-kernel"]

    def invoke(*words, ok=True, tty=None):
        if tty is not None:
            result = storage.interactive_cli([*cli, *words], environment, tty)
        else:
            result = subprocess.run([*cli, *words], input="", capture_output=True, text=True,
                                    encoding="utf-8", env=environment, timeout=35)
        require((result.returncode == 0) == ok,
                f"{words[0]} returned {result.returncode}: {result.stderr[:400]}")
        return result.stdout if ok else result.stderr

    def data(*words):
        return json.loads(invoke(*words))

    def ids():
        return {row["sessionId"] for row in data("sessions", "--json")}

    require(not ids(), "Fixture must start with an empty catalog")
    require("--yes" in invoke("help", "delete") and "config get" in invoke("config", "--help"), "Help")
    plugin_help = invoke("help", "plugins")
    general_help = invoke("--help")
    require(plugin_help == invoke("plugins", "--help") and plugin_help in general_help and plugin_help != general_help,
            "Offline plugin help differs between CLI entry points")
    require(plugin_help == invoke("help", "--no-auto-start-kernel", "plugins") and "registrationId" in plugin_help,
            "Host selectors should preserve the exact plugin selector help")
    require(all(f"plugins github {action}" in plugin_help for action in ("login", "link", "cancel")),
            "Interactive GitHub account commands missing from help")
    require(plugin_help in invoke("plugins", "github", "unknown", ok=False),
            "An unknown GitHub command should show the same usage")
    require("agent.systemPrompt" not in data("config", "list"), "Free-form setting was printed")
    key = "agent.minimalMode"
    require(data("config", "set", f"{key}=true")["value"] is True, "Set boolean")
    require(data("settings", "get", key)["value"] is True, "Get boolean")
    invoke("config", "set", key, "invalid", ok=False)
    require(data("config", "set", key, "false")["value"] is False, "Reset boolean")
    invoke("config", "get", "agent.web.search.authSecretRef", ok=False)
    if os.name == "nt":
        backend = "agent.windows.sandbox"
        reply = data("config", "set", backend, "windows-mxc")
        require(reply["value"] == "windows-mxc" and reply["activation"] == "nextRun", "MXC setting")
        invoke("config", "set", backend, "invalid", ok=False)
        require(data("config", "get", backend)["value"] == "windows-mxc", "Invalid setting persisted")
        require(data("config", "set", backend, "windows-lpac")["value"] == "windows-lpac", "LPAC setting")
    print("PASS help, settings, type checks, redaction", flush=True)

    a, b = [data("new", "--json")["sessionId"] for _ in range(2)]
    for sid in [a, b]:
        data("rename", sid, "Shared name")
    invoke("delete", "Shared name", "--yes", ok=False)
    invoke("delete", "1", "--yes", ok=False)
    invoke("delete", "--last", "--yes", ok=False)
    invoke("delete", a, "--session", b, "--yes", ok=False)
    invoke("delete", a, ok=False)
    invoke("delete", a, tty="n\n")
    require(ids() == {a, b}, "Refusal or cancellation deleted a session")
    data("rename", "--session", a, "First session")
    require(data("move", a, "none")["projectId"] is None, "Independent session")
    require(data("status", "--session", a)["sessionId"] == a, "Status")
    print("PASS explicit selection, ambiguity, cancellation, rename, move, status", flush=True)

    command = {"schemaVersion": f.COMMAND_VERSION, "type": "message.submit",
               "commandId": "command:cli-busy", "sessionId": a, "text": "Test active deletion.",
               "pluginSelections": []}
    reply = storage.request(daemon, storage.session_path(a) + "/commands", method="POST", body=command)
    require(reply["status"] == "accepted" and blocked.wait(20), "Active fixture did not start")
    try:
        error = invoke("delete", a, "--yes", ok=False)
        require("conversation_session_active" in error, f"Host rejection missing: {error[:200]}")
        require(a in ids(), "Host refusal was bypassed")
    finally:
        release.set()
    f.wait_completed(daemon, provider, a, "active deletion")
    fork = data("fork", a)
    require(fork["sourceSessionId"] == a and fork["sessionId"] in ids(), "Fork")
    print("PASS Host active-session rejection, completion and fork", flush=True)

    invoke("delete", fork["sessionId"], tty="y\n")
    require(ids() == {a, b}, "Interactive confirmation target")
    invoke("rename", b, "Second session")
    commands = ("/help config\n/status\n/config get agent.minimalMode\n/rename Updated title\n"
                "/delete Updated title\nn\n/resume First session\n/delete Updated title\ny\n/exit\n")
    result = invoke("resume", "--last", tty=commands)
    require('"pendingApprovals"' in result and '"deleted":true' in result and '"value":false' in result,
            "Missing slash-command receipts")
    require(ids() == {a} and len(provider.requests) == 1, "Slash command was forwarded or deleted wrong target")
    require(data("delete", "First session", "--yes")["deleted"] and not ids(), "Script confirmation")
    print("PASS native terminal, slash commands, confirmed deletion and --yes", flush=True)


def main():
    with tempfile.TemporaryDirectory(prefix="achbit-cli-test-") as folder:
        root = Path(folder)
        provider = f.ProviderState(root)
        blocked, release = threading.Event(), threading.Event()

        class Provider(f.MockProviderHandler):
            def do_POST(self):
                try:
                    body = json.loads(self.rfile.read(int(self.headers["content-length"])))
                    if self.respond_to_title(body):
                        return
                    provider.requests.append(body)
                    blocked.set()
                    require(release.wait(60), "Test provider timeout")
                    self.send_response(200)
                    self.send_header("content-type", "text/event-stream")
                    self.send_header("connection", "close")
                    self.end_headers()
                    self._send_text("Local reply")
                except BaseException as error:
                    provider.record_failure(error)
                    self.close_connection = True

        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
            server.provider_state = provider
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                state = root / "state"
                f.write_configuration(state, f"http://127.0.0.1:{server.server_port}/v1",
                                      {"workbench.language": "en-US", "gui.autoUpdate": False})
                daemon = f.OwnedDaemon(state)
                try:
                    daemon.start()
                    exercise(daemon, provider, blocked, release)
                finally:
                    release.set()
                    daemon.close()
                    if os.name == "nt":
                        # Even a settings read may probe a per-root AppContainer.
                        subprocess.run([f.DAEMON_BINARY, "--workspace-sandbox-reset"],
                                       env=dict(os.environ, ACHBIT_USER_ROOT=str(state)),
                                       check=True, timeout=180, creationflags=subprocess.CREATE_NO_WINDOW)
            finally:
                server.shutdown()
                thread.join(5)


if __name__ == "__main__":
    main()
