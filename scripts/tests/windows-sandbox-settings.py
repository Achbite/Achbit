#!/usr/bin/env python3
"""Exercise the native sandbox preference in a fresh normal or Debug Windows Host."""
import argparse
from contextlib import closing
import http.server
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import urllib.parse


KEY = 'agent.windows.sandbox'
LPAC, MXC = 'windows-lpac', 'windows-mxc'


def check(condition, reason):
    if not condition:
        raise AssertionError(reason)


def setup(package, commit):
    build = json.loads((package / 'BUILDINFO.json').read_text(encoding='utf-8'))
    debug = build['buildKind'] == 'debug'
    check(build['platform'] == 'win64' and build['sourceCommit'] == commit
          and build['debugControl'] is debug, 'unexpected Windows build')
    if not debug:
        check(not (package / 'libexec/workspace-msys2').exists()
              and not (package / 'session-core/dist/debug').exists(), 'private runtime leaked')
    for key in list(os.environ):
        if key.upper().startswith(('ACHBIT_', 'WEBVIEW2_', 'OTEL_', 'GIT_CONFIG_', 'NODE_OPTIONS')):
            del os.environ[key]
    os.environ.update(ACHBIT_RUNTIME_DIR=str(package), ACHBIT_E2E_DAEMON=str(package/'achbit-kernel.exe'),
                      ACHBIT_E2E_CLI=str(package/'achbit-cli.exe'), ACHBIT_E2E_TUI=str(package/'achbit-tui.exe'),
                      ACHBIT_E2E_SESSION_BRIDGE=str(package/'session-core/dist/sessionServiceBridge.js'),
                      ACHBIT_E2E_NODE=str(package/'node/bin/node.exe'))
    if not debug:
        # Neither Debug backend pinning nor a Debug proxy is a production setting.
        os.environ.update(ACHBIT_DEBUG_WINDOWS_SANDBOX='invalid', ACHBIT_DEBUG_MXC_PROXY='invalid')
    spec = importlib.util.spec_from_file_location('fixtures', Path(__file__).with_name('support.py'))
    f = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(f)
    return f, debug


def exercise(f, root, debug):
    workspace = root / 'project'
    workspace.mkdir()
    state = root / 'state'
    model = f.ProviderState(workspace)

    class Provider(f.MockProviderHandler):
        @property
        def provider_state(self):
            return model

        def do_POST(self):
            try:
                request = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(request):
                    return
                n, names, _ = model.inspect(request)
                self.send_response(200)
                self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close')
                self.end_headers()
                if n == 1:
                    self._send_tool_calls([('sandbox', names['bash'], {'command': 'Write-Output sandbox-ok'})])
                else:
                    self._send_text('Done.')
            except BaseException as exc:
                model.record_failure(exc)
                self.close_connection = True

    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            f.write_configuration(state, f'http://127.0.0.1:{server.server_port}/v1', {
                'gui.autoUpdate': False, 'agent.windows.shell': 'powershell7',
                'agent.permissions.shellAccess': 'workspace', 'agent.permissions.networkRead': 'deny',
                'agent.permissions.shell': 'ask', 'agent.permissions.workspaceMutation': 'plan'})
            for step in range(3 if debug else 2):
                if step == 2:
                    os.environ['ACHBIT_DEBUG_WINDOWS_SANDBOX'] = MXC
                host = f.OwnedDaemon(state)
                try:
                    host.start()
                    url = '/api/user-settings'

                    def read(expected, selected=True):
                        view = f.api_json(host.base_url, url, token=host.token, timeout=30)
                        env = view['environment']
                        check(view['settings'][KEY] == expected, 'saved preference mismatch')
                        check(bool(env.get('windowsSandboxSelectable')) == selected, 'selector visibility')
                        actual = expected if selected else MXC
                        check(env['workspaceSandbox']['backend'] == actual, 'native selection mismatch')

                    def change(value):
                        reply = f.api_json(host.base_url, url, token=host.token, method='PATCH',
                                           body={'patches': {KEY: value}}, timeout=30)
                        check(reply['activation'] == 'nextRun' and KEY in reply['changedKeys'], 'unexpected activation')
                        read(value)

                    if step == 0:
                        read(LPAC)
                        bad = f.api_envelope(host.base_url, url, token=host.token, method='PATCH',
                                             body={'patches': {KEY: 'unsupported'}}, timeout=30)
                        check(bad['ok'] is False, 'invalid backend accepted')
                        read(LPAC)
                        change(MXC)
                    elif step == 1:
                        read(MXC)
                        sid = f.create_session(host, workspace)['sessionId']
                        path = '/api/conversation/sessions/' + urllib.parse.quote(sid, safe='') + '/commands'
                        reply = f.api_json(host.base_url, path, token=host.token, method='POST', body={
                            'schemaVersion': f.COMMAND_VERSION, 'type': 'message.submit', 'commandId': 'command:sandbox',
                            'sessionId': sid, 'text': 'Check the selected workspace sandbox.', 'pluginSelections': []})
                        check(reply['status'] == 'accepted', 'fixture not accepted')
                        f.wait_completed(host, model, sid, 'sandbox')
                        with closing(f.sqlite_read_only(state / 'data/agent-runtime/session.sqlite3')) as db:
                            output = [json.loads(p) for p, in db.execute(
                                "SELECT payload_json FROM session_events WHERE session_id=? AND event_type IN "
                                "('tool.completed','process.updated') ORDER BY sequence", (sid,))]
                        results = [p.get('record', {}).get('output') or p.get('job', {}).get('result') for p in output]
                        actual = [v for v in results if v and 'exitCode' in v]
                        check(len(actual) == 1 and actual[0]['exitCode'] == 0
                              and 'sandbox-ok' in actual[0]['stdout'], 'missing native shell result')
                        facts = actual[0]['details']['sandbox']
                        check(facts['actualBackend'] == MXC == facts['selectedBackend']
                              and facts['networkGranted'] is False, 'selection did not reach native execution')
                        change(LPAC)
                    else:
                        read(LPAC, selected=False)
                    print('PASS', 'debug' if debug else 'normal', ('default-invalid-save', 'restart-execute-reset',
                          'debug-pin')[step], flush=True)
                finally:
                    host.close()
        finally:
            server.shutdown()
            thread.join(5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True, type=Path)
    parser.add_argument('--commit', required=True)
    args = parser.parse_args()
    check(sys.platform == 'win32', 'Windows only')
    f, debug = setup(args.artifact.resolve(strict=True), args.commit)
    root = Path(tempfile.mkdtemp(prefix='achbit-win-smoke-', dir=Path(os.environ['LOCALAPPDATA'])/'Temp'))
    print('QA_ROOT=' + str(root), flush=True)
    os.environ.update(TEMP=str(root), TMP=str(root))
    try:
        exercise(f, root, debug)
    finally:
        subprocess.run([os.environ['ACHBIT_E2E_DAEMON'], '--workspace-sandbox-reset'],
                       env=dict(os.environ, ACHBIT_USER_ROOT=str(root / 'state')),
                       timeout=180, check=True, creationflags=subprocess.CREATE_NO_WINDOW)


if __name__ == '__main__':
    main()
