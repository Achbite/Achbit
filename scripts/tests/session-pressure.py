#!/usr/bin/env python3
"""Opt-in local contention test. Uses the same build paths as the CLI profile."""
from __future__ import annotations

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import http.server
import importlib.util
import json
from pathlib import Path
import re
import tempfile
import threading
import time
from urllib.parse import quote

spec = importlib.util.spec_from_file_location("support", Path(__file__).with_name("support.py"))
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)
require = fixture.require
API = "/api/conversation"


class LocalModel(http.server.ThreadingHTTPServer):
    request_queue_size = 256


class Handler(fixture.MockProviderHandler):
    def do_POST(self):
        state = self.provider_state
        try:
            body = json.loads(self.rfile.read(int(self.headers["content-length"])))
            if self.respond_to_title(body):
                return
            messages = body["messages"]
            text = next(fixture.message_text(m["content"]) for m in reversed(messages) if m["role"] == "user")
            tag = re.search(r"pressurelane[0-9]+", text).group()
            require(tag in state.steps, "unknown Session")
            with state.lock:
                step = state.steps[tag]
                state.steps[tag] += 1
                if step == 0:
                    state.entered.add(tag)
                    if len(state.entered) == len(state.steps):
                        state.ready.set()
            if step == 0:
                require(state.resume.wait(60), "no concurrent progress")
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.send_header("connection", "close")
            self.end_headers()
            self.turn(tag, step, messages)
        except Exception as error:
            state.record_failure(error)
            self.close_connection = True

    def turn(self, tag, step, messages):
        # Same relative names in all workspaces. Every write is observed via
        # the next real read and verified on disk again after Host restart.
        results = {m["tool_call_id"]: fixture.tool_content(m["content"])
                   for m in messages if m["role"] == "tool"}
        batch, phase = divmod(step, 3)
        prefix = f"{tag}-{batch}"
        path = f"sample-{batch}.txt"
        if phase == 0 and batch:
            previous = f"{tag}-{batch-1}"
            for i in range(self.provider_state.reads):
                result = results[f"{previous}-read{i}"]
                require(result == previous + "-edited\n", f"{previous} lost a write or read a neighbor: {result!r}")
        if batch == self.provider_state.batches:
            self._send_text("settled-" + tag)
        elif phase == 0:
            self._send_tool_calls([(prefix + "-write", "write", {"path": path, "content": prefix + "\n"})])
        elif phase == 1:
            self._send_tool_calls([
                (prefix + "-edit", "edit", {"path": path, "edits": [{"oldText": prefix, "newText": prefix + "-edited"}]}),
                (prefix + "-shell", "bash", {"command": "printf 'local-shell-ok'"}),
            ])
        else:
            shell = results[prefix + "-shell"]
            require(shell.get("exitCode") == 0 and shell.get("stdout") == "local-shell-ok", str(shell)[:300])
            self._send_tool_calls([(prefix + f"-read{i}", "read", {"path": path})
                                   for i in range(self.provider_state.reads)])


def api(host, route, body=None, *, method=None, envelope=False):
    call = fixture.api_envelope if envelope else fixture.api_json
    return call(host.base_url, API + route, token=host.token, method=method or ("POST" if body else "GET"),
                body=body, timeout=60)


def session_path(sid):
    return "/sessions/" + quote(sid, safe="")


def verify_run(host, state, tag, sid, mode):
    deadline = time.monotonic() + 150
    while time.monotonic() < deadline:
        state.assert_healthy()
        view = api(host, session_path(sid) + "/projection")
        run = view.get("run") or {}
        if run.get("status") in ("completed", "failed", "indeterminate", "cancelled", "waiting"):
            require(run["status"] == "completed", f"{tag}: {run['status']} {view.get('terminalError')}")
            break
        time.sleep(.3)
    else:
        raise AssertionError(f"{tag} stuck on step {state.steps[tag]}")
    require(view["mode"] == mode and "settled-" + tag in json.dumps(view), f"lost result for {tag}")
    with closing(fixture.sqlite_read_only(host.config_root / "data/agent-runtime/session.sqlite3")) as db:
        rows = db.execute("SELECT event_type, payload_json FROM session_events WHERE session_id=? ORDER BY sequence",
                          (sid,)).fetchall()
    lifecycle = [kind for kind, _ in rows if kind in ("run.started", "run.runtime.released", "run.settled")]
    require(lifecycle == ["run.started", "run.runtime.released", "run.settled"], (tag, lifecycle))
    tools = [json.loads(payload)["record"] for kind, payload in rows if kind == "tool.completed"]
    expected = Counter({"fs.write": state.batches, "fs.edit": state.batches, "bash": state.batches,
                        "fs.read": state.batches * state.reads})
    require(Counter(record["toolName"] for record in tools) == expected, f"{tag} incomplete tool records")
    require(len({record["recordId"] for record in tools}) == len(tools), f"{tag} duplicate tool record")
    for record in tools:
        require(record["outcome"] == "completed", (tag, record["toolName"], record.get("error")))
    return len(tools)


def exercise(host, state, sessions):
    def submit(pair):
        tag, (sid, _) = pair
        command = {"type": "message.submit", "schemaVersion": fixture.COMMAND_VERSION,
                   "sessionId": sid, "commandId": "command:" + tag, "text": "Read and edit " + tag,
                   "filesystemReferences": [], "pluginSelections": []}
        result = api(host, session_path(sid) + "/commands", command)
        require(result["status"] == "accepted", f"{tag} rejected")

    started = time.monotonic()
    with ThreadPoolExecutor(max_workers=len(sessions)) as pool:
        list(pool.map(submit, sessions.items()))
        try:
            require(state.ready.wait(45), f"only {len(state.entered)} Sessions reached the first model request")
            counts = api(host, "/storage/overview?light=true")
            require(counts["sessions"] == len(sessions), str(counts))
            check_storage_pages(host, sessions, active=True)
        finally:
            state.resume.set()
        results = [pool.submit(verify_run, host, state, tag, sid, mode) for tag, (sid, mode) in sessions.items()]
        tools = sum(result.result() for result in results)
    require(set(state.steps.values()) == {state.batches * 3 + 1}, f"unexpected request counts {state.steps}")
    print(json.dumps(dict(sessions=len(sessions), modes=Counter(mode for _, mode in sessions.values()),
                          modelSteps=sum(state.steps.values()), tools=tools, elapsed=round(time.monotonic()-started, 3))),
          flush=True)


def check_storage_pages(host, sessions, *, active):
    listed, cursors = set(), set()
    cursor = None
    while True:
        query = {"filter": "all", "after": cursor, "light": True} if active else {
            "filter": "all", "after": cursor, "sort": "largest",
        }
        page = api(host, "/storage/sessions", query)
        for item in page["items"]:
            require(item["active"] is active, f"{item['id']} expected active={active}")
            require(item["id"] not in listed, f"duplicate session {item['id']}")
            listed.add(item["id"])
        cursor = page.get("next")
        if not cursor:
            break
        require(page["items"] and tuple(cursor) not in cursors, "storage cursor did not advance")
        cursors.add(tuple(cursor))
    require(listed == {sid for sid, _ in sessions.values()}, "paged scan lost a Session")
    return listed


def check_shared_files(state, sessions):
    for tag in sessions:
        for batch in range(state.batches):
            path = state.workspace / tag / f"sample-{batch}.txt"
            require(path.is_file(), f"shared workspace file missing for {tag}: {path.name}")
            require(path.read_text() == f"{tag}-{batch}-edited\n", f"{path.name} mismatch for {tag}")


def check_empty_stores(host):
    tables = {
        "catalog": ("session_catalog", "session_family_cleanup", "storage_private_roots",
                    "session_cleanup_directory_identity"),
        "session": ("sessions", "session_events", "session_commands"),
        "tool-record": ("tool_records",),
    }
    for store, names in tables.items():
        path = host.config_root / "data/agent-runtime" / f"{store}.sqlite3"
        with closing(fixture.sqlite_read_only(path)) as db:
            for name in names:
                require(db.execute(f"SELECT 1 FROM {name} LIMIT 1").fetchone() is None, f"orphan rows in {name}")


def after_restart(host, state, sessions):
    overview = api(host, "/storage/overview")
    require(overview["main"] == len(sessions) and overview["runs"] == len(sessions), "scan lost a Session")
    listed = check_storage_pages(host, sessions, active=False)
    for tag, (sid, mode) in sessions.items():
        verify_run(host, state, tag, sid, mode)
    check_shared_files(state, sessions)

    def remove(sid):
        return api(host, session_path(sid), method="DELETE", envelope=True)

    with ThreadPoolExecutor(max_workers=len(sessions)*3) as pool:
        pending = {sid: [pool.submit(remove, sid) for _ in range(3)] for sid in listed}
        refresh = [pool.submit(api, host, route) for _ in range(4)
                   for route in ("/catalog", "/statuses", "/storage/overview?light=true")]
        for sid, jobs in pending.items():
            replies = [job.result() for job in jobs]
            require(sum(reply["ok"] for reply in replies) == 1, (sid, [r.get("error") for r in replies]))
            for reply in replies:
                require(reply["ok"] or reply["error"] in ("session_delete_in_progress", "conversation_session_not_found"),
                        reply.get("error"))
        for job in refresh:
            job.result()
    require(not api(host, "/catalog")["sessions"], "deleted Sessions still visible")
    require(api(host, "/storage/overview")["pending"] == 0, "cleanup did not settle")
    check_empty_stores(host)
    check_shared_files(state, sessions)
    print("PASS restart, stored tools and files, storage scan, overlapping deletes and refresh", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sessions", type=int, default=8)
    parser.add_argument("--batches", type=int, default=2)
    parser.add_argument("--reads", type=int, default=6)
    args = parser.parse_args()
    require(2 <= args.sessions <= 96 and 1 <= args.batches <= 16 and 1 <= args.reads <= 24, "invalid pressure size")
    with tempfile.TemporaryDirectory(prefix="achbit-pressure-") as tmp:
        root = Path(tmp)
        state = fixture.ProviderState(root)
        state.batches, state.reads = args.batches, args.reads
        state.steps, state.entered = {}, set()
        state.lock = threading.Lock()
        state.ready, state.resume = threading.Event(), threading.Event()
        with LocalModel(("127.0.0.1", 0), Handler) as server:
            server.provider_state = state
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            host = fixture.OwnedDaemon(root / "private")
            try:
                fixture.write_configuration(host.config_root, f"http://127.0.0.1:{server.server_port}/v1", {
                    "agent.permissions.workspaceMutation": "allow", "agent.permissions.shell": "allow",
                    "agent.permissions.shellAccess": "full", "agent.permissions.networkRead": "deny",
                    "agent.subagents.enabled": False,
                })
                host.start()
                sessions = {}
                for n in range(args.sessions):
                    tag = f"pressurelane{n:03}"
                    workspace = root / tag
                    workspace.mkdir()
                    sid = fixture.create_session(host, workspace)["sessionId"]
                    mode = "full" if n % 2 else "minimal"
                    if mode == "minimal":
                        fixture.cli(host, sid, "/SimLoop")
                    state.steps[tag] = 0
                    sessions[tag] = sid, mode
                exercise(host, state, sessions)
                host.close()
                host = fixture.OwnedDaemon(root / "private")
                host.start()
                after_restart(host, state, sessions)
                state.assert_healthy()
            finally:
                state.resume.set()
                host.close()
                server.shutdown()
                thread.join(timeout=5)


if __name__ == "__main__":
    main()
