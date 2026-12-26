#!/usr/bin/env python3
"""Exercise the bundled GitHub connection wait in an isolated, signed-out Host."""
from contextlib import closing
import http.server
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading

spec = importlib.util.spec_from_file_location("support", Path(__file__).with_name("support.py"))
h = importlib.util.module_from_spec(spec)
spec.loader.exec_module(h)


class Provider(h.MockProviderHandler):
    def do_POST(self):
        try:
            body = json.loads(self.rfile.read(int(self.headers["content-length"])))
            if self.respond_to_title(body):
                return
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.send_header("connection", "close")
            self.end_headers()
            if any(m.get("tool_call_id") == "github" for m in body["messages"]):
                self._send_text("Observed final tool outcome.")
                return
            args = self.provider_state.args
            tool = next(t["function"] for t in body["tools"]
                        if set(t["function"]["parameters"].get("required", [])) == set(args)
                        and (args or list(t["function"]["parameters"]["properties"]) == ["requireAuthentication"]))
            self._send_tool_calls([("github", tool["name"], args)])
        except Exception as error:
            self.provider_state.record_failure(error)
            self.close_connection = True


def scenario(host, workspace, state, mode):
    sid = h.create_session(host, workspace)["sessionId"]

    def events():
        with closing(h.sqlite_read_only(host.config_root / "data/agent-runtime/session.sqlite3")) as db:
            return [(kind, json.loads(payload)) for kind, payload in db.execute(
                "SELECT event_type,payload_json FROM session_events WHERE session_id=? ORDER BY sequence", (sid,))]

    def check_process_exit():
        with closing(h.sqlite_read_only(host.config_root / "data/agent-runtime/tool-record.sqlite3")) as db:
            active = db.execute("SELECT count(*) FROM unconfirmed_runtime_resources WHERE session_id=?", (sid,)).fetchone()[0]
            h.require(active == 0, "GitHub process ownership was not released")

    def command(kind, **params):
        reply = h.api_json(host.base_url, f"/api/conversation/sessions/{sid}/commands", method="POST", token=host.token,
                           body={"type": kind, "schemaVersion": h.COMMAND_VERSION, "sessionId": sid,
                                 "commandId": f"command:{kind}-{len(events())}", **params})
        h.require(reply["status"] == "accepted", str(reply))

    def respond(gate, decision):
        command("approval.respond", runId=gate["runId"], callId=gate["callId"],
                approvalId=gate["approvalId"], decision=decision)

    if mode == "prior":
        command("session.permissions.set", patches={"agent.permissions.networkRead": "ask"})
    state.args = {} if mode == "status" else {"repository": "fixture/project", "jobId": 1}
    if mode == "write":
        state.args = {"repository": "fixture/project", "account": "fixture", "title": "Draft", "body": "Offline test"}
    result = subprocess.run([str(h.CLI_BINARY), "--api", host.base_url, "--no-auto-start-kernel", "--session", sid,
                             "--plugin", "plugin://github@first-party", "--plain", "ask", "Check GitHub."],
                            cwd=h.ROOT, env=h.shell_environment(host), capture_output=True, text=True, timeout=25)
    state.assert_healthy()
    h.require(result.returncode == (0 if mode == "status" else 5), result.stdout + result.stderr)
    gate = h.projection(host, sid)["pendingApproval"]
    if mode in ("prior", "write"):
        if mode == "write":
            h.require(gate["preview"]["operation"]["toolName"] == "github.issue.create"
                      and gate["preview"]["approvalReviewer"] == "user", "Missing manual write approval")
        respond(gate, "allow")
        gate = h.wait_until(lambda: (p if (p := h.projection(host, sid)["pendingApproval"])
                                     and p["preview"].get("revalidation") else None), 8, "No revalidation")
        grant = next(p for k, p in events() if k == "approval.resolved")
        h.require(gate["preview"]["revalidation"] == {
            "authorityId": grant["authorityId"], "reason": "githubAuthentication"}, "Lost the prior approval")
    cancelled = mode in ("cancel", "write", "restart")
    if mode != "status":
        check_process_exit()
        h.require(gate["preview"]["reviewPolicy"].get("githubConnection") is True, "No connection gate")
        h.require(not any(k == "tool.started" for k, _ in events()), "Login wait recorded as execution")
        if mode == "policy":
            command("session.permissions.set", patches={"agent.permissions.shell": "allow"})
        if mode == "restart":
            host.terminate_group()
            host.start()
        if cancelled:
            command("run.cancel", runId=gate["runId"])
        elif mode == "forbid":
            command("session.permissions.set", patches={"agent.permissions.networkRead": "deny"})
        else:
            respond(gate, "deny" if mode in ("deny", "policy") else "allow")
    h.wait_until(lambda: any(k == "run.settled" for k, _ in events()), 10, "Run did not settle")
    state.assert_healthy()
    check_process_exit()
    history = events()
    kinds = [k for k, _ in history]
    tools = [k for k in kinds if k.startswith("tool.")]
    expected = ["tool.requested"]
    if mode in ("status", "retry", "prior"):
        expected.append("tool.started")
    expected.append("tool.not-executed" if cancelled else "tool.completed")
    h.require(tools == expected, tools)
    h.require(kinds.count("approval.requested") == {"status": 0, "prior": 2, "write": 2}.get(mode, 1), kinds)
    h.require(kinds.count("run.runtime.released") == kinds.count("run.settled") == 1
              and "run.failure.recorded" not in kinds, kinds)
    if not cancelled:
        record = next(p["record"] for k, p in history if k == "tool.completed")
        if mode in ("retry", "prior"):
            h.require(record["error"]["code"] == "github_auth_required", record)
        outcome = {"status": "completed", "retry": "failed", "prior": "failed"}.get(mode, "denied")
        h.require(record["outcome"] == outcome, record)
    else:
        h.require(h.projection(host, sid)["run"]["status"] == "cancelled", kinds)
    print(f"[github-connection-cli] PASS {mode} {tools}, one runtime release", flush=True)


def main():
    os.environ.pop("ACHBIT_GITHUB_TOKEN", None)
    with tempfile.TemporaryDirectory(prefix="achbit-github-") as temp, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        root = Path(temp).resolve()
        workspace = root / "project"
        workspace.mkdir()
        host = h.OwnedDaemon(root / "config")
        server.provider_state = h.ProviderState(workspace)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            h.write_configuration(host.config_root, f"http://127.0.0.1:{server.server_port}/v1", {"agent.permissions.networkRead": "allow"})
            host.start()
            for mode in ("cancel", "deny", "retry", "prior", "policy", "forbid", "status", "write", "restart"):
                scenario(host, workspace, server.provider_state, mode)
        finally:
            host.close()
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
