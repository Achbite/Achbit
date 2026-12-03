#!/usr/bin/env python3
"""Check folded and legacy Host Shell history in the packaged macOS Debug GUI.

python3 scripts/tests/macos-host-history-debug.py --artifact bin/debug/macos-arm64 --work-root NEW_DIR

Both commands run in a private workspace. After a confirmed shutdown, the fixture
changes one private failed record to the historical scratch-failure wire format.
"""
import argparse
from contextlib import closing
import http.server
import importlib.util
import json
import os
import shutil
from pathlib import Path
import sqlite3
import subprocess
import sys
import threading
from types import SimpleNamespace
import urllib.request


def replay_state(source, target, sid, cid):
    """Build disposable archive databases with the old receipt at first insertion."""
    runtime = Path('data/agent-runtime')
    shutil.copytree(source / 'config', target / 'config')
    (target / runtime).mkdir(parents=True)
    session_db = 'session.sqlite3'
    tools_db = 'tool-record.sqlite3'
    def connect_source(name):
        return sqlite3.connect((source / runtime / name).as_uri() + '?mode=ro', uri=True)
    # The sidebar resolves archived sessions through the separate workspace catalog.
    with closing(connect_source('catalog.sqlite3')) as before, closing(sqlite3.connect(target / runtime / 'catalog.sqlite3')) as after:
        before.backup(after)
    with closing(connect_source(session_db)) as db:
        sequence, raw = db.execute(
            "SELECT sequence,payload_json FROM session_events WHERE session_id=? AND call_id=? AND event_type='tool.completed'",
            (sid, cid)).fetchone()
    payload = json.loads(raw)
    def historical(record):
        original = record['output']
        assert record['outcome'] == 'failed' and original['exitCode'] == 7
        assert original['details'].pop('host')['tempCleanup'] == 'removed'
        if not original['details']:
            del original['details']
        inner = dict(invocationId=record['attemptId'], outcome=record['outcome'], output=original, error=record['error'])
        record['output'] = {'stage': 'execution', 'details': {'executionResult': inner}}
        record['error'] = {'code': 'shell_cleanup_failed', 'message': 'Historical fixture scratch removal failed.'}
        return original['durationMs']
    duration = historical(payload['record'])
    with closing(connect_source(tools_db)) as db:
        raw, = db.execute('SELECT record_json FROM tool_records WHERE session_id=? AND call_id=?', (sid, cid)).fetchone()
    record = json.loads(raw)
    assert historical(record) == duration and record['recordId'] == payload['record']['recordId']
    changed = {session_db: ('session_events', 'payload_json', 'session_id=? AND sequence=?', (sid, sequence), json.dumps(payload)),
               tools_db: ('tool_records', 'record_json', 'session_id=? AND call_id=?', (sid, cid), json.dumps(record))}
    for name, (table, column, condition, key, value) in changed.items():
        with closing(connect_source(name)) as original, closing(sqlite3.connect(target / runtime / name)) as replay, replay:
            # Install the exact tables, indices, and triggers, including the immutable-record trigger.
            objects = original.execute("SELECT type,name,sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' "
                                       "AND sql IS NOT NULL ORDER BY type != 'table', rowid").fetchall()
            for _, _, sql in objects:
                replay.execute(sql)
            replay.execute('ATTACH DATABASE ? AS seed', ((source / runtime / name).as_uri() + '?mode=ro',))
            for kind, dest, _ in objects:
                if kind != 'table':
                    continue
                columns = [r[1] for r in original.execute(f'PRAGMA table_info("{dest}")')]
                names = ','.join(f'"{c}"' for c in columns)
                values = ','.join(f'CASE WHEN {condition} THEN ? ELSE "{c}" END' if dest == table and c == column
                                  else f'"{c}"' for c in columns)
                replay.execute(f'INSERT INTO main."{dest}" ({names}) SELECT {values} FROM seed."{dest}"',
                               (*key, value) if dest == table else ())
            version, = original.execute('PRAGMA user_version').fetchone()
            replay.execute(f'PRAGMA user_version={int(version)}')
            assert replay.execute('PRAGMA integrity_check').fetchone() == ('ok',)
    return duration


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True, type=Path)
    parser.add_argument('--work-root', required=True, type=Path)
    args = parser.parse_args()
    if sys.platform != 'darwin' or not __debug__:
        parser.error('Use macOS and ordinary Python (without -O).')
    package, root = args.artifact.resolve(), args.work_root.resolve()
    contents = package / 'Achbit-Debug.app/Contents'
    binaries, runtime = contents / 'MacOS', contents / 'Resources'
    build = json.loads((runtime / 'BUILDINFO.json').read_text())
    assert build['buildKind'] == 'debug' and build['debugControl']
    root.mkdir()
    workspace, state = root / 'workspace', root / 'state'
    workspace.mkdir()
    for key in list(os.environ):
        if key.startswith('ACHBIT_') or key.lower() in {'http_proxy', 'https_proxy', 'all_proxy'}:
            del os.environ[key]
    cli = binaries / 'achbit-cli'
    os.environ.update(ACHBIT_E2E_CLI=str(cli), ACHBIT_E2E_DAEMON=str(binaries / 'achbit-kernel'),
                      ACHBIT_E2E_TUI=str(binaries / 'achbit-tui'), ACHBIT_RUNTIME_DIR=str(runtime),
                      ACHBIT_E2E_SESSION_BRIDGE=str(runtime / 'session-core/dist/debug/sessionServiceBridge.js'),
                      ACHBIT_USER_ROOT=str(state), ACHBIT_LLM_API_KEY='localhost-fixture-only', NO_PROXY='127.0.0.1,localhost')
    import support
    # The disclosure and screenshot helpers use the cross-platform Debug action contract.
    spec = importlib.util.spec_from_file_location('receipt_cards', Path(__file__).with_name('windows-host-gui-receipts-debug.py'))
    cards = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(cards)

    class Control:
        def debug(self, *words, params=None, soft=False):
            argv = [str(cli), 'debug', *words, '--state-root', str(state)]
            if params is not None:
                argv += ['--params', json.dumps(params)]
            result = subprocess.run(argv, cwd=workspace, capture_output=True, text=True, timeout=100)
            if result.returncode and not soft:
                raise RuntimeError((words[:3], result.stderr[-1500:], result.stdout[-700:]))
            return json.loads(result.stdout) if result.stdout.strip() else {}

        def launch(self, gui):
            launched = self.debug('launch', '--artifact', str(package), '--workspace', str(workspace),
                                  *([] if gui else ['--headless']))
            assert launched['ownsHost'] and Path(launched['stateRoot']).resolve() == state
            con = json.loads((state / 'data/agent-runtime/host-connection.json').read_text())
            assert con['identity']['instanceId'] == launched['instanceId']
            self.endpoint = SimpleNamespace(base_url=con['identity']['address'], token=con['shellToken'])

        def stop(self):
            if (state / 'data/agent-runtime/host-connection.json').is_file() and (state / 'data/agent-runtime/debug-controller.json').is_file():
                assert self.debug('stop')['cleanupComplete']

        def proj(self, sid):
            return support.projection(self.endpoint, sid)

        action = cards.Control.action
        actions = cards.Control.actions
        click = cards.Control.click

    ctl = Control()
    ctl.state = state
    cases = {}
    for label, code in [('ordinary', 0), ('historical', 7)]:
        (workspace / f'{label}.sh').write_text(f"printf '%s\\n' 'stdout-{label}-witness'\nprintf '%s\\n' 'stderr-{label}-witness' >&2\nexit {code}\n")

    class Provider(support.MockProviderHandler):
        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body):
                    return
                self.send_response(200)
                self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close')
                self.end_headers()
                self.provider_state.requests.append(body)
                if any(m['role'] == 'tool' for m in body['messages']):
                    self._send_text('Fixture finished.')
                    return
                tools = [e['function'] for e in body['tools']]
                tool = next(e for e in tools if 'requestHostPermission' in e['parameters'].get('properties', {})
                            and 'command' in e['parameters']['properties'])
                label = self.server.case
                self._send_tool_calls([('fixture-' + label, tool['name'],
                    {'command': 'bash ' + label + '.sh', 'requestHostPermission': 'Print fixture-owned markers.'})])
            except BaseException as error:
                self.provider_state.record_failure(error)
                self.close_connection = True

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    server.provider_state = support.ProviderState(workspace)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        support.write_configuration(state, f'http://127.0.0.1:{server.server_port}/v1', {
            'agent.minimalMode': False, 'agent.permissions.shellAccess': 'workspace', 'agent.permissions.shell': 'ask',
            'agent.permissions.external': 'ask', 'gui.autoUpdate': False, 'workbench.language': 'zh-CN'})
        ctl.launch(False)
        for label in ('ordinary', 'historical'):
            server.case = label
            sid = ctl.debug('task', 'submit', params={'text': 'Check the private ' + label + ' fixture.', 'profileId': 'e2e-main'})['sessionId']
            def pending():
                server.provider_state.assert_healthy()
                return ctl.proj(sid).get('pendingApproval')
            approval = support.wait_until(pending, 25, 'Missing fixture Host approval')
            assert approval['preview']['authorizationScope'] == 'runHostShell'
            ctl.debug('task', 'respond', params={'sessionId': sid, 'command': {'type': 'approval.respond',
                'runId': approval['runId'], 'callId': approval['callId'], 'approvalId': approval['approvalId'], 'decision': 'allow'}})
            snapshot = support.wait_completed(ctl.endpoint, server.provider_state, sid, label)
            row, = [a for a in snapshot['activities'] if a.get('kind') == 'tool' and a.get('callId') == approval['callId']]
            assert row['tool']['shell']['result']['stdout'].strip() == f'stdout-{label}-witness'
            cases[label] = SimpleNamespace(sid=sid, call_id=approval['callId'], rec=root, ctl=ctl, screens={})
        ctl.stop()
        old = cases['historical']
        replay = root / 'replay-state'
        duration = replay_state(state, replay, old.sid, old.call_id)
        state = ctl.state = replay
        os.environ['ACHBIT_USER_ROOT'] = str(state)
        ctl.launch(True)
        ctl.action('window.focus')
        ctl.action('ui.overlay', {'enabled': False})
        for label, c in cases.items():
            req = urllib.request.Request(f'{ctl.endpoint.base_url}/api/conversation/sessions/{c.sid}/projection',
                headers={'Accept': 'application/vnd.achbit.desktop-history.v1+json', support.HOST_TOKEN_HEADER: ctl.endpoint.token})
            with support.URL_OPENER.open(req, timeout=10) as reply:
                desktop = json.load(reply)['data']
            assert desktop['kind'] == 'desktop.history.v1'
            row, = [a for a in desktop['projection']['activities'] if a.get('callId') == c.call_id and a['kind'] == 'tool']
            shell = row['tool']['shell']
            assert 'result' not in shell
            deferred = any(e['activityId'] == row['activityId'] for e in desktop['deferredShells'])
            assert deferred == (label == 'ordinary')
            if deferred:
                assert 'stdout' not in shell['host'] and 'stderr' not in shell['host']
            else:
                assert shell['host']['tempCleanup'] == 'failed' and shell['host']['durationMs'] == duration
            cards.open_card(c)
            for stream in ('stdout', 'stderr'):
                cards.capture(c, label + '-' + stream, '.local-agent__shell-result', f'{stream}-{label}-witness', full=stream == 'stdout')
            if label == 'historical':
                cards.capture(c, 'historical-cleanup', '.local-agent__tool-entry-details', '临时目录清理失败')
                cards.capture(c, 'historical-duration', '.local-agent__tool-entry-details', f'{duration} ms', full=False)
            cards.dump(root / (label + '-history.json'), {'sessionId': c.sid, 'activityId': c.aid, 'deferred': deferred, 'host': shell['host']})
        cards.dump(root / 'verified.json', {'build': build, 'historicalDurationMs': duration, 'sessions': {k:c.sid for k,c in cases.items()}})
        print('PASS macOS Debug archived Host streams, folded success and expanded legacy cleanup.', flush=True)
    finally:
        try:
            ctl.stop()
        finally:
            server.shutdown()
            server.server_close()
            thread.join(3)


if __name__ == '__main__':
    main()
