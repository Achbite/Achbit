#!/usr/bin/env python3
"""Opt-in Linux crash pressure with private Host, grants, loopback Provider and OS exit handles."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from collections import Counter
from contextlib import ExitStack, closing
import http.server
import importlib.util
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import tempfile
import threading
import time

spec = importlib.util.spec_from_file_location("support", Path(__file__).with_name("support.py"))
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)

require = fixture.require


class Provider(fixture.MockProviderHandler):
    def do_POST(self):
        state = self.provider_state
        try:
            body = json.loads(self.rfile.read(int(self.headers["content-length"])))
            if self.respond_to_title(body):
                return
            text = next(m["content"] for m in body["messages"] if m["role"] == "user")
            lane = int(re.search(r"guard-(\d+)", fixture.message_text(text)).group(1))
            with state.lock:
                state.requests.append(lane)
                turn = state.requests.count(lane)
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.send_header("connection", "close")
            self.end_headers()
            managed = lane % 2 == 0
            if turn > 1:
                # Foreground calls can also move to a managed job at the two-second deadline.
                require(turn == 2 and any(m["role"] == "tool" and "jobId" in str(m["content"])
                                          for m in body["messages"]), f"unexpected model request {lane}/{turn}")
                self._send_text("waiting for managed process")
                return
            command = (
                'trap "" HUP TERM; sleep 60 & child=$!; '
                f'printf "%s %s %s\\n" "$$" "$child" "$TMPDIR" > guard-{lane}; '
                + ('while [ ! -e finish-direct ]; do sleep .02; done; exit 7'
                   if state.direct_exit else 'wait "$child"')
            )
            args = dict(command=command, requestHostPermission="Test owned process cleanup after Host exit.")
            if lane % 4 >= 2:
                args["terminal"] = dict(stdin="test-input\n")
            if managed:
                args = dict(action="start", tool="bash", input=args)
            tool = next(t["function"]["name"] for t in body["tools"]
                        if t["function"]["parameters"].get("properties", {}).get("action", {}).get("enum")
                        == ["start", "wait", "status", "cancel"]) if managed else "bash"
            self._send_tool_calls([(f"start-{lane}", tool, args)])
        except Exception as error:
            state.record_failure(error)
            self.close_connection = True


def grant(host, state, workspace, lane, stack):
    sid = fixture.create_session(host, workspace)["sessionId"]
    fixture.cli(host, sid, '/permissions ' + json.dumps({
        'agent.permissions.shell': 'ask', 'agent.permissions.shellAccess': 'full',
    }))
    fixture.cli(host, sid, f"Start guard-{lane}", expected=5)
    state.assert_healthy()
    require(not (workspace / f"guard-{lane}").exists(), "launched before permission")
    cli = subprocess.Popen([str(fixture.CLI_BINARY), "--api", host.base_url,
                            "--no-auto-start-kernel", "--session", sid, "--plain",
                            "ask", "/reply allow-host-run"], cwd=fixture.ROOT,
                           env=fixture.shell_environment(host), stdout=subprocess.DEVNULL)
    stack.callback(close_client, cli)
    return sid, cli


def close_client(client):
    if client.poll() is None:
        client.terminate()
    client.wait(timeout=5)


def parent_pid(pid):
    line = next(line for line in Path(f"/proc/{pid}/status").read_text().splitlines() if line.startswith("PPid:"))
    return int(line.split()[1])


def track_command(stack, owner, shell, child):
    with ExitStack() as opened:
        handles = []
        for pid in (shell, child):
            fd = os.pidfd_open(pid)
            opened.callback(os.close, fd)
            handles.append(fd)
        parent = parent_pid(shell)
        require(parent_pid(child) == shell and (parent == owner or parent_pid(parent) == owner),
                "fixture lost process ownership")
        require(not select.select(handles, [], [], 0)[0], "command exited during identity check")
        opened.pop_all()
        for fd in handles:
            stack.callback(close_fixture_process, fd)
        return handles


def close_fixture_process(fd):
    try:
        if not select.select([fd], [], [], 0)[0]:
            # Never signal an integer PID from disk after a restart.
            signal.pidfd_send_signal(fd, signal.SIGKILL)
    except ProcessLookupError:
        pass
    finally:
        os.close(fd)


def remove_interrupted(host, sessions):
    root = host.config_root / "data/agent-runtime"
    with closing(fixture.sqlite_read_only(root / "session.sqlite3")) as db:
        attempts = set(db.execute("SELECT session_id,run_id,call_id,payload_json->>'attemptId' "
                                  "FROM session_events WHERE event_type='tool.requested'"))
    with closing(fixture.sqlite_read_only(root / "tool-record.sqlite3")) as db:
        jobs = dict((row[:4], row[4]) for row in db.execute(
            "SELECT session_id,run_id,call_id,attempt_id,record_json->>'$.output.job.jobId' "
            "FROM tool_records WHERE record_json->>'$.output.job.status'='active'"))
    # Every lane has independent proof of launch from both pidfds. Managed
    # starts may commit tool.completed without a separate tool.started event.
    require(Counter(row[0] for row in attempts) == Counter(sessions), "fixture lost a launch identity")
    require(len(jobs) >= (len(sessions) + 1) // 2, "fixture missed a managed start")
    expected = {(*identity, jobs.get(identity, ""),
                 "process_unconfirmed")
                for identity in attempts}

    def delete(session):
        return fixture.api_envelope(host.base_url, f"/api/conversation/sessions/{session}",
                                    token=host.token, method="DELETE", timeout=45)
    with ThreadPoolExecutor(max_workers=len(sessions) * 2) as pool:
        requests = {sid: [pool.submit(delete, sid) for _ in range(2)] for sid in sessions}
        for pair in requests.values():
            replies = [item.result() for item in pair]
            require(sum(r["ok"] for r in replies) == 1, replies)
            require(all(r["ok"] or r["error"] in ("session_delete_in_progress", "conversation_session_not_found")
                        for r in replies), replies)
    return expected


def verify_cold_delete(host, expected, restart):
    root = host.config_root / "data/agent-runtime"
    for name, tables in [("catalog", ["session_catalog", "session_family_cleanup"]),
                         ("session", ["sessions", "session_events", "session_commands"]),
                         ("tool-record", ["tool_records"])]:
        with closing(fixture.sqlite_read_only(root / f"{name}.sqlite3")) as db:
            for table in tables:
                require(db.execute(f"SELECT 1 FROM {table} LIMIT 1").fetchone() is None, table)
    with closing(fixture.sqlite_read_only(root / "tool-record.sqlite3")) as db:
        cursor = db.execute("SELECT * FROM unconfirmed_runtime_resources")
        require([c[0] for c in cursor.description] ==
                ["session_id", "run_id", "call_id", "attempt_id", "job_id", "reason"],
                "retained data beyond ownership and reason")
        observed = set(cursor)
        require(observed == expected, (expected - observed, observed - expected))
    print(dict(restartAfterDeletion=restart, emptyHistory=True,
               unconfirmed=dict(Counter(r[-1] for r in observed))), flush=True)


def exercise(root, state, server, size):
    workspace = root / "workspace"
    with ExitStack() as stack:
        host = fixture.OwnedDaemon(root / "user")
        fixture.write_configuration(host.config_root, f"http://127.0.0.1:{server.server_port}/v1", {})
        stack.callback(host.close)
        host.start()
        neighbor = subprocess.Popen(["sleep", "60"], start_new_session=True)
        stack.callback(close_client, neighbor)
        with ThreadPoolExecutor(max_workers=size) as pool:
            results = list(pool.map(lambda lane: grant(host, state, workspace, lane, stack), range(size)))
        handles = []
        scratch = []
        for lane, (_, cli) in enumerate(results):
            marker = workspace / f"guard-{lane}"
            def read_marker():
                state.assert_healthy()
                require(cli.poll() is None, f"lane {lane} already exited")
                return marker.read_text() if marker.exists() else None
            shell, child, tmp = fixture.wait_until(read_marker, 12, "command did not start").strip().split()
            handles.extend(track_command(stack, host.process.pid, int(shell), int(child)))
            scratch.append(Path(tmp))
        require(len(set(scratch)) == size and all(path.is_dir() for path in scratch), "no private scratch")
        fixture.wait_until(lambda: all(state.requests.count(lane) == 2 for lane in range(0, size, 2)),
                           10, "managed job not published")
        state.assert_healthy()
        require(neighbor.poll() is None, "neighbor did not start")
        require(not select.select(handles, [], [], 0)[0], "process exited before crash")
        try:
            if state.direct_exit:
                host.process.send_signal(signal.SIGSTOP)
                status = Path(f"/proc/{host.process.pid}/status")
                fixture.wait_until(lambda: "stopped" in status.read_text(), 3, "Host still running")
                (workspace / "finish-direct").touch()
                fixture.wait_until(lambda: len(select.select(handles[::2], [], [], 0)[0]) == size,
                                   5, "not all direct commands exited")
                # No Host thread can reap the process group in this interval.
                fixture.wait_until(lambda: len(select.select(handles, [], [], 0)[0]) == len(handles),
                                   3, "direct exit left a descendant awaiting Host cleanup")
        finally:
            host.process.kill()
            host.process.wait(timeout=5)
        requests_before_restart = list(state.requests)
        restarted = fixture.OwnedDaemon(host.config_root)
        stack.callback(restarted.close)
        restarted.start()
        deadline = time.monotonic() + 3
        pending = set(handles)
        while pending and time.monotonic() < deadline:
            pending.difference_update(select.select(list(pending), [], [], .1)[0])
        left = sum(path.exists() for path in scratch)
        with closing(fixture.sqlite_read_only(host.config_root / 'data/agent-runtime/session.sqlite3')) as db:
            events = dict(db.execute('SELECT event_type,count(*) FROM session_events GROUP BY event_type'))
        print(dict(sessions=size, directExit=state.direct_exit, runningAfterRestart=len(pending), scratchAfterRestart=left,
                   started=events.get('run.started'), released=events.get('run.runtime.released', 0)), flush=True)
        require(neighbor.poll() is None, "unrelated group interrupted")
        require(not pending and not left, "Host exit left a live Shell, descendant or original scratch")
        require(events['run.started'] == size and not events.get('run.runtime.released'), "replayed or invented release")
        expected = remove_interrupted(restarted, [sid for sid, _ in results])
        verify_cold_delete(restarted, expected, 0)
        restarted.shutdown()
        for restart in (1, 2):
            recovered = fixture.OwnedDaemon(host.config_root)
            stack.callback(recovered.close)
            recovered.start()
            verify_cold_delete(recovered, expected, restart)
            recovered.shutdown()
        require(neighbor.poll() is None, "unrelated group interrupted after deletion")
        state.assert_healthy()
        require(state.requests == requests_before_restart, "unexpected Provider request after Host restart")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sessions', type=int, default=4)
    parser.add_argument("--direct-exit", action="store_true", help="Pause Host, exit Shell leaving its child")
    args = parser.parse_args()
    require(1 <= args.sessions <= 48, "unsupported pressure size")
    with tempfile.TemporaryDirectory(prefix="achbit-guard-") as tmp:
        root = Path(tmp)
        workspace = root / "workspace"
        workspace.mkdir()
        state = fixture.ProviderState(workspace)
        state.lock = threading.Lock()
        state.direct_exit = args.direct_exit
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
            server.provider_state = state
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                exercise(root, state, server, args.sessions)
            finally:
                server.shutdown()
                thread.join(timeout=3)


if __name__ == "__main__":
    main()
