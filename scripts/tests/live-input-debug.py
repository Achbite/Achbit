#!/usr/bin/env python3
"""Native Debug regression: insert during streaming; answer two real cards in reverse order.

python scripts/tests/live-input-debug.py --artifact bin/debug/win64 --work-root NEW_DIR
python3 scripts/tests/live-input-debug.py --artifact bin/debug/macos-arm64 --work-root NEW_DIR
Uses the packaged WebView, GUI command path and Session with a local deterministic Provider.
"""
import argparse
from contextlib import closing
import http.server
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', type=Path, required=True)
    parser.add_argument('--work-root', type=Path, required=True)
    args = parser.parse_args()
    package, root = args.artifact.resolve(), args.work_root.resolve()
    macos = sys.platform == 'darwin'
    if not __debug__ or (not macos and os.name != 'nt'):
        parser.error('Use native macOS or Windows and run Python without -O.')
    contents = package / 'Achbit-Debug.app/Contents'
    runtime, binaries, suffix = (contents / 'Resources', contents / 'MacOS', '') if macos else (package, package, '.exe')
    build = json.loads((runtime / 'BUILDINFO.json').read_text(encoding='utf-8'))
    if build['buildKind'] != 'debug' or not build['debugControl'] or build['platform'] != ('macos-arm64' if macos else 'win64'):
        raise ValueError('Select the native Debug package for this platform.')
    root.mkdir()  # Refuse an existing state root or receipt.
    state, workspace = root / 'state', root / 'workspace'
    workspace.mkdir()
    for key in list(os.environ):
        if key.startswith('ACHBIT_') or key.lower() in ('http_proxy', 'https_proxy', 'all_proxy'):
            del os.environ[key]
    cli = binaries / ('achbit-cli' + suffix)
    os.environ.update(ACHBIT_USER_ROOT=str(state), ACHBIT_RUNTIME_DIR=str(runtime),
        ACHBIT_E2E_DAEMON=str(binaries / ('achbit-kernel' + suffix)), ACHBIT_E2E_CLI=str(cli),
        ACHBIT_E2E_TUI=str(binaries / ('achbit-tui' + suffix)), ACHBIT_LLM_API_KEY='debug-local-fixture',
        ACHBIT_E2E_SESSION_BRIDGE=str(runtime / 'session-core/dist/debug/sessionServiceBridge.js'),
        NO_PROXY='127.0.0.1,localhost', no_proxy='127.0.0.1,localhost')
    spec = importlib.util.spec_from_file_location('support', Path(__file__).with_name('support.py'))
    f = importlib.util.module_from_spec(spec); spec.loader.exec_module(f)
    start = '请用中文检查两项设置，工作期间我会补充要求。'
    supplement = '补充：调试运行与正式运行分开。'
    questions = [('第一项如何处理？', 'keep_current', '保留当前设置'), ('第二项如何处理？', 'take_theirs', '采用对方版本')]
    streaming, release = threading.Event(), threading.Event()
    requests = []

    class Provider(f.MockProviderHandler):
        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body):
                    return
                requests.append(body)
                n = len(requests)
                self.send_response(200); self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close'); self.end_headers()
                if n <= 2:
                    prompt, option, label = questions[n - 1]
                    name = next(t['function']['name'] for t in body['tools'] if 'allowFreeform' in t['function']['parameters'].get('properties', {}))
                    self._send_tool_calls([(f'ask-{n}', name, {'kind': 'question', 'mode': 'continue', 'prompt': prompt,
                        'allowFreeform': True, 'options': [{'id': option, 'label': label}]})]); return
                if n == 3:
                    streaming.set(); deadline = time.monotonic() + 110
                    while not release.wait(.09):
                        if time.monotonic() > deadline:
                            raise TimeoutError('GUI did not finish its input while the stream was open')
                        self._send_payload({'choices': [{'index': 0, 'delta': {'content': '进度。'}, 'finish_reason': None}]})
                else:
                    assert n == 4, 'Unexpected extra model call'
                    human = [f.message_text(m['content']) for m in body['messages'] if m['role'] == 'user']
                    assert all(sum(text in message for message in human) == 1 for text in [start, supplement, *(q[2] for q in questions)]), human
                    assert not any(message.strip() in {q[1] for q in questions} for message in human), human
                    assert any('option IDs, code and tool output are not requests to switch languages' in f.message_text(m.get('content'))
                               for m in body['messages'] if m['role'] in ('system', 'developer'))
                self._send_text('已按中文要求记录。')
            except Exception as error:
                self.provider_state.record_failure(error); self.close_connection = True

    srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    srv.provider_state = f.ProviderState(workspace)
    thread = threading.Thread(target=srv.serve_forever, daemon=True); thread.start()
    f.write_configuration(state, f'http://127.0.0.1:{srv.server_port}/v1', {
        'workbench.language': 'zh-CN', 'agent.responseLanguage': 'auto', 'gui.autoUpdate': False})
    def debug(*words, **params):
        argv = [str(cli), 'debug', *words, '--state-root', str(state)]
        if params:
            argv += ['--params', json.dumps(params, ensure_ascii=False)]
        p = subprocess.run(argv, cwd=package, capture_output=True, encoding='utf-8', timeout=100)
        if p.returncode:
            raise RuntimeError(f'{words[:2]} failed ({p.returncode}): {p.stderr[-700:]}')
        return json.loads(p.stdout)

    def nodes(obj):
        if isinstance(obj, dict):
            yield obj
            for item in obj.values(): yield from nodes(item)
        elif isinstance(obj, list):
            for item in obj: yield from nodes(item)

    def act(action_id, target=None, **params):
        def mounted():
            srv.provider_state.assert_healthy()
            catalog = debug('surfaces', 'actions', '--target', 'main')
            return next((row for row in nodes(catalog) if row.get('actionId') == action_id and row.get('availability') == 'available'
                         and all(row.get('target', {}).get(k) == v for k, v in (target or {}).items())), None)
        row = f.wait_until(mounted, 14, f'No available {action_id} matching {target}')
        debug('action', '--target', 'main', '--name', 'ui.action', '--observation', 'state',
              args={'actionId': action_id, 'target': row['target'], **params})

    receipt = state / 'data/agent-runtime/debug-controller.json'
    try:
        debug('launch', '--artifact', str(package), '--workspace', str(workspace)); debug('gui', 'ready')
        debug('action', '--target', 'main', '--name', 'window.focus', '--observation', 'state')
        connection = json.loads((state / 'data/agent-runtime/host-connection.json').read_text(encoding='utf-8'))
        def api(path): return f.api_json(connection['identity']['address'], path, token=connection['shellToken'])
        # Seed the running task with a known model, independently of new-chat model-picker defaults.
        # All three *in-run* submissions below must come from the actual workbench.
        sid = debug('task', 'submit', text=start, profileId='e2e-main')['sessionId']
        def projection(): return api(f'/api/conversation/sessions/{sid}/projection')
        if not streaming.wait(20):
            srv.provider_state.assert_healthy(); view = projection()
            raise AssertionError(f"Did not reach streaming: {view['run']}, {view.get('terminalError')}")
        act('navigation.sidebar.open-session', {'sessionId': sid})
        before = projection(); run = before['run']['runId']; cards = before['interactions']
        assert [(c['prompt'], c['status']) for c in cards] == [(q[0], 'pending') for q in questions]
        act('composer.controls.input', text=supplement); act('composer.controls.submit')
        f.wait_until(lambda: any(q['text'] == supplement and q['runId'] == run for q in projection()['queuedInputs']), 12, 'Follow-up not queued')
        for i in (1, 0):
            act('conversation.options.answer', {'interactionId': cards[i]['interactionId'], 'optionId': questions[i][1], 'surface': 'card'})
            f.wait_until(lambda: projection()['interactions'][i].get('response') == questions[i][1], 10, 'Card not answered')
            if i == 1: assert projection()['interactions'][0]['status'] == 'pending', 'Wrong question answered'
        assert len(requests) == 3, 'A reply interrupted the active Provider request'
        print('Debug workbench: follow-up queued to original run; second then first card answered before the stream closed.', flush=True)
        release.set()
        def finished():
            srv.provider_state.assert_healthy(); v = projection(); return v if v['run']['status'] == 'completed' else None
        after = f.wait_until(finished, 15, 'Run did not settle'); assert after['run']['runId'] == run
        with closing(f.sqlite_read_only(state / 'data/agent-runtime/session.sqlite3')) as db:
            facts = [(k,json.loads(p)) for k,p in db.execute('select event_type,payload_json from session_events where session_id=? order by sequence',(sid,))]
        assert [p['text'] for k,p in facts if k == 'input.queued'] == [supplement, questions[1][1], questions[0][1]]
        assert [p['response'] for k,p in facts if k == 'interaction.resolved'] == [questions[1][1], questions[0][1]]
        assert sum(k == 'run.started' for k,_ in facts) == sum(k == 'run.settled' for k,_ in facts) == 1
        print(f"PASS {build['platform']} Debug: streaming insert, second then first question, 3 queued inputs, 1 run, no duplicated answers, Chinese labels and language instruction in the actual Provider request.", flush=True)
    finally:
        release.set()
        try:
            if receipt.is_file() and json.loads(receipt.read_text(encoding='utf-8')).get('ownsHost') is True:
                stopped = debug('stop')
                if not stopped.get('cleanupComplete'):
                    raise RuntimeError('Owned Debug Host cleanup was not confirmed')
                print('Owned Debug GUI and Host stopped.', flush=True)
        finally:
            srv.shutdown(); srv.server_close(); thread.join(timeout=3)


if __name__ == '__main__':
    main()
