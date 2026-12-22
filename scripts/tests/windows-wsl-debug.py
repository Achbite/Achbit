#!/usr/bin/env python3
"""Explicit WSL project with a private Debug Host. Requires mirrored loopback, Git and python3."""
import argparse
import csv
import http.client
import http.server
import importlib.util
import json
import os
from pathlib import Path
import re
import threading

spec = importlib.util.spec_from_file_location('windows_shell', Path(__file__).with_name('windows-mxc-debug.py'))
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)
qa, check = fixture.qa, fixture.check

OFFLINE = """python3 - <<'PY'
import errno, os, socket
assert not any(k.lower() in ('http_proxy','https_proxy','no_proxy','all_proxy') for k in os.environ)
try:
    socket.socket()
except OSError as exc:
    assert exc.errno == errno.EPERM
    print('offline')
else:
    raise RuntimeError('unexpected network access')
PY"""

# This fixture has no external destination. The client requires a matching
# loopback proxy before connecting, and the proxy only answers one local URL.
ONLINE = """python3 - <<'PY'
import http.server, os, threading, urllib.request
expected = 'http://127.0.0.1:PORT'
assert os.environ.get('http_proxy') == expected and os.environ.get('HTTP_PROXY') == expected
assert urllib.request.getproxies().get('http') == expected
assert urllib.request.proxy_bypass('localhost') and urllib.request.proxy_bypass('127.0.0.1')
assert not urllib.request.proxy_bypass('fixture.invalid')
class Service(http.server.BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def do_GET(self):
        assert self.path == '/from-windows'
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'from-wsl')
with http.server.HTTPServer(('127.0.0.1',0),Service) as service:
    service.timeout = 8
    thread = threading.Thread(target=service.handle_request,daemon=True)
    thread.start()
    url = 'http://fixture.invalid/check/' + str(service.server_port)
    with urllib.request.urlopen(url,timeout=10) as response:
        assert response.read() == b'roundtrip'
    thread.join(9)
    assert not thread.is_alive()
    print('roundtrip')
PY"""


class Proxy(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        match = re.fullmatch(r'http://fixture\.invalid/check/([0-9]{1,5})', self.path)
        if not match or self.server.observed:
            self.send_error(400)
            return
        port = int(match[1])
        check(1024 <= port <= 65535, 'unexpected fixture port')
        conn = http.client.HTTPConnection('127.0.0.1', port, timeout=6)
        try:
            conn.request('GET', '/from-windows')
            r = conn.getresponse()
            check(r.status == 200 and r.read(32) == b'from-wsl', 'wrong WSL response')
        finally:
            conn.close()
        self.server.observed = True
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'roundtrip')


def project(ctl, target):
    def api(path, body, method='POST'):
        return ctl.f.api_json(ctl.endpoint.base_url, '/api/' + path, token=ctl.endpoint.token,
                              body=body, method=method, timeout=30)
    title = 'Isolated WSL project'
    catalog = api('conversation/projects', {'title': title, 'workspacePaths': [str(ctl.ws)]})
    project_id = next(p['id'] for p in catalog['projects'] if p['title'] == title)
    api('user-settings', {'patches': {'agent.projectEnvironments': json.dumps({project_id: target})}}, 'PATCH')
    return api('conversation/sessions', {'projectId': project_id, 'profileId': 'e2e-main'})['sessionId']


def approve(ctl, step, preview):
    op = preview['operation']
    files = preview.get('fileAccess') or {}
    check(step[0] == 'roundtrip' and op['toolName'] == 'bash' and 'runNetwork' in preview['authorizationScopes']
          and not (files.get('read') or files.get('write') or op['arguments'].get('requestFileAccess')),
          'expected only the loopback network decision')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--artifact', required=True)
    ap.add_argument('--commit', required=True)
    ap.add_argument('--work-root')
    ap.add_argument('--distribution', required=True)
    ap.add_argument('--worker', required=True)
    ap.add_argument('--native-backend', choices=('windows-lpac', 'windows-mxc'),
                    help='Choose the Windows Host backend independently of the explicit WSL target')
    args = ap.parse_args()
    target = {'kind': 'wsl', 'distribution': args.distribution, 'worker': args.worker}
    ctl = qa.Control(args)
    try:
        exercise(ctl, args, target)
    finally:
        if args.native_backend == 'windows-lpac':
            reset = ctl.run([ctl.kernel, '--workspace-sandbox-reset'], timeout=180)
            check(reset.returncode == 0, 'Windows LPAC probe cleanup failed')


def exercise(ctl, args, target):
    if args.native_backend:
        ctl.env['ACHBIT_DEBUG_WINDOWS_SANDBOX'] = args.native_backend
        status = json.loads(fixture.local(ctl, ctl.kernel, '--workspace-sandbox-status'))
        check(status.get('backend') == args.native_backend and status.get('available'), status)
        ctl.report['native'] = status
    template = ctl.root / 'empty-template'
    template.mkdir()
    ctl.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1', GIT_TEMPLATE_DIR=str(template))
    fixture.local(ctl, 'git.exe', 'init', '-q', '-b', 'wsl-test', '.')
    (ctl.ws / 'seed').write_bytes(b'worker\n')
    (ctl.ws / '中文 fixture').mkdir()
    owner = next(csv.reader(fixture.local(ctl, 'whoami.exe', '/user', '/fo', 'csv', '/nh').splitlines()))[1]
    fixture.local(ctl, 'icacls.exe', ctl.ws, '/setowner', '*' + owner, '/T', '/Q')
    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Proxy) as proxy:
        proxy.observed = False
        thread = threading.Thread(target=proxy.serve_forever, daemon=True)
        thread.start()
        ctl.env.update(HTTP_PROXY=f'http://127.0.0.1:{proxy.server_port}', NO_PROXY='localhost,127.0.0.1')
        steps = [
            ('git', {'command': 'set -e; test "$PWD" = "$(git rev-parse --show-toplevel)"; '
                                'test "$PWD" = "$(git -C "中文 fixture" rev-parse --show-toplevel)"; '
                                'git status --porcelain=v1 | grep -Fxq "?? seed"; cat seed; git branch --show-current'}),
            ('offline', {'command': OFFLINE}),
            ('roundtrip', {'command': ONLINE.replace('PORT', str(proxy.server_port)),
                           'requestNetworkPermission': 'Only the temporary loopback echo service and local proxy.'}),
            ('expired', {'command': OFFLINE}),
            ('pty', {'command': 'test -t 0 && test -t 1 && read -r input && test "$input" = fixture-line && echo wsl-tty-ok',
                     'terminal': {'stdin': 'fixture-line\n'}, 'timeout': 10}),
            ('timeout', {'command': 'sleep 10', 'timeout': 1}),
        ]
        try:
            _, _, events, approved = fixture.run_session(
                ctl, 'wsl', 'powershell7', lambda *_: steps, approve, lambda c: project(c, target))
            check(approved, 'network decision missing')
            passed = True
            expected = {'git': 'worker\nwsl-test', 'roundtrip': 'roundtrip', 'offline': 'offline', 'expired': 'offline'}
            for label, _, record, out in fixture.observations(steps, events):
                env = out.get('environment') or {}
                result = out.get('stdout', '').strip()
                ok = (out.get('sandboxBackend') == 'bubblewrap' and out.get('executionScope') == 'workspace'
                      and env.get('executionTarget') == {'kind': 'wsl', 'distribution': args.distribution}
                      and env.get('networkAccess') == (label == 'roundtrip')
                      and (out.get('timedOut') is True if label == 'timeout'
                           else out.get('exitCode') == 0 and env.get('terminal') is True
                           and 'wsl-tty-ok' in result.splitlines() if label == 'pty'
                           else out.get('exitCode') == 0 and result == expected[label]))
                ctl.report['cases'].append({'case': label, 'passed': ok, 'environment': env,
                                            'exit': out.get('exitCode'), 'timedOut': out.get('timedOut')})
                print('PASS' if ok else 'FAIL', label, flush=True)
                if not ok:
                    print(str(record.get('error'))[:300], out.get('stderr', '')[:400], flush=True)
                    passed = False
            check(passed and proxy.observed, 'WSL execution or proxy round trip failed')
        finally:
            try:
                ctl.shutdown()
            finally:
                proxy.shutdown()
                thread.join(2)
                ctl.report.update(target=target, loopbackObserved=proxy.observed)
                qa.dump(ctl.evidence / 'wsl.json', ctl.report)


if __name__ == '__main__':
    main()
