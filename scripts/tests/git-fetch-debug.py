#!/usr/bin/env python3
"""Native M2 acceptance, using an owned Debug Host, disposable Git repositories and TLS servers.
Usage: python3 scripts/tests/git-fetch-debug.py <Debug package> [--cross-volume-parent DIRECTORY]
"""
import argparse
import base64
import ctypes
import errno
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
WINDOWS = os.name == 'nt'
if WINDOWS:
    git_install = Path(os.environ['ProgramFiles']) / 'Git'
    GIT = git_install / 'mingw64/bin/git.exe'
    OPENSSL = git_install / 'usr/bin/openssl.exe'
else:
    GIT = '/usr/bin/git'
    OPENSSL = '/usr/bin/openssl'


def run(*args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, timeout=35, **kwargs).stdout


def git(root, *args, data=None):
    env = ({key: os.environ[key] for key in ('SYSTEMROOT', 'TEMP', 'TMP') if key in os.environ}
           if WINDOWS else {})
    env.update(PATH=str(GIT.parent) if WINDOWS else '/usr/bin:/bin', HOME=str(root) if WINDOWS else '/var/empty',
               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull, LC_ALL='C')
    return run(GIT, '-C', root, *args, input=data, env=env)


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
    run(OPENSSL, 'req', '-new', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
        '-config', conf, '-extensions', 'ca', '-subj', '/CN=' + name + ' test CA', '-keyout', ca_key, '-out', ca)
    run(OPENSSL, 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-config', conf, '-keyout', key, '-out', csr)
    run(OPENSSL, 'x509', '-req', '-in', csr, '-CA', ca, '-CAkey', ca_key, '-set_serial', '1',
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
        self.cli = [artifact / 'achbit-cli.exe', 'debug'] if WINDOWS else [artifact / 'achbit-debug']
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
        if WINDOWS:
            self.env.update(TEMP=str(self.tmp), TMP=str(self.tmp))
        self.cmd('launch', '--headless', '--artifact', str(artifact), '--workspace', str(ws))
        self.stopped = False
        stack.callback(self.stop)

    def cmd(self, *args, check=True):
        p = subprocess.run([*self.cli, *args, '--state-root', str(self.state)], env=self.env,
                           capture_output=True, timeout=40, encoding='utf-8')
        if check and p.returncode:
            raise AssertionError((args[:2], p.stderr, p.stdout[-500:]))
        return json.loads(p.stdout) if p.stdout.strip() else {'transportError': p.stderr}

    def stop(self):
        if not self.stopped:
            stopped = self.cmd('stop')
            assert stopped['cleanupComplete'] is True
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
        assert len(stages) == 1
        stage = stages[0] / 'operation' if WINDOWS else stages[0]
        assert (stage / 'quarantine').is_dir()
        if WINDOWS:
            acl = run('powershell.exe', '-NoProfile', '-NonInteractive', '-Command',
                      '$a = Get-Acl -LiteralPath $env:ACHBIT_TEST_FETCH_STAGE; '
                      'if (-not $a.AreAccessRulesProtected) { exit 1 }; '
                      '$a.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier]) | '
                      'ForEach-Object { $_.IdentityReference.Value }',
                      env=dict(os.environ, ACHBIT_TEST_FETCH_STAGE=str(stage)))
            assert acl.decode().splitlines() == ['S-1-3-4'], acl
        else:
            assert stage.stat().st_mode & 0o077 == 0
        return v


def shell_guard(c, digest, before):
    tool, command = (('powershell', 'Set-Content -LiteralPath .git/FETCH_HEAD -Value changed') if WINDOWS
                     else ('bash', 'printf changed > .git/FETCH_HEAD'))
    v = c.cmd('tools', 'call', '--tool', tool, '--input', json.dumps({'command': command}), check=False)
    if v['status'] == 'approvalRequired':
        c.respond(v)
        v = c.wait(v)
    assert v['error']['code'] == 'workspace_shell_write_scope_protected', v.get('error')
    assert v['output']['details']['sandbox']['commandStarted'] == 'no' and digest() == before
    return {'reason':v['error']['code'], 'commandStarted':'no'}


def check_installed_pack_acl(workspace):
    directory = workspace / '.git/objects/pack'
    packs = list(directory.glob('pack-*.pack'))
    assert len(packs) == 1, packs
    files = [packs[0], packs[0].with_suffix('.idx')]
    assert all(path.is_file() for path in files), files
    # A newly created sibling obtains the actual target directory's default DACL.
    # Comparing complete access descriptors also detects extra verifier capabilities.
    sibling = directory / '.acl-inheritance-control'
    with sibling.open('xb'):
        pass
    try:
        script = """
$ErrorActionPreference = 'Stop'
$section = [Security.AccessControl.AccessControlSections]::Access
$control = Get-Acl -LiteralPath $env:ACHBIT_TEST_FETCH_ACL_CONTROL
if ($control.AreAccessRulesProtected -or -not ($control.Access | Where-Object IsInherited)) { exit 2 }
$expected = $control.GetSecurityDescriptorSddlForm($section)
foreach ($file in (ConvertFrom-Json $env:ACHBIT_TEST_FETCH_ACL_FILES)) {
    $acl = Get-Acl -LiteralPath $file
    if ($acl.AreAccessRulesProtected -or $acl.GetSecurityDescriptorSddlForm($section) -cne $expected) { exit 3 }
}
Write-Output 'pack-and-index-inherit-target-dacl'
"""
        out = run('powershell.exe', '-NoProfile', '-NonInteractive', '-Command', script,
                  env=dict(os.environ, ACHBIT_TEST_FETCH_ACL_CONTROL=str(sibling),
                           ACHBIT_TEST_FETCH_ACL_FILES=json.dumps([str(f) for f in files])))
        assert out.decode().strip() == 'pack-and-index-inherit-target-dacl', out
    finally:
        sibling.unlink()


class DarwinProcess(ctypes.Structure):
    # PROC_PIDT_BSDINFOWITHUNIQID, as in achbit-host-connection/attached_process/macos.rs.
    _fields_ = [
        ('flags', ctypes.c_uint32 * 3), ('pid', ctypes.c_uint32), ('ppid', ctypes.c_uint32),
        ('bsd_tail', ctypes.c_byte * 116), ('uuid', ctypes.c_byte * 16),
        ('unique', ctypes.c_uint64), ('parent_unique', ctypes.c_uint64),
        ('version', ctypes.c_uint32), ('parent_version', ctypes.c_uint32), ('reserved', ctypes.c_uint64 * 2),
    ]


def is_fetch_worker(lib, pid):
    # Darwin KERN_PROCARGS2: argc, executable, padding, argv, then environment.
    mib = (ctypes.c_int * 3)(1, 49, pid)
    buf = ctypes.create_string_buffer(16384)
    size = ctypes.c_size_t(len(buf))
    if lib.sysctl(mib, 3, buf, ctypes.byref(size), None, 0) != 0:
        return False
    raw = buf[:size.value]
    if int.from_bytes(raw[:4], sys.byteorder) != 2:
        return False
    args = raw[4:].partition(b'\0')[2].lstrip(b'\0').split(b'\0', 2)
    return len(args) == 3 and args[1] == b'--debug-git-fetch-worker'


def cancel_during_publication(c, artifact, target, tip):
    """Freeze only our Host's actual offline helper while it holds the loose-ref lock.
    A real Debug cancellation must not erase an already-dispatched atomic publication.
    No production pause hook and no signal by process name/port.
    """
    host = c.cmd('inspect')['identity']['pid']
    image = (artifact / 'Achbit-Debug.app/Contents/MacOS/achbit-kernel').stat()
    lib = ctypes.CDLL('/usr/lib/libproc.dylib')

    def identity(pid):
        info = DarwinProcess()
        size = ctypes.sizeof(info)
        if lib.proc_pidinfo(pid, 18, ctypes.c_uint64(0), ctypes.byref(info), size) != size or info.pid != pid:
            return None
        buf = ctypes.create_string_buffer(4096)
        if lib.proc_pidpath(pid, buf, len(buf)) > 0:
            try:
                if os.path.samestat(image, os.stat(buf.value)):
                    return info
            except OSError:
                pass  # A disappearing or inaccessible image cannot authorize a signal.
        return None

    owner = identity(host)
    assert owner is not None, 'cannot confirm the Debug Kernel identity'

    def owner_children():
        pids = (ctypes.c_int * 128)()
        count = lib.proc_listchildpids(host, pids, ctypes.sizeof(pids))
        assert 0 <= count < len(pids), 'cannot enumerate Debug Kernel children'
        result = set()
        for pid in pids[:count]:
            child = identity(pid)
            if (child and child.ppid == host and child.parent_unique == owner.unique
                    and is_fetch_worker(lib, pid)):
                result.add((pid, child.unique, child.version))
        return result

    def signal_worker(worker, sig):
        pid, _, version = worker
        token = (ctypes.c_uint32 * 8)(0, 0, 0, 0, 0, pid, 0, version)
        error = lib.proc_signal_with_audittoken(token, sig)
        if error and not (sig == signal.SIGCONT and error == errno.ESRCH):
            raise OSError(error, 'could not signal the verified Git worker')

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
                    worker = children.pop()
                    signal_worker(worker, signal.SIGSTOP)
                    stopped = worker
                    break
            time.sleep(.0002)
        assert stopped and lock.exists() and target.read_text().strip() == old, 'did not observe publication boundary'
        ack = c.cmd('operation', 'cancel', '--operation-id', v['operationId'], check=False)
        assert ack['cancellationRequested'] is True and ack['status'] == 'executing'
    finally:
        # The kernel checks the saved PID version atomically, even if our Host
        # exited and the stopped child no longer appears in its child list.
        if stopped is not None:
            signal_worker(stopped, signal.SIGCONT)
    out = c.record('cancel-inside-ref-publication', c.wait(v), 'completed')
    assert out['refUpdate'] == 'fastForwarded' and out['cancellationRequested'] is True
    assert out['oldOid'] == old and out['newOid'] == tip and target.read_text().strip() == tip
    assert stopped not in owner_children() and not lock.exists()


def main(artifact, root, project_root):
    info = artifact / ('BUILDINFO.json' if WINDOWS else 'Achbit-Debug.app/Contents/Resources/BUILDINFO.json')
    build = json.loads(info.read_text())
    assert build['buildKind'] == 'debug' and build['debugControl'] is True
    ws, source = project_root / 'workspace', root / 'source'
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
        if WINDOWS:
            check_installed_pack_acl(ws)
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
        held = project_root / 'bound-metadata'
        try:
            gd.rename(held)
        except PermissionError:
            if not WINDOWS:
                raise
            assert gd.is_dir() and not held.exists()
            c.respond(v, 'deny')
            c.record('gitdir-rename-prevented', c.wait(v), 'denied', 'operation_denied')
        else:
            try:
                git(ws, 'init', '-q', '-b', 'main', '--template=')
                c.respond(v)
                c.record('replaced-gitdir', c.wait(v), 'failed', 'git_fetch_target_changed')
                assert not target.exists() and len(r.hits) == previous
            finally:
                gd.rename(project_root / 'replacement')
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
        proc = subprocess.Popen([GIT, '-C', ws, '-c', 'user.name=Fixture', '-c', 'user.email=f@localhost',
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
        if WINDOWS:
            out = c.fetch('publish-after-competing-writer-released')
            assert out['refUpdate'] == 'fastForwarded' and target.read_text().strip() == fourth
        else:
            cancel_during_publication(c, artifact, target, fourth)
        previous = len(r.hits)
        git(ws, 'remote', 'set-url', 'origin', f'https://127.0.0.1:{r.decoy}/other.git')
        c.record('unregistered-endpoint', c.plan(), 'failed', 'git_fetch_remote_unsupported')
        git(ws, 'remote', 'set-url', 'origin', r.url)
        hooks = ws / '.git/hooks'; hooks.mkdir(exist_ok=True)
        marker = hooks / 'reference-transaction'; marker.write_text('fixture: not executable')
        c.record('project-hook', c.plan(), 'failed', 'git_fetch_hooks_unsupported')
        marker.unlink()
        git(ws, 'worktree', 'add', '--detach', str(project_root / 'linked'))
        c.record('shared-repository', c.plan(), 'failed', 'git_fetch_layout_unsupported')
        assert len(r.hits) == previous and not r.decoy_hits and not r.errors
        assert digest() == before
        git(ws, 'fsck', '--full')
        assert not list((ws / '.git').rglob('*.lock'))
        shell_after = shell_guard(c, digest, before)
        c.cmd('detach')
        c.cmd('attach', '--workspace', str(project_root / 'linked'))
        c.record('linked-worktree', c.plan(), 'failed', 'git_fetch_layout_unsupported')
        assert len(r.hits) == previous
        c.stop()
    print(json.dumps({'build': build, 'cases': c.cases, 'serverRequests': r.hits, 'decoyRequests': r.decoy_hits,
                      'unchanged': ['worktree','index','HEAD','currentBranch','FETCH_HEAD'],
                      'positiveDecoyControl':r.decoy_controls, 'positiveMetadataChecks':['otherRefs','config','hooks','serverRefs'],
                      'ordinaryWorkspaceShell': {'before':shell_before, 'after':shell_after},
                      'stagingAndProjectOnDifferentVolumes': c.tmp.stat().st_dev != ws.stat().st_dev,
                      'privateStageObservedAndRemoved':True, 'cleanupComplete': c.stopped, 'instances': []}, indent=2))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('artifact', type=Path)
    parser.add_argument('--cross-volume-parent', type=Path,
                        help='Windows: create the temporary project on a different local fixed volume')
    args = parser.parse_args()
    if not __debug__ or not (sys.platform == 'darwin' or WINDOWS):
        parser.error('ordinary Python and a native macOS or Windows Debug package are required')
    with ExitStack() as cleanup:
        directory = cleanup.enter_context(tempfile.TemporaryDirectory(prefix='achbit-git-fetch-e2e-'))
        root = Path(directory).resolve()
        project_root = root
        if args.cross_volume_parent is not None:
            if not WINDOWS:
                parser.error('--cross-volume-parent requires Windows')
            parent = args.cross_volume_parent.resolve(strict=True)
            if not parent.is_dir() or parent.stat().st_dev == root.stat().st_dev:
                parser.error('--cross-volume-parent must be a directory on another volume')
            if ctypes.windll.kernel32.GetDriveTypeW(ctypes.c_wchar_p(parent.anchor)) != 3:
                parser.error('--cross-volume-parent must be on a local fixed drive')
            for ancestor in (parent, *parent.parents):
                if ((ancestor / '.git').exists() or ancestor.name.lower() == '.git'
                        or ((ancestor / 'HEAD').is_file() and (ancestor / 'objects').is_dir())):
                    parser.error('--cross-volume-parent must be outside existing Git repositories')
            directory = cleanup.enter_context(tempfile.TemporaryDirectory(prefix='achbit-git-project-', dir=parent))
            project_root = Path(directory).resolve()
        main(args.artifact.resolve(strict=True), root, project_root)
