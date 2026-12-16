#!/usr/bin/env python3
"""Verify Windows Shell ownership across kernel file replacement, update abort and restart.

Run with --artifact PATH_TO_WIN64. Only the disposable runtime is changed.
No installer, desktop control, network provider or production user root is used.
"""
import argparse
import http.server
import json
import os
import shutil
import sys
import tempfile
import threading
from contextlib import closing
from pathlib import Path


def verify(root, package):
    runtime = root / 'win64'
    shutil.copytree(package, runtime)
    state, workspace, tmp = root / 'state', root / 'project', root / 'tmp'
    workspace.mkdir()
    tmp.mkdir()
    kernel = runtime / 'achbit-kernel.exe'
    for key in list(os.environ):
        if key.upper().startswith(('ACHBIT_', 'GIT_', 'WEBVIEW2_', 'OTEL_')) or key.lower() in (
                'http_proxy', 'https_proxy', 'all_proxy', 'node_options'):
            del os.environ[key]
    os.environ.update(
        ACHBIT_RUNTIME_DIR=str(runtime), ACHBIT_USER_ROOT=str(state),
        ACHBIT_E2E_DAEMON=str(kernel), ACHBIT_E2E_CLI=str(runtime / 'achbit-cli.exe'),
        ACHBIT_E2E_TUI=str(runtime / 'achbit-tui.exe'), ACHBIT_E2E_NODE=str(runtime / 'node/bin/node.exe'),
        ACHBIT_E2E_SESSION_BRIDGE=str(runtime / 'session-core/dist/sessionServiceBridge.js'),
        ACHBIT_LLM_API_KEY='loopback-fixture', TEMP=str(tmp), TMP=str(tmp), NO_PROXY='localhost,127.0.0.1',
    )
    # The support module reads the runtime paths at import time.
    import support as f
    f.ROOT = workspace

    class Provider(f.MockProviderHandler):
        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body):
                    return
                n, names, results = self.provider_state.inspect(body)
                self.send_response(200)
                self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close')
                self.end_headers()
                if n == 1:
                    self._send_tool_calls([('shell', names['bash'], {'command': self.server.command, 'timeout': 45})])
                else:
                    assert n < 6 and 'shell' in results
                    if results['shell'].get('status') == 'active':
                        self.server.running.set()
                    self._send_text('shell-received')
            except BaseException as error:
                self.provider_state.record_failure(error)
                self.close_connection = True

    def update(action, **args):
        return f.api_json(host.base_url, '/api/host/update', token=host.token, method='POST',
                          body=dict(action=action, expectedIdentity=host.identity, **args), timeout=90)

    def submit(label, command):
        server.provider_state = f.ProviderState(workspace)
        server.command = command
        server.running = threading.Event()
        session = f.create_session(host, workspace)['sessionId']
        # Prepare deliberately stops admitting external projection requests.
        # Submit once and observe settlement only after abort restores admission.
        reply = f.api_json(host.base_url, f'/api/conversation/sessions/{session}/commands',
                           token=host.token, method='POST', timeout=15, body={
                               'schemaVersion': f.COMMAND_VERSION, 'type': 'message.submit',
                               'commandId': 'command:' + label, 'sessionId': session,
                               'text': 'Run the local Shell check: ' + label,
                               'filesystemReferences': [], 'pluginSelections': []})
        assert reply['status'] == 'accepted'
        return session

    def check(label, session):
        f.wait_completed(host, server.provider_state, session, label)
        with closing(f.sqlite_read_only(state / 'data/agent-runtime/session.sqlite3')) as db:
            events = [(kind, json.loads(payload)) for kind, payload in db.execute(
                'SELECT event_type,payload_json FROM session_events WHERE session_id=? ORDER BY sequence', (session,))]
        record, = [p['record'] for kind, p in events if kind == 'tool.completed']
        assert record['outcome'] == 'completed', record.get('error')
        result = record['output']
        if job := result.get('job'):
            terminal = [p['job'] for kind, p in events if kind == 'process.updated'
                        and p['job']['jobId'] == job['jobId'] and p['job']['status'] != 'active']
            assert terminal, f'{label}: missing terminal process receipt'
            result = terminal[-1]['result']
        assert result['executionScope'] == 'workspace' and result['exitCode'] == 0
        assert result['stdout'].strip() == label, result.get('stderr')
        assert result['details']['sandbox']['processReaped'] is True
        print('PASS', label, 'Host', host.process.pid, 'exit 0, process reaped', flush=True)

    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider) as server:
        f.write_configuration(state, f'http://127.0.0.1:{server.server_port}/v1', {
            'agent.windows.shell': 'powershell7', 'agent.permissions.shell': 'allow',
            'agent.permissions.shellAccess': 'workspace', 'agent.permissions.workspaceMutation': 'allow',
            'agent.permissions.networkRead': 'deny', 'gui.autoUpdate': False})
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        host = f.OwnedDaemon(state)
        try:
            host.start()
            check('before', submit('before', "Write-Output 'before'"))
            run = submit('across-update', """while (-not [IO.File]::Exists((Join-Path $PWD 'continue'))) {
    Start-Sleep -Milliseconds 30
}
Write-Output 'across-update'""")
            try:
                assert server.running.wait(20), 'PowerShell did not report a running job'
                server.provider_state.assert_healthy()
                assert update('status')['active'] is True
                assert update('prepare')['prepared'] is False
                assert update('prepare', manual=True)['reason'] == 'tasks'
                prepared = update('prepare', manual=True, confirmed=True)
                assert prepared['prepared'] is True
                assert update('abort', token=prepared['token'])['aborted'] is True
                print('PASS busy Host, manual confirmation and reversible preparation', flush=True)
                # Windows runs PowerShell under its own Job Object, not through a
                # second launch of the kernel at its original installation path.
                previous = kernel.with_suffix('.old')
                kernel.rename(previous)
                shutil.copyfile(package / kernel.name, kernel)
                assert not previous.samefile(kernel)
            finally:
                (workspace / 'continue').touch()
            check('across-update', run)
            check('after-replacement', submit('after-replacement', "Write-Output 'after-replacement'"))
            assert update('status')['active'] is False
            prepared = update('prepare', manual=True)
            assert prepared['prepared'] is True
            receipt = update('commit', token=prepared['token'])
            assert receipt['identity'] == host.identity and receipt['cleanupComplete'] is True
            assert host.process.wait(timeout=12) == 0
            previous.unlink()
            host.close()
            host = f.OwnedDaemon(state)
            host.start()
            check('after-restart', submit('after-restart', "Write-Output 'after-restart'"))
        finally:
            try:
                host.close()
            finally:
                server.shutdown()
                thread.join(5)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', type=Path, required=True)
    args = parser.parse_args()
    if sys.platform != 'win32' or not __debug__:
        parser.error('Use Windows Python without -O')
    package = args.artifact.resolve(strict=True)
    assert json.loads((package / 'BUILDINFO.json').read_bytes())['platform'] == 'win64'
    temp = Path(os.environ['LOCALAPPDATA']) / 'Temp'
    with tempfile.TemporaryDirectory(prefix='ab-shell-update-', dir=temp) as scratch:
        verify(Path(scratch).resolve(), package)
