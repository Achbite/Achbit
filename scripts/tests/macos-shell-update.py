#!/usr/bin/env python3
"""Run real CLI Shell turns across a macOS App swap with a local Provider."""
import argparse
from contextlib import closing
import ctypes
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading


def verify(root, source, replacement):
    app, swap = root / 'Achbit.app', root / 'next.app'
    for bundle, destination in [(source, app), (replacement, swap)]:
        subprocess.run(['/bin/cp', '-ac', bundle, destination], check=True)
    state, workspace = root / 'profile', root / 'workspace'
    workspace.mkdir()
    runtime, native = app / 'Contents/Resources', app / 'Contents/MacOS'
    for key in list(os.environ):
        if key.startswith('ACHBIT_') or key.lower() in ('http_proxy', 'https_proxy', 'all_proxy'):
            del os.environ[key]
    os.environ.update(ACHBIT_E2E_CLI=str(native / 'achbit-cli'), ACHBIT_E2E_DAEMON=str(native / 'achbit-kernel'),
                      ACHBIT_E2E_TUI=str(native / 'achbit-tui'), ACHBIT_RUNTIME_DIR=str(runtime),
                      ACHBIT_E2E_NODE=str(runtime / 'node/bin/node'), NO_PROXY='127.0.0.1,localhost',
                      ACHBIT_USER_ROOT=str(state), ACHBIT_LLM_API_KEY='local-fixture',
                      ACHBIT_E2E_SESSION_BRIDGE=str(runtime / 'session-core/dist/sessionServiceBridge.js'))
    import support as fixture

    class Provider(fixture.MockProviderHandler):
        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body):
                    return
                self.send_response(200)
                self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close')
                self.end_headers()
                replies = [m for m in body['messages'] if m['role'] == 'tool']
                if not replies:
                    shell = next(t['function'] for t in body['tools']
                                 if {'requestHostPermission', 'command'} <=
                                 t['function']['parameters'].get('properties', {}).keys())
                    self._send_tool_calls([('swap-' + self.server.label, shell['name'],
                                            {'command': 'echo ' + self.server.label})])
                else:
                    reply, = replies
                    self.server.wire = reply['content']
                    self._send_text('Shell result received.')
            except BaseException as error:
                self.provider_state.record_failure(error)
                self.close_connection = True

    runtime_data = state / 'data/agent-runtime'
    link = runtime_data / 'shell-owner.image'

    def check(daemon, label):
        server.wire, server.label = None, label
        sid = fixture.create_session(daemon, workspace)['sessionId']
        answer = fixture.cli(daemon, sid, 'Run the local Shell fixture once and report the result.')
        server.provider_state.assert_healthy()
        assert 'Shell result received.' in answer.stdout, answer.stdout
        assert fixture.projection(daemon, sid)['run']['status'] == 'completed'
        with closing(fixture.sqlite_read_only(runtime_data / 'session.sqlite3')) as db:
            row, = db.execute("SELECT payload_json FROM session_events WHERE session_id=? AND event_type='tool.completed'",
                              (sid,)).fetchall()
            record = json.loads(row[0])['record']
        out = record.get('output') or {}
        print(label, 'Host', daemon.process.pid, record['outcome'], out.get('executionScope'),
              out.get('exitCode'), repr(out.get('stdout')), record.get('error'), flush=True)
        assert record['outcome'] == 'completed', record.get('error')
        assert out['executionScope'] == 'workspace' and out['exitCode'] == 0
        assert out['stdout'].strip() == label and label in server.wire

    def run(replace):
        daemon = fixture.OwnedDaemon(state)
        try:
            daemon.start()
            if replace:
                check(daemon, 'before-update')
                original = fixture.DAEMON_BINARY.stat()
                libc = ctypes.CDLL(None, use_errno=True)
                if libc.renamex_np(bytes(app), bytes(swap), 2) != 0:  # RENAME_SWAP
                    raise OSError(ctypes.get_errno(), 'Cannot exchange test Apps')
                shutil.rmtree(swap)
                assert not os.path.samestat(original, fixture.DAEMON_BINARY.stat())
                check(daemon, 'after-update')
                assert os.path.samestat(original, link.stat())
            else:
                check(daemon, 'after-restart')
                assert link.samefile(fixture.DAEMON_BINARY)
        finally:
            try:
                if daemon.process and daemon.process.poll() is None:
                    try:
                        daemon.shutdown()
                    finally:
                        daemon.terminate_group()
            finally:
                daemon.log_file.close()
        assert not link.exists(), 'Retained kernel outlived its Host'

    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider) as server:
        server.provider_state = fixture.ProviderState(workspace)
        fixture.write_configuration(state, f'http://127.0.0.1:{server.server_port}/v1', {
            'agent.minimalMode': False, 'gui.autoUpdate': False, 'agent.permissions.shell': 'allow',
            'agent.permissions.shellAccess': 'workspace', 'agent.permissions.workspaceMutation': 'allow'})
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            run(True)
            # Model an interrupted Host that left its previous image behind.
            shutil.copyfile(fixture.DAEMON_BINARY, link)
            run(False)
        finally:
            server.shutdown()
            thread.join(3)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', required=True, type=Path)
    parser.add_argument('--replacement', type=Path, help='Another compatible fixed App, defaults to a fresh clone.')
    args = parser.parse_args()
    if not __debug__ or sys.platform != 'darwin' or os.geteuid() == 0:
        parser.error('Use a non-root macOS account and Python without -O.')
    with tempfile.TemporaryDirectory(prefix='achbit-shell-swap-') as scratch:
        verify(Path(scratch).resolve(), args.app.resolve(strict=True), (args.replacement or args.app).resolve(strict=True))
    print('PASS macOS Shell before update, after update and after Host restart')
