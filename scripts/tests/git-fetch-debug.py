#!/usr/bin/env python3
"""Native M2 acceptance, using an owned Debug Host, disposable Git repositories and TLS servers.
Usage: python3 scripts/tests/git-fetch-debug.py bin/debug/macos-arm64
"""
import base64
import ctypes
import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import signal
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from contextlib import ExitStack

REF = 'refs/remotes/origin/main'
INPUT = {'remote': 'origin', 'branch': 'main'}
GET = '/fixture.git/info/refs?service=git-upload-pack'
POST = '/fixture.git/git-upload-pack'


def run(*args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, timeout=35, **kwargs).stdout


def git(root, *args, data=None):
    env = {'PATH': '/usr/bin:/bin', 'HOME': '/var/empty', 'GIT_CONFIG_NOSYSTEM': '1',
           'GIT_CONFIG_GLOBAL': '/dev/null', 'LC_ALL': 'C'}
    return run('/usr/bin/git', '-C', root, *args, input=data, env=env)


def commit(repo, text):
    (repo / 'note').write_text(text)
    git(repo, 'add', 'note')
    git(repo, '-c', 'user.name=Fixture', '-c', 'user.email=fixture@localhost', 'commit', '-qm', text)
    return git(repo, 'rev-parse', 'HEAD').decode().strip()


def certificate(root, name):
    conf = root / (name + '.cnf')
    conf.write_text('[req]\nprompt=no\ndistinguished_name=dn\n[dn]\nCN=localhost\n'
                    '[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n'
                    '[leaf]\nsubjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:FALSE\n'
                    'keyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n')
    ca, ca_key = root / (name + '-ca.pem'), root / (name + '-ca.key')
    cert, key, csr = root / (name + '.pem'), root / (name + '.key'), root / (name + '.csr')
    run('/usr/bin/openssl', 'req', '-new', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
        '-config', conf, '-extensions', 'ca', '-subj', '/CN=' + name + ' test CA', '-keyout', ca_key, '-out', ca)
    run('/usr/bin/openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-config', conf, '-keyout', key, '-out', csr)
    run('/usr/bin/openssl', 'x509', '-req', '-in', csr, '-CA', ca, '-CAkey', ca_key, '-set_serial', '1',
        '-days', '1', '-extfile', conf, '-extensions', 'leaf', '-out', cert)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    return ctx, base64.b64encode(ssl.PEM_cert_to_DER_cert(ca.read_text())).decode()


class Remote:
    def __init__(self, root, source, stack):
        self.hits, self.decoy_hits, self.errors = [], [], []
        self.mode = 'normal'
        self.entered, self.proceed = threading.Event(), threading.Event()
        tls, self.cert = certificate(root, 'trusted-fixture')
        untrusted, _ = certificate(root, 'other-fixture')

        def select_cert(sock, _sni, _ctx):
            if self.mode == 'wrong-certificate':
                sock.context = untrusted

        tls.set_servername_callback(select_cert)
        remote = self

        class Decoy(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                remote.decoy_hits.append(self.path)
                self.send_error(403)

            do_POST = do_GET
            do_CONNECT = do_GET

            def log_message(self, *args):
                pass

        def start(handler):
            server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
            server.socket = tls.wrap_socket(server.socket, server_side=True)
            thread = threading.Thread(target=server.serve_forever)
            thread.start()

            def close():
                self.proceed.set()
                server.shutdown()
                server.server_close()
                thread.join(4)
                assert not thread.is_alive()

            stack.callback(close)
            return server.server_port

        self.decoy = start(Decoy)
        ctx = ssl.create_default_context(cadata=(root / 'trusted-fixture-ca.pem').read_text())
        positive = http.client.HTTPSConnection('127.0.0.1', self.decoy, context=ctx, timeout=3)
        try:
            positive.request('GET', '/fixture-reachability-control')
            assert positive.getresponse().status == 403 and self.decoy_hits == ['/fixture-reachability-control']
        finally:
            positive.close()
        self.decoy_controls, self.decoy_hits = self.decoy_hits, []

        class Service(Decoy):
            def serve(self, method):
                try:
                    assert not self.headers.get('Authorization') and not self.headers.get('Cookie')
                    remote.hits.append([method, self.path])
                    assert self.path == (GET if method == 'GET' else POST)
                    if remote.mode == 'redirect':
                        self.send_response(302)
                        self.send_header('Location', f'https://127.0.0.1:{remote.decoy}/other.git')
                        self.end_headers()
                        return
                    if method == 'GET':
                        body = b'001e# service=git-upload-pack\n0000' + git(source, 'upload-pack', '--stateless-rpc', '--advertise-refs', '.')
                        kind = 'advertisement'
                    else:
                        data = self.rfile.read(int(self.headers['Content-Length']))
                        if remote.mode == 'pause':
                            remote.entered.set()
                            assert remote.proceed.wait(20)
                        body = git(source, 'upload-pack', '--stateless-rpc', '.', data=data)
                        kind = 'result'
                        if remote.mode == 'damaged':
                            body = body[:-1] + bytes([body[-1] ^ 1])
                    self.send_response(200)
                    self.send_header('Content-Type', 'application/x-git-upload-pack-' + kind)
                    self.send_header('Content-Length', str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
                    pass  # Cancellation may close the accepted TLS socket before the reply.
                except Exception as exc:
                    remote.errors.append(repr(exc))
                    raise

            def do_GET(self):
                self.serve('GET')

            def do_POST(self):
                self.serve('POST')

        self.port = start(Service)
        self.url = f'https://127.0.0.1:{self.port}/fixture.git'


class Control:
    def __init__(self, artifact, root, ws, remote, stack):
        self.cases = []
        self.cli = artifact / 'achbit-debug'
        self.state = root / 'state'
        self.remote = remote
        self.ws = ws
        self.tmp = root / 'host-tmp'
        self.tmp.mkdir(mode=0o700)
        settings = self.state / 'config/user/local/settings'
        settings.mkdir(parents=True)
        (settings / 'user-settings.json').write_text(json.dumps({
            'agent.permissions.workspaceMutation': 'review', 'agent.permissions.networkRead': 'review'}))
        self.env = dict(os.environ, TMPDIR=str(self.tmp) + '/', ACHBIT_USER_ROOT=str(self.state), ACHBIT_HOST_LIFETIME='persistent',
                        ACHBIT_DEBUG_GIT_FIXTURE_PORT=str(remote.port), ACHBIT_DEBUG_GIT_FIXTURE_CERT=remote.cert,
                        NO_PROXY='localhost,127.0.0.1', no_proxy='localhost,127.0.0.1')
        self.cmd('launch', '--headless', '--artifact', str(artifact), '--workspace', str(ws))
        self.stopped = False
        stack.callback(self.stop)

    def cmd(self, *args, check=True):
        p = subprocess.run([self.cli, *args], env=self.env, capture_output=True, timeout=40, text=True)
        if check and p.returncode:
            raise AssertionError((args[:2], p.stderr, p.stdout[-500:]))
        return json.loads(p.stdout) if p.stdout.strip() else {'transportError': p.stderr}

    def stop(self):
        if not self.stopped:
            assert self.cmd('stop')['cleanupComplete'] is True
            assert self.cmd('instances') == {'instances': []}
            self.stopped = True

    def policy(self, **patches):
        # Existing authenticated management API; only our new Host. Never record its token.
        c = json.loads((self.state / 'data/agent-runtime/host-connection.json').read_text())
        req = urllib.request.Request(c['identity']['address'] + '/api/user-settings', method='PATCH',
                                     headers={'content-type': 'application/json', 'x-achbit-host-shell-token': c['shellToken']},
                                     data=json.dumps({'patches': {'agent.permissions.'+k: v for k,v in patches.items()}}).encode())
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=12) as response:
            assert json.load(response)['ok'] is True

    def plan(self):
        return self.cmd('git', 'fetch', '--input', json.dumps(INPUT), check=False)

    def approved(self):
        v = self.plan()
        assert v.get('status') == 'approvalRequired', v
        e = v['decision']['effect']
        assert e['url'] == self.remote.url and e['target'] == REF and e['writesFetchHead'] is False
        assert (e['callId'], e['attemptId'], e['workspaceId']) == (v['callId'], v['attemptId'], v['workspaceId'])
        return v

    def respond(self, v, decision='allow'):
        return self.cmd('operation', 'respond', '--operation-id', v['operationId'],
                        '--decision-id', v['decision']['decisionId'], '--decision', decision, check=False)

    def wait(self, v):
        return self.cmd('operation', 'inspect', '--operation-id', v['operationId'], '--wait-ms', '20000', check=False)

    def record(self, label, v, status, code=None):
        out = v.get('output', {})
        assert v['status'] == status and v.get('error', {}).get('code') == code, (label, v.get('error'), out)
        assert v['resourcesReleased'] and (not out or out['cleanup'] == 'removed'), (label, out)
        assert not list(self.tmp.glob('achbit-fetch-*')), 'private staging still present after terminal receipt'
        persisted = self.cmd('operation', 'release', '--operation-id', v['operationId'])
        assert (persisted['callId'], persisted['attemptId'], persisted.get('output')) == (v['callId'], v['attemptId'], v.get('output'))
        self.cases.append(dict(case=label, callId=v['callId'], attemptId=v['attemptId'], status=status, code=code, output=out))
        return out

    def fetch(self, label, status='completed', code=None):
        v = self.approved()
        assert 'operationId' in self.respond(v)
        return self.record(label, self.wait(v), status, code)

    def paused(self):
        self.remote.entered.clear()
        self.remote.proceed.clear()
        self.remote.mode = 'pause'
        v = self.approved()
        assert 'operationId' in self.respond(v) and self.remote.entered.wait(10)
        stages = list(self.tmp.glob('achbit-fetch-*'))
        assert len(stages) == 1 and (stages[0] / 'quarantine').is_dir() and stages[0].stat().st_mode & 0o077 == 0
        return v


def shell_guard(c, digest, before):
    v = c.cmd('tools', 'call', '--tool', 'bash', '--input', json.dumps({'command': 'printf changed > .git/FETCH_HEAD'}), check=False)
    if v['status'] == 'approvalRequired':
        c.respond(v)
        v = c.wait(v)
    assert v['error']['code'] == 'workspace_shell_write_scope_protected', v.get('error')
    assert v['output']['details']['sandbox']['commandStarted'] == 'no' and digest() == before
    return {'reason':v['error']['code'], 'commandStarted':'no'}


def cancel_during_publication(c, artifact, target, tip):
    """Freeze only our Host's actual offline helper while it holds the loose-ref lock.
    A real Debug cancellation must not erase an already-dispatched atomic publication.
    No production pause hook and no signal by process name/port.
    """
    host = c.cmd('inspect')['identity']['pid']
    image = (artifact / 'Achbit-Debug.app/Contents/MacOS/achbit-kernel').resolve()
    lib = ctypes.CDLL('/usr/lib/libproc.dylib')

    def owner_children():
        pids = (ctypes.c_int * 128)()
        count = lib.proc_listchildpids(host, pids, ctypes.sizeof(pids))
        if count <= 0:
            return set()
        result = set()
        for pid in (p for p in pids if p > 0):
            buf = ctypes.create_string_buffer(4096)
            if lib.proc_pidpath(pid, buf, len(buf)) > 0 and os.fsdecode(buf.value) == str(image):
                result.add(pid)
        return result

    lock = target.with_suffix('.lock')
    old = target.read_text().strip()
    assert not lock.exists() and old != tip
    v = c.approved()
    c.respond(v)
    deadline = time.monotonic() + 12
    stopped = None
    try:
        while time.monotonic() < deadline:
            if lock.exists():
                children = owner_children()
                if len(children) == 1 and lock.exists():
                    stopped = children.pop()
                    os.kill(stopped, signal.SIGSTOP)
                    break
            time.sleep(.0002)
        assert stopped and lock.exists() and target.read_text().strip() == old, 'did not observe publication boundary'
        ack = c.cmd('operation', 'cancel', '--operation-id', v['operationId'], check=False)
        assert ack['cancellationRequested'] is True and ack['status'] == 'executing'
    finally:
        if stopped is not None and stopped in owner_children():
            os.kill(stopped, signal.SIGCONT)
    out = c.record('cancel-inside-ref-publication', c.wait(v), 'completed')
    assert out['refUpdate'] == 'fastForwarded' and out['cancellationRequested'] is True
    assert out['oldOid'] == old and out['newOid'] == tip and target.read_text().strip() == tip
    assert stopped not in owner_children() and not lock.exists()


def main(artifact, root):
    build = json.loads((artifact / 'Achbit-Debug.app/Contents/Resources/BUILDINFO.json').read_text())
    assert build['buildKind'] == 'debug' and build['debugControl'] is True
    ws, source = root / 'workspace', root / 'source'
    for repo in (ws, source):
        repo.mkdir()
        git(repo, 'init', '-q', '-b', 'main', '--template=')
    local, first = commit(ws, 'local'), commit(source, 'one')
    with ExitStack() as stack:
        r = Remote(root, source, stack)
        git(ws, 'remote', 'add', 'origin', r.url)
        git(ws, 'config', 'core.logallrefupdates', 'false')
        target = ws / '.git' / REF
        target.parent.mkdir(parents=True)
        fetch_head = ws / '.git/FETCH_HEAD'
        fetch_head.write_text('unchanged fixture sentinel\n')
        guard = [ws/'note', ws/'.git/HEAD', ws/'.git/index', ws/'.git/refs/heads/main', fetch_head]
        digest = lambda: [hashlib.sha256(p.read_bytes()).hexdigest() for p in guard]
        before = digest()
        c = Control(artifact, root, ws, r, stack)
        assert not any(t['name'] == 'git.fetch' for t in c.cmd('tools', 'list')['tools'])
        for invalid in [dict(INPUT, url=r.url), dict(INPUT, branch='refs/heads/main'), dict(INPUT, remote='other')]:
            assert 'git_fetch_input_invalid' in c.cmd('git','fetch','--input',json.dumps(invalid),check=False)['transportError']
        v = c.approved()
        assert not r.hits and not target.exists()
        c.respond(v, 'deny')
        c.record('denied', c.wait(v), 'denied', 'operation_denied')
        assert 'debug_operation_not_waiting' in c.respond(v)['transportError'] and not r.hits
        c.policy(networkRead='deny')
        c.record('network-denied', c.plan(), 'denied', 'git_fetch_policy_denied')
        c.policy(networkRead='review', workspaceMutation='plan')
        c.record('plan-required', c.plan(), 'denied', 'git_fetch_policy_denied')
        c.policy(workspaceMutation='review')
        assert not r.hits
        shell_before = shell_guard(c, digest, before)
        unchanged_metadata = lambda: (git(ws, 'for-each-ref', '--format=%(refname):%(objectname)', 'refs/heads', 'refs/tags'),
                                      (ws/'.git/config').read_bytes(), sorted((ws/'.git/hooks').glob('*')))
        metadata_before = unchanged_metadata()
        server_refs = git(source, 'show-ref')
        out = c.fetch('create')
        assert git(source, 'show-ref') == server_refs and unchanged_metadata() == metadata_before and digest() == before
        assert target.read_text().strip() == first and out['newOid'] == first and out['refUpdate'] == 'created'
        second = commit(source, 'two')
        server_refs = git(source, 'show-ref')
        assert c.fetch('fast-forward')['refUpdate'] == 'fastForwarded' and target.read_text().strip() == second
        assert c.fetch('unchanged')['refUpdate'] == 'unchanged'
        assert git(source, 'show-ref') == server_refs and unchanged_metadata() == metadata_before and digest() == before
        assert git(ws,'for-each-ref','--format=%(refname)','refs/remotes').decode().splitlines() == [REF]
        previous = len(r.hits)
        v = c.approved()
        git(ws, 'update-ref', REF, first, second)
        c.respond(v)
        c.record('approval-stale', c.wait(v), 'failed', 'git_fetch_target_changed')
        assert len(r.hits) == previous and target.read_text().strip() == first
        v = c.approved()
        gd = ws / '.git'
        held = root / 'bound-metadata'
        gd.rename(held)
        try:
            git(ws, 'init', '-q', '-b', 'main', '--template=')
            c.respond(v)
            c.record('replaced-gitdir', c.wait(v), 'failed', 'git_fetch_target_changed')
            assert not target.exists() and len(r.hits) == previous
        finally:
            gd.rename(root / 'replacement')
            held.rename(gd)
        v = c.paused()
        git(ws, 'update-ref', REF, local, first)
        r.proceed.set()
        c.record('competing-git', c.wait(v), 'failed', 'git_fetch_target_changed')
        assert target.read_text().strip() == local
        r.mode = 'normal'
        c.fetch('non-fast-forward', 'failed', 'git_fetch_non_fast_forward')
        assert target.read_text().strip() == local
        git(ws, 'update-ref', REF, first, local)
        v = c.paused()
        c.cmd('operation', 'cancel', '--operation-id', v['operationId'], check=False)
        c.record('cancel-download', c.wait(v), 'cancelled', 'git_fetch_cancelled')
        r.proceed.set()
        assert target.read_text().strip() == first
        v = c.paused()
        c.policy(networkRead='deny')
        c.record('policy-revoked-in-flight', c.wait(v), 'failed', 'git_fetch_policy_denied')
        r.proceed.set()
        c.policy(networkRead='review')
        for mode, code in [('redirect','git_fetch_transport_rejected'), ('wrong-certificate','git_fetch_https_failed'),
                           ('damaged','git_fetch_verify_failed')]:
            r.mode = mode
            previous = len(r.hits)
            c.fetch(mode, 'failed', code)
            if mode == 'wrong-certificate':
                assert len(r.hits) == previous, 'untrusted TLS must fail before the HTTP request'
            assert target.read_text().strip() == first and not r.decoy_hits
        r.mode = 'normal'
        third = commit(source, 'three')
        # A separate real Git transaction holds the actual ref lock; no manual fabricated lock file.
        proc = subprocess.Popen(['/usr/bin/git', '-C', ws, '-c', 'user.name=Fixture', '-c', 'user.email=f@localhost',
                                 'update-ref', '--stdin'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        try:
            proc.stdin.write(f'start\nupdate {REF} {second} {first}\nprepare\n')
            proc.stdin.flush()
            assert proc.stdout.readline().strip() == 'start: ok' and proc.stdout.readline().strip() == 'prepare: ok'
            out = c.fetch('objects-installed-ref-locked', 'failed', 'git_fetch_ref_locked')
            assert out['pack'] == 'installed' and out['refUpdate'] == 'notPublished'
            assert git(ws,'cat-file','-t',third) == b'commit\n' and target.read_text().strip() == first
            assert target.with_suffix('.lock').exists(), 'the other Git owner still owns its lock'
        finally:
            if proc.poll() is None:
                proc.communicate('abort\n', timeout=5)
            assert proc.returncode == 0
        # A bounded, incompressible sample provides an observable native digest/lock window.
        (source / 'publication-sample').write_bytes(os.urandom(6 * 1024 * 1024))
        git(source, 'add', 'publication-sample')
        fourth = commit(source, 'four')
        cancel_during_publication(c, artifact, target, fourth)
        previous = len(r.hits)
        git(ws, 'remote', 'set-url', 'origin', f'https://127.0.0.1:{r.decoy}/other.git')
        c.record('unregistered-endpoint', c.plan(), 'failed', 'git_fetch_remote_unsupported')
        git(ws, 'remote', 'set-url', 'origin', r.url)
        hooks = ws / '.git/hooks'; hooks.mkdir(exist_ok=True)
        marker = hooks / 'reference-transaction'; marker.write_text('fixture: not executable')
        c.record('project-hook', c.plan(), 'failed', 'git_fetch_hooks_unsupported')
        marker.unlink()
        git(ws, 'worktree', 'add', '--detach', str(root / 'linked'))
        c.record('shared-repository', c.plan(), 'failed', 'git_fetch_layout_unsupported')
        assert len(r.hits) == previous and not r.decoy_hits and not r.errors
        assert digest() == before
        git(ws, 'fsck', '--full')
        assert not list((ws / '.git').rglob('*.lock'))
        shell_after = shell_guard(c, digest, before)
        c.cmd('detach')
        c.cmd('attach', '--workspace', str(root / 'linked'))
        c.record('linked-worktree', c.plan(), 'failed', 'git_fetch_layout_unsupported')
        assert len(r.hits) == previous
        c.stop()
    print(json.dumps({'build': build, 'cases': c.cases, 'serverRequests': r.hits, 'decoyRequests': r.decoy_hits,
                      'unchanged': ['worktree','index','HEAD','currentBranch','FETCH_HEAD'],
                      'positiveDecoyControl':r.decoy_controls, 'positiveMetadataChecks':['otherRefs','config','hooks','serverRefs'],
                      'ordinaryWorkspaceShell': {'before':shell_before, 'after':shell_after},
                      'privateStageObservedAndRemoved':True, 'cleanupComplete': c.stopped, 'instances': []}, indent=2))


if __name__ == '__main__':
    assert sys.platform == 'darwin', 'native macOS Debug package required'
    with tempfile.TemporaryDirectory(prefix='achbit-git-fetch-e2e-') as directory:
        main(Path(sys.argv[1]).resolve(strict=True), Path(directory).resolve())
