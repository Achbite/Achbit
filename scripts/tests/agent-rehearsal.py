#!/usr/bin/env python3
"""Exercise two scripted Agent workflows through an isolated local Host. Emit one JSON report."""
from contextlib import closing, contextmanager
import hashlib
import http.server
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
from time import monotonic


ROOT = Path(__file__).resolve().parents[2]
BIN = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')) / 'debug'
for name in list(os.environ):
    if (name.startswith('ACHBIT_') and not name.startswith('ACHBIT_E2E_')) or name.lower().endswith('_proxy'):
        del os.environ[name]
for name, binary in [('DAEMON', 'achbit-kernel-daemon'), ('CLI', 'achbit-cli'), ('TUI', 'achbit-tui')]:
    os.environ.setdefault(f'ACHBIT_E2E_{name}', str(BIN / binary))
os.environ.setdefault('ACHBIT_E2E_SESSION_BRIDGE', str(ROOT / 'userspace/session-core/dist/sessionServiceBridge.js'))
spec = importlib.util.spec_from_file_location('support', Path(__file__).with_name('support.py'))
h = importlib.util.module_from_spec(spec)
spec.loader.exec_module(h)
require = h.require

FIXTURE = Path(__file__).with_name('fixtures') / 'agent-rehearsal'
MANIFEST = json.loads((FIXTURE / 'achbit-tool.json').read_text())
PRODUCT = (FIXTURE / 'cards.py').read_text(encoding='utf-8')
EDITS = [
    'return False',
    'return query in title',
    'return query.strip().lower() in title.lower()',
    'return query.strip().casefold() in title.casefold()',
]
CARDS = [
    {'id': 'card-91', 'title': 'Straße', 'state': 'open'},
    {'id': 'card-19', 'title': 'Straße', 'state': 'open'},
    {'id': 'card-23', 'title': 'Map', 'state': 'open'},
]
TARGET = 'card-19'
REPETITIONS = 3
GROUPS = ('development', 'operation')


def elapsed(start):
    return round((monotonic() - start) * 1000, 2)


def developer(index):
    source = yield 'read', {'path': 'cards.py'}
    require(EDITS[index] in source, 'The edit no longer matches the file read by the Agent')
    yield 'edit', {'path': 'cards.py', 'edits': [{'oldText': EDITS[index], 'newText': EDITS[index + 1]}]}


def operator(action, memory):
    if action == 'lookup':
        found = yield 'plugin_search', {'query': 'rehearsal'}
        uri, = [item['uri'] for item in found['plugins'] if item['uri'] == 'plugin://rehearsal@cli']
        yield 'plugin_activate', {'pluginUris': [uri]}
        result = yield 'search', {'query': ' STRASSE '}
        card, = [item for item in result['cards'] if item['id'] == 'card-19']
        memory.update(card)
    else:
        yield 'setState', {'id': memory['id'], 'state': 'done' if action == 'change' else memory['state']}


class ScriptedProvider(h.MockProviderHandler):
    """Respond only to the current prompt and each corresponding tool result."""
    def do_POST(self):
        state = self.provider_state
        try:
            require(self.path.endswith('/chat/completions'), 'Unexpected provider endpoint')
            body = json.loads(self.rfile.read(int(self.headers['content-length'])))
            if self.respond_to_title(body):
                return
            state.calls += 1
            require(state.policy is not None, 'Unexpected extra Agent request')
            messages = body['messages']
            user = next(message for message in reversed(messages) if message['role'] == 'user')
            require(state.prompt in h.message_text(user['content']), 'Wrong input reached the Agent')
            result = None
            if state.pending:
                last = messages[-1]
                require(last.get('tool_call_id') == state.pending, 'Missing reply to the previous tool call')
                result = h.tool_content(last['content'])
            try:
                name, args = state.policy.send(result)
            except StopIteration:
                state.pending = None
                state.policy = None
            else:
                tools = [tool['function'] for tool in body['tools']]
                wire, = [tool['name'] for tool in tools if tool['name'] == name or any(
                    tool.get('description') == item['description'] and item['name'] == name
                    for item in MANIFEST['tools'])]
                state.pending = f'call-{state.calls}'
            self.send_response(200)
            self.send_header('content-type', 'text/event-stream')
            self.send_header('connection', 'close')
            self.end_headers()
            if state.pending:
                self._send_tool_calls([(state.pending, wire, args)])
            else:
                self._send_text('Operation finished.')
        except Exception as error:
            state.record_failure(error)
            self.send_error(400, 'Scripted Provider rejected this request')


class TrialDaemon(h.OwnedDaemon):
    shutdown_confirmed = False

    def shutdown(self):
        super().shutdown()
        self.shutdown_confirmed = True


@contextmanager
def runtime(folder, report):
    workspace = folder / 'workspace'
    workspace.mkdir()
    (workspace / 'cards.json').write_text(json.dumps(CARDS, ensure_ascii=False), encoding='utf-8')
    state = h.ProviderState(workspace)
    state.calls = 0
    state.pending = state.policy = None
    daemon = TrialDaemon(folder / 'host')
    coding = report['group'] == 'development'
    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), ScriptedProvider) as server:
        server.provider_state = state
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            h.write_configuration(daemon.config_root, f'http://127.0.0.1:{server.server_port}/v1', {
                'agent.permissions.workspaceMutation': 'allow' if coding else 'plan',
                'agent.permissions.external': 'deny' if coding else 'allow',
                'agent.permissions.networkRead': 'deny',
                'agent.permissions.shell': 'ask',
                'agent.subagents.enabled': False,
            })
            daemon.start()
            report['hostPid'] = daemon.process.pid
            tools = ({'kernel': ['fs.read', 'fs.edit'], 'controls': [], 'plugins': False} if coding else
                     {'kernel': ['plugin.search'], 'controls': ['plugin.activate'], 'plugins': True})
            session = h.api_json(daemon.base_url, '/api/conversation/sessions', token=daemon.token, method='POST',
                                 body={'workspacePaths': [str(workspace)], 'recipe': {'tools': tools}})
            report['sessionId'] = session['sessionId']
            yield Trial(daemon, state, report)
        finally:
            try:
                daemon.close()
            except Exception as error:
                report['cleanupFailure'] = type(error).__name__
            finally:
                server.shutdown()
                thread.join()
                report.update(providerRequests=state.calls, titleRequests=len(state.title_requests),
                              shutdownConfirmed=daemon.shutdown_confirmed)


def measure_run(step, rows, records):
    updates = (json.loads(payload) for kind, payload in rows if kind == 'run.timing.updated')
    timing, = [fact for fact in updates if 'settledAt' in fact]
    require(timing['coverage'] == 'complete' and
            0 <= timing['firstResponseMs'] <= timing['firstTextMs'] <= timing['totalMs'] and
            abs(timing['firstResponseMs'] + timing['responseElapsedMs'] - timing['totalMs']) < 0.001,
            'Incomplete or inconsistent Session timing')
    step['sessionTiming'] = timing
    attempts = [json.loads(payload) for kind, payload in rows if kind == 'provider.attempt.updated']
    completed = [a for a in attempts if a['phase'] == 'completed']
    require(len({a['providerAttemptId'] for a in completed}) == len(completed) == step['providerRequests'],
            'Missing or duplicated Provider completion')
    step['attempts'] = [{key: a[key] for key in ('providerRequestId', 'providerAttemptId', 'timing')}
                        for a in completed]
    step['toolTimings'] = []
    for record in records:
        clock = record['timing']
        executor = clock['executor']
        require(record['runId'] == step['runId'] and executor['coverage'] == 'measured'
                and executor['clockDomain'] == clock['clockDomain']
                and 0 <= executor['durationUs'] <= clock['acceptToResultUs'], 'Invalid tool timing')
        step['toolTimings'].append({
            'callId': record['callId'], 'attemptId': record['attemptId'], 'recordId': record['recordId'],
            'clockDomain': clock['clockDomain'], 'acceptToResultUs': clock['acceptToResultUs'],
            'executorUs': executor['durationUs'],
        })


def final_message(projection, run_id):
    require(projection['run']['runId'] == run_id and projection['run']['status'] == 'completed',
            'Run changed during readback')
    messages = [m for m in projection['messages'] if m['role'] == 'assistant' and m.get('runId') == run_id]
    require(messages and 'Operation finished.' in h.message_text(messages[-1]['content']), 'Missing final text')
    return messages[-1]


class Trial:
    def __init__(self, daemon, state, report):
        self.daemon, self.state, self.report = daemon, state, report
        self.workspace = state.workspace
        self.last_read = {}

    def start_input(self, sid, history):
        start = monotonic()
        if history:
            history[-1]['nextInputGapMs'] = round((start - self.last_read[sid]) * 1000, 2)
        return start

    def command(self, *args, data=None):
        cmd = [str(h.CLI_BINARY), '--api', self.daemon.base_url, '--no-auto-start-kernel', *args]
        if data is not None:
            cmd.extend(['--input', '-'])
        reply = subprocess.run(cmd, text=True, input=json.dumps(data) if data is not None else '',
                               capture_output=True, env=h.shell_environment(self.daemon), timeout=30)
        require(reply.returncode == 0, f'CLI {args[:2]} failed with exit {reply.returncode}')
        return json.loads(reply.stdout)

    def ask(self, stage, text, policy, expected_tools):
        sid = self.report['sessionId']
        start = self.start_input(sid, self.report['steps'])
        step = {'stage': stage}
        self.report['steps'].append(step)
        self.state.prompt, self.state.policy = text, policy
        calls = self.state.calls
        try:
            h.cli(self.daemon, sid, text, run_timeout_seconds=30)
        finally:
            step['cliMs'] = elapsed(start)
            step['providerRequests'] = self.state.calls - calls
            self.state.assert_healthy()
        require(self.state.policy is None, 'Agent stopped before completing its actions')
        projection = h.projection(self.daemon, sid)
        run = projection['run']
        require(run['status'] == 'completed', 'CLI run did not complete')
        step['runId'] = run['runId']
        message = final_message(projection, run['runId'])
        step['messageId'] = message['messageId']
        step['firstReadMs'] = elapsed(start)
        require(final_message(h.projection(self.daemon, sid), run['runId']) == message,
                'Assistant message changed after settlement')
        self.last_read[sid] = monotonic()
        step['verifiedReadMs'] = elapsed(start)
        self.report['fixtureTokenUsage'] = projection['tokenUsage']
        require(projection['tokenUsage']['providerCallCount'] == self.state.calls, 'Usage count mismatch')
        with closing(h.sqlite_read_only(self.daemon.config_root / 'data/agent-runtime/session.sqlite3')) as db:
            rows = db.execute('SELECT event_type, payload_json FROM session_events '
                              'WHERE session_id=? AND run_id=? ORDER BY sequence', (sid, run['runId'])).fetchall()
        events = [kind for kind, _ in rows]
        records = [json.loads(payload)['record'] for kind, payload in rows if kind == 'tool.completed']
        step['tools'] = [record['toolName'] for record in records]
        require(step['tools'] == expected_tools, f"Unexpected tool dispatch: {step['tools']}")
        require(all(record['outcome'] == 'completed' for record in records), 'A tool did not complete')
        measure_run(step, rows, records)
        require(events.count('run.runtime.released') == events.count('run.settled') == 1
                and events.index('run.runtime.released') < events.index('run.settled'),
                'Missing release before settlement')
        step['releasedBeforeSettlement'] = True
        return records[-1]['output']

    def open_probe(self):
        project = h.api_json(self.daemon.base_url, '/api/conversation/projects', method='POST',
                             token=self.daemon.token, body={'title': 'Review', 'workspacePaths': [str(self.workspace)]})
        self.command('executors', 'register', data={'expectedRevision': 0, 'entity': {
            'id': 'probe', 'name': 'Card lookup', 'kind': 'custom', 'enabled': True, 'transport': 'oneshot-stdio',
            'executable': '/usr/bin/python3', 'args': ['-I', 'cards.py'], 'networkAccess': False, 'timeoutMs': 10000}})
        self.command('executors', 'verify', 'probe')
        chat = self.command('direct', 'create', data={
            'projectId': project['projects'][0]['id'], 'registrationId': 'probe',
            'requestId': 'open-probe', 'nativeSandbox': 'none'})
        self.report['probeSessionId'] = chat['sessionId']
        self.report['probes'] = []

    def probe(self, query, expected):
        probes = self.report['probes']
        sid = self.report['probeSessionId']
        start = self.start_input(sid, probes)
        request = {'sessionId': sid, 'requestId': f'lookup-{len(probes)}',
                   'text': json.dumps({'name': 'search', 'arguments': {'query': query}})}
        receipt = self.command('direct', 'send', data=request)
        receipt_ms = elapsed(start)
        require(receipt['sessionId'] == sid, 'Probe receipt belongs to a different session')
        if not probes:
            retry = self.command('direct', 'send', data=request)
            require(retry['sessionId'] == sid and retry['turnId'] == receipt['turnId'],
                    'Identical retry started a different turn')

        def finished():
            turns = self.command('direct', 'read', data={'sessionId': sid})['turns']
            require(len(turns) == len(probes) + 1 and turns[-1]['turnId'] == receipt['turnId'],
                    'Direct turn was lost, duplicated or misrouted')
            return turns[-1] if turns[-1]['status'] != 'running' else None

        turn = h.wait_until(finished, 15, 'Missing lookup result')
        first_read_ms = elapsed(start)
        require(finished() == turn, 'Direct result changed after settlement')
        self.last_read[sid] = monotonic()
        require(turn['requestId'] == request['requestId'] and turn['text'] == request['text'],
                'Probe was associated with the wrong request')
        require(turn['released'] and turn['status'] == 'completed', 'Probe failed or did not release')
        hits = json.loads(turn['answer'])['cards']
        probes.append({'requestId': turn['requestId'], 'turnId': turn['turnId'], 'released': turn['released'],
                       'receiptMs': receipt_ms, 'firstReadMs': first_read_ms, 'retryVerified': not probes,
                       'query': query, 'ids': [hit['id'] for hit in hits], 'elapsedMs': elapsed(start)})
        require(hits == expected, f'Unexpected search result for {query!r}')


def develop(trial):
    path = trial.workspace / 'cards.py'
    require(PRODUCT.count(EDITS[-1]) == 1, 'Fixture needs one replaceable predicate')
    path.write_text(PRODUCT.replace(EDITS[-1], EDITS[0]), encoding='utf-8')
    trial.open_probe()
    trial.probe('Stra', [])
    for index, (stage, request) in enumerate([
        ('feature', 'Implement substring search in cards.py. Preserve all matching cards in order.'),
        ('supplement', 'Also trim the query and ignore ASCII case. Keep substring search working.'),
        ('repair', 'Bug: STRASSE misses Straße. Support Unicode case folding and retain earlier behavior.'),
    ]):
        trial.ask(stage, request, developer(index), ['fs.read', 'fs.edit'])
        require(path.read_bytes() == PRODUCT.replace(EDITS[-1], EDITS[index + 1]).encode(),
                'Unexpected code change in a fixture about to execute')
        trial.probe('Stra', CARDS[:2])
        if index >= 1:
            trial.probe(' sTRA ', CARDS[:2])
            trial.probe('STRASSE', [] if index == 1 else CARDS[:2])
        require(json.loads((trial.workspace / 'cards.json').read_text()) == CARDS, 'Development changed the board')
    return path.read_bytes()


def operate(trial, verified):
    package = trial.workspace.parent / 'package'
    package.mkdir()
    (package / 'cards.py').write_bytes(verified)
    manifest = dict(MANIFEST, args=[str(trial.workspace / 'cards.json')])
    (package / 'achbit-tool.json').write_text(json.dumps(manifest))
    plugin = trial.command('plugins', 'install', str(package))['plugin']
    installed, = trial.command('plugins', 'status', plugin['registrationId'])['plugins']
    require(installed['enabled'] and (Path(installed['path']) / 'cards.py').read_bytes() == verified,
            'Installed plugin differs from the verified program')
    memory = {}
    for stage, request in [
        ('lookup', 'Find all cards matching STRASSE on the rehearsal board. Remember the state of card-19.'),
        ('change', 'Mark only card-19 done. Leave the other card with the same title untouched.'),
        ('reset', 'Restore card-19 to its original state.'),
    ]:
        lookup = stage == 'lookup'
        tools = ['plugin.search', 'rehearsal.search'] if lookup else ['rehearsal.setState']
        output = trial.ask(stage, request, operator(stage, memory), tools)
        expected = [dict(card, state='done') if stage == 'change' and card['id'] == TARGET else card for card in CARDS]
        actual = json.loads((trial.workspace / 'cards.json').read_text(encoding='utf-8'))
        trial.report['steps'][-1]['boardStates'] = {card['id']: card['state'] for card in actual}
        target, = [card for card in expected if card['id'] == TARGET]
        require(output == ({'cards': CARDS[:2]} if lookup else {'card': target}), 'Wrong plugin receipt')
        require(actual == expected, 'Wrong target, changed neighbor or incomplete reset')
    trial.command('plugins', 'remove', plugin['registrationId'])


def summarize(trials, group):
    rounds = [result for result in trials if result['group'] == group]
    steps = [step for result in rounds for step in result['steps']]
    passed = sum(result['passed'] for result in rounds)
    return {
        'passed': passed, 'failed': len(rounds) - passed, 'notRun': REPETITIONS - len(rounds),
        'providerRequests': sum(result.get('providerRequests', 0) for result in rounds),
        'titleRequests': sum(result.get('titleRequests', 0) for result in rounds),
        'completedToolRecords': sum(len(step.get('tools', [])) for step in steps),
        'probes': sum(len(result.get('probes', [])) for result in rounds),
        'elapsedMs': round(sum(result['elapsedMs'] for result in rounds), 2),
    }


def rehearse():
    report = {'provider': 'scripted-loopback', 'paidCalls': 0, 'costUSD': 0, 'repetitions': REPETITIONS, 'trials': []}
    verified = None
    for group in GROUPS:
        for index in range(REPETITIONS):
            start = monotonic()
            result = {'group': group, 'round': index + 1, 'steps': [], 'passed': False, 'shutdownConfirmed': False}
            report['trials'].append(result)
            tmp = None
            try:
                with tempfile.TemporaryDirectory(prefix='achbit-trial-') as tmp:
                    with runtime(Path(tmp), result) as trial:
                        if group == 'development':
                            verified = develop(trial)
                        else:
                            operate(trial, verified)
                        result['productSha256'] = hashlib.sha256(verified).hexdigest()
                require(result['shutdownConfirmed'] and 'cleanupFailure' not in result, 'Host cleanup failed')
                require(not Path(tmp).exists(), 'Temporary directory still present')
                result['passed'] = True
            except Exception as error:
                result['failure'] = type(error).__name__
                result['failureStage'] = result['steps'][-1]['stage'] if result['steps'] else 'setup'
                if 'productSha256' in result:
                    result['failureStage'] = 'cleanup'
                if isinstance(error, AssertionError):
                    reason = str(error).partition('\n')[0]
                    result['reason'] = re.sub(r'(achost|acinstance)_\w+', '[redacted]', reason)[:180]
            finally:
                result['elapsedMs'] = elapsed(start)
                result['removed'] = tmp is not None and not Path(tmp).exists()
            if not result['passed']:
                return report
    return report


if __name__ == '__main__':
    result = rehearse()
    result['summary'] = {group: summarize(result['trials'], group) for group in GROUPS}
    print(json.dumps(result, ensure_ascii=False))
    sys.exit(0 if all(group['passed'] == REPETITIONS for group in result['summary'].values()) else 1)
