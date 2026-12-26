#!/usr/bin/env python3
"""Offline, opt-in regression using two debug-control builds and the Debug Session bridge.

Run python3 scripts/tests/debug-observation-binding.py after building the Debug
CLI, Host and Session. ACHBIT_E2E_* overrides work as in test.sh.
"""
import http.server
import importlib.util
import json
import os
from contextlib import closing, contextmanager, ExitStack
from pathlib import Path
import subprocess
import tempfile
import threading


ROOT = Path(__file__).resolve().parents[2]
for key in list(os.environ):
    if (key.startswith('ACHBIT_') and not key.startswith('ACHBIT_E2E_')) or key.lower() in {'http_proxy', 'https_proxy', 'all_proxy'}:
        del os.environ[key]
for key, binary in [('DAEMON', 'achbit-kernel-daemon'), ('CLI', 'achbit-cli'), ('TUI', 'achbit-tui')]:
    os.environ.setdefault(f'ACHBIT_E2E_{key}', str(ROOT / 'target/debug' / (binary + ('.exe' if os.name == 'nt' else ''))))
os.environ.setdefault('ACHBIT_E2E_SESSION_BRIDGE', str(ROOT / 'userspace/session-core/dist/debug/sessionServiceBridge.js'))
spec = importlib.util.spec_from_file_location('support', Path(__file__).with_name('support.py'))
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class Provider(fixture.MockProviderHandler):
    def do_POST(self):
        try:
            body = json.loads(self.rfile.read(int(self.headers['content-length'])))
            if self.respond_to_title(body):
                return
            self.provider_state.requests.append(body)
            self.server.started.set()
            assert self.server.release.wait(30), 'Provider barrier timed out'
            self.send_response(200)
            self.send_header('content-type', 'text/event-stream')
            self.send_header('connection', 'close')
            self.end_headers()
            self._send_text(self.server.answer)
        except Exception as error:
            self.provider_state.record_failure(error)
            self.close_connection = True


class Host:
    def __init__(self, root, stack, answer):
        self.root, self.workspace = root / 'state', root / 'workspace'
        self.workspace.mkdir(parents=True)
        self.provider = fixture.ProviderState(self.workspace)
        self.server = stack.enter_context(http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider))
        self.server.provider_state, self.server.answer = self.provider, answer
        self.server.started, self.server.release = threading.Event(), threading.Event()
        self.server.release.set()
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        stack.callback(self.server.shutdown)
        fixture.write_configuration(self.root, f'http://127.0.0.1:{self.server.server_port}/v1', {})
        stack.callback(lambda: self.daemon.close())
        self.start()

    def start(self):
        self.daemon = fixture.OwnedDaemon(self.root)
        self.daemon.start()
        receipt = self.debug('attach', '--workspace', self.workspace)
        assert receipt['instanceId'] == self.daemon.instance_id
        self.control = receipt['controlId']

    def debug(self, *args, reject=None):
        command = [fixture.CLI_BINARY, 'debug', *args, '--state-root', self.root]
        try:
            reply = subprocess.run(command, capture_output=True, encoding='utf-8', timeout=20)
        except subprocess.TimeoutExpired:
            raise AssertionError(f'{args[:2]} timed out') from None
        assert self.daemon.token not in reply.stdout + reply.stderr
        if '--source-control-id' in args:
            assert args[args.index('--source-control-id') + 1] not in reply.stdout + reply.stderr
        if reject is not None:
            assert reply.returncode and reject in reply.stderr, f'Expected {reject} for {args[:2]}'
            return
        assert reply.returncode == 0, f'{args[:2]} failed: {reply.stderr[-400:]}'
        return json.loads(reply.stdout)

    def submit(self):
        return self.debug('task', 'submit', '--text', 'SOURCE_PRIVATE_REQUEST', '--profile-id', 'e2e-main')['sessionId']

    def completed(self, session):
        return fixture.wait_completed(self.daemon, self.provider, session, 'completed')['run']['runId']

    @contextmanager
    def paused_turn(self):
        self.server.started.clear()
        self.server.release.clear()
        try:
            session = self.submit()
            assert self.server.started.wait(10), 'Source model did not start'
            run = self.debug('task', 'inspect', '--session-id', session)['run']['runId']
            yield session, run
        finally:
            self.server.release.set()
        assert self.completed(session) == run


def check_delivery(target, source, route):
    assert route['deliveries'] == 1 and route['lastAcknowledgedSequence'] >= 1
    assert target.completed(route['sessionId']) == route['lastRunId']
    assert len(target.provider.requests) == 1
    request = target.provider.requests[0]
    assert not request.get('tools'), 'An observation alone must not grant model tools'
    encoded = json.dumps(request)
    for secret in (source.daemon.token, source.control, 'SOURCE_PRIVATE_REQUEST'):
        assert secret not in encoded
    record, = [item for item in fixture.json_payloads(request) if item.get('type') == 'debug.observation']
    assert record['sourceId'] == route['bindingId'] and 'untrusted' in record['trust'].lower()
    body = json.loads(record['text'])
    for field in ['sourceInstanceId', 'sourceSessionId', 'sourceRunId', 'subscriptionId']:
        assert body[field] == route[field]
    assert 1 <= body['sequence'] <= route['lastAcknowledgedSequence']
    assert record['deliveryId'] == f"{route['bindingId']}:{body['sequence']}"
    assert [item['text'] for item in body['items']] == [source.server.answer]
    with closing(fixture.sqlite_read_only(target.root / 'data/agent-runtime/session.sqlite3')) as db:
        events = list(db.execute('SELECT event_type,payload_json FROM session_events WHERE session_id=?', (route['sessionId'],)))
    assert sum(kind == 'agent.message.received' for kind, _ in events) == 1
    assert not any(kind.startswith('input.') or (kind == 'message.committed' and json.loads(data)['role'] == 'user')
                   for kind, data in events)
    with closing(fixture.sqlite_read_only(target.root / 'data/agent-runtime/catalog.sqlite3')) as db:
        cursor, = db.execute('SELECT * FROM collab_observation_routes')
    assert all(value not in json.dumps(cursor) for value in (source.control, source.daemon.token, source.server.answer))


def check_fragments(target, route, expected):
    with closing(fixture.sqlite_read_only(target.root / 'data/agent-runtime/session.sqlite3')) as db:
        messages = [json.loads(row[0]) for row in db.execute(
            "SELECT payload_json FROM session_events WHERE session_id=? AND event_type='agent.message.received' ORDER BY sequence",
            (route['sessionId'],))]
    assert 2 <= len(messages) <= 10 and len(messages) == route['deliveries']
    offset, fragments = 0, []
    for sequence, message in enumerate(messages, 1):
        body = json.loads(message['text'])
        assert message['deliveryId'] == f"{route['bindingId']}:{sequence}"
        assert body['sequence'] == sequence and body['sourceRunId'] == route['sourceRunId']
        assert body['subscriptionId'] == route['subscriptionId']
        for item in body['items']:
            assert item['kind'] == 'text' and item['text']
            end = offset + len(item['text'].encode('utf-16-le')) // 2
            assert item['range'] == {'unit': 'utf16', 'start': offset, 'end': end}
            fragments.append(item['text'])
            offset = end
    assert ''.join(fragments) == expected
    return len(messages)


def project_session(host):
    def api(path, body, method='POST'):
        return fixture.api_json(host.daemon.base_url, '/api/conversation/' + path, token=host.daemon.token,
                                method=method, body=body)

    catalog = api('projects', {'title': 'Scope test', 'workspacePaths': [str(host.workspace)]})
    project = next(item['id'] for item in catalog['projects'] if item['title'] == 'Scope test')
    session = api('sessions', {'projectId': project})['sessionId']

    def move():
        other = host.workspace.parent / 'other'
        other.mkdir()
        api(f'projects/{project}', {'workspacePaths': [str(other)]}, 'PATCH')

    return session, move


def check(root, stack):
    source = Host(root / 'source', stack, 'PUBLIC_RESULT_甲')
    target = Host(root / 'target', stack, 'RECEIVED')
    session = fixture.create_session(target.daemon, target.workspace)['sessionId']

    def bind(sid, run=None, *, receiver=session, host=source, dest=target, budget=4096, control=None, instance=None, reject=None):
        return dest.debug('observe', 'bind', '--session-id', receiver,
                            '--source-root', host.root, '--source-instance-id', instance or host.daemon.instance_id,
                            '--source-control-id', control or host.control, '--source-session-id', sid,
                            '--input-budget-tokens', str(budget), *(['--source-run-id', run] if run else []), reject=reject)

    def status(route, action='binding', dest=target):
        return dest.debug('observe', action, '--session-id', route['sessionId'], '--binding-id', route['bindingId'])

    def upstream(route):
        return source.debug('observe', 'status', '--subscription-id', route['subscriptionId'])

    def settled(route, expected, dest=target):
        def read():
            dest.provider.assert_healthy()
            current = status(route, dest=dest)
            if current['status'] != 'active':
                assert current['status'] == expected, f"Expected {expected}, got {current['status']}: {current.get('reason')}"
                return current
        return fixture.wait_until(read, 15, f'Route did not become {expected}')

    idle = source.submit()
    source.completed(idle)
    assert not target.provider.requests
    bind(session, host=target, reject='observation_self_binding')
    bind(idle, instance='other', reject='debug_source_instance_mismatch')
    bind(idle, control='wrong', reject='debug_source_control_mismatch')
    bind(idle, budget=511, reject='budget')
    outside = fixture.create_session(source.daemon, target.workspace)['sessionId']
    bind(outside, reject='debug_source_command_rejected')
    with closing(fixture.sqlite_read_only(target.root / 'data/agent-runtime/catalog.sqlite3')) as db:
        assert not db.execute("SELECT 1 FROM sqlite_master WHERE name='collab_observation_routes'").fetchone()
    print('PASS default off, same instance, control, budget and workspace checks', flush=True)

    with source.paused_turn() as (sid, run):
        route = bind(sid, run)
        assert route['status'] == 'active' and route['deliveries'] == 0
        assert route['sourceSessionId'] == sid and route['sourceRunId'] == run
        assert route['sessionId'] == session and route['sourceInstanceId'] == source.daemon.instance_id
        assert route['inputBudgetTokens'] == 4096
        assert all(secret not in json.dumps(route) for secret in (source.control, source.daemon.token, str(source.root)))
        # A rejected second subscription must leave the first one live.
        bind(sid, run + '-stale', reject='debug_source_command_rejected')
        assert upstream(route)['status'] == 'active'
        other = fixture.create_session(target.daemon, target.workspace)['sessionId']
        target.debug('observe', 'unbind', '--session-id', other, '--binding-id', route['bindingId'],
                     reject='observation_binding_not_found')
        target.debug('observe', 'binding', '--session-id', session, '--binding-id', route['bindingId'],
                     '--control-id', 'other', reject='debug_control_not_attached')
    receipt = settled(route, 'settled')
    bind(sid, run, reject='debug_source_command_rejected')
    check_delivery(target, source, receipt)
    print('PASS public result, untrusted model input, journal identity and confirmed sequence', flush=True)

    with source.paused_turn() as (sid, run):
        revoked = status(bind(sid), 'unbind')
        assert revoked['status'] == 'revoked'
        fixture.wait_until(lambda: upstream(revoked)['status'] == 'closed', 5, 'Revoked subscription still live on source')
        current = source.debug('task', 'inspect', '--session-id', sid)['run']
        assert current['runId'] == run and current['status'] == 'running'

    # Hold the receiving model in its first turn. Only one unread observation
    # may enter that run. Revoke the waiting route before releasing the model.
    with target.paused_turn() as (busy, busy_run):
        with source.paused_turn() as (sid, run):
            first = bind(sid, run, receiver=busy)
        accepted = settled(first, 'settled')
        assert accepted['deliveries'] == 1 and accepted['lastRunId'] == busy_run
        with source.paused_turn() as (sid, run):
            second = bind(sid, run, receiver=busy)
        fixture.wait_until(lambda: upstream(second)['lastSentObservationSequence'] > 0, 5, 'Upstream did not publish')
        assert status(second)['status'] == 'active' and len(target.provider.requests) == 2
        cancelled = status(second, 'unbind')
        assert cancelled['status'] == 'revoked' and cancelled['deliveries'] == 0
    assert len(target.provider.requests) == 3
    seen = [item['sourceId'] for item in fixture.json_payloads(target.provider.requests[-1])
            if item.get('type') == 'debug.observation']
    assert seen == [first['bindingId']]
    print('PASS busy receiver, single pending delivery and cancellation before acknowledgement', flush=True)

    stale = bind(idle)
    target.daemon.close()
    target.start()
    assert settled(stale, 'interrupted')['reason'] == 'receiver_restarted'
    assert status(receipt) == receipt
    opened = bind(idle)
    source.debug('detach')
    assert settled(opened, 'interrupted')['missingRange']['afterObservationSequence'] == 0
    assert len(target.provider.requests) == 3 and len(source.provider.requests) == 5
    print('PASS unbind leaves source running, receiver restart, source disconnection and no replay', flush=True)

    # Exercise an actual queue drain. No model call count is assumed for a fragmented response.
    source.control = source.debug('attach', '--workspace', source.workspace)['controlId']
    receiver = fixture.create_session(target.daemon, target.workspace)['sessionId']
    expected = '甲🚀乙' * 100
    source.server.answer = expected
    target.server.started.clear()
    target.server.release.clear()
    try:
        with source.paused_turn() as (sid, run):
            route = bind(sid, run, receiver=receiver, budget=768)
            reverse = bind(receiver, receiver=sid, host=target, dest=source)
        assert target.server.started.wait(10), 'First fragment did not wake the receiver'
        sent = fixture.wait_until(lambda: (s := upstream(route))['status'] == 'closed'
                                  and s['lastSentObservationSequence'] == s['lastObservationSequence']
                                  and s['lastSentObservationSequence'], 5, 'Source did not finish publishing')
        pending = fixture.wait_until(lambda: (s := status(route))['deliveries'] > 0 and s, 5, 'No accepted fragment')
        assert pending['inputBudgetTokens'] == 768 and pending['status'] == 'active'
        assert pending['lastAcknowledgedSequence'] < sent
    finally:
        target.server.release.set()
    receipt = settled(route, 'settled')
    assert receipt['lastAcknowledgedSequence'] == sent
    assert target.completed(receiver) == receipt['lastRunId']
    count = check_fragments(target, receipt, expected)
    feedback = settled(reverse, 'settled', dest=source)
    assert feedback['deliveries'] == 0 and feedback['lastRunId'] is None
    assert source.completed(sid) == run
    print(f'PASS {count} queued Unicode deliveries, exact UTF-16 ranges and no reverse wake', flush=True)

    receiver = fixture.create_session(target.daemon, target.workspace)['sessionId']
    source.server.answer = expected = '"\\' * 50 + '\x00' * 20
    with source.paused_turn() as (sid, run):
        route = bind(sid, run, receiver=receiver, budget=512)
    receipt = settled(route, 'settled')
    assert receipt['inputBudgetTokens'] == 512
    assert target.completed(receiver) == receipt['lastRunId']
    count = check_fragments(target, receipt, expected)
    assert source.completed(sid) == run
    print(f'PASS {count} escaped fragments at the minimum binding budget', flush=True)

    # A live route must not widen when the project's directories are edited.
    previous = len(target.provider.requests)
    moved, change_source = project_session(source)
    bound = bind(moved)
    change_source()
    fixture.cli(source.daemon, moved, 'Return a result in the new project workspace.')
    source.completed(moved)
    interrupted = settled(bound, 'interrupted')
    assert interrupted['deliveries'] == 0 and interrupted['lastAcknowledgedSequence'] == 0
    assert len(target.provider.requests) == previous
    moved, change_target = project_session(target)
    bound = bind(idle, receiver=moved)
    change_target()
    assert status(bound, 'unbind') == {'bindingId': bound['bindingId'], 'released': True}
    fixture.wait_until(lambda: upstream(bound)['status'] == 'closed', 5, 'Live subscription survived release')
    print('PASS workspace edit blocks new results and permits release by the original controller', flush=True)


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Run Python without -O.')
    with tempfile.TemporaryDirectory(prefix='achbit-observation-') as directory, ExitStack() as stack:
        check(Path(directory), stack)
