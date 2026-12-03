#!/usr/bin/env python3
"""Check the unpacked normal Windows product, keeping its original PATH. No real remote, credential helper, or user config is consulted by the fixture."""
import argparse
import csv
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
from contextlib import closing


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--artifact', required=True, type=Path)
    ap.add_argument('--commit', required=True)
    ap.add_argument('--work-root', type=Path, help='Existing short parent for the disposable state and repository.')
    args = ap.parse_args()
    pkg = args.artifact.resolve(strict=True)
    meta = json.loads((pkg / 'BUILDINFO.json').read_bytes())
    assert os.name == 'nt' and meta['buildKind'] == 'normal' and meta['debugControl'] is False and meta['sourceCommit'] == args.commit
    binary = pkg / 'libexec/workspace-git/bin/git.exe'
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    installed = shutil.which('git.exe')
    assert installed and Path(installed).resolve() != binary and not (pkg / 'libexec/commands/git.exe').exists()
    for key in list(os.environ):
        if key.upper().startswith(('ACHBIT_', 'GIT_', 'GCM_', 'WEBVIEW2_', 'OTEL_')) or key.lower() in ('http_proxy', 'https_proxy', 'all_proxy', 'node_options'):
            del os.environ[key]
    # This fixture can itself be launched by an agent. Its TEMP is then an already
    # deeply nested per-command workspace; keep the separate SQL/output tree short.
    parent = (args.work_root or Path(os.environ['LOCALAPPDATA']) / 'Temp').resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ab-wgit-', dir=parent) as directory:
        root = Path(directory).resolve(); ws = root / 'project'; state = root / 'state'; tmp = root / 'tmp'; template = root / 'template'
        for path in (ws, tmp, template): path.mkdir()
        (ws / '中文').mkdir()
        os.environ.update(ACHBIT_USER_ROOT=str(state), ACHBIT_RUNTIME_DIR=str(pkg), ACHBIT_E2E_NODE=str(pkg / 'node/bin/node.exe'),
            ACHBIT_E2E_DAEMON=str(pkg / 'achbit-kernel.exe'), ACHBIT_E2E_CLI=str(pkg / 'achbit-cli.exe'), ACHBIT_E2E_TUI=str(pkg / 'achbit-tui.exe'),
            ACHBIT_E2E_SESSION_BRIDGE=str(pkg / 'session-core/dist/sessionServiceBridge.js'), TEMP=str(tmp), TMP=str(tmp), NO_PROXY='localhost,127.0.0.1',
            GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=str(root / 'host-fixture.gitconfig'), GIT_TEMPLATE_DIR=str(template), GIT_TERMINAL_PROMPT='0')
        import support as f
        f.ROOT = ws
        def host(*argv, expected=0):
            r = subprocess.run(argv, cwd=ws, capture_output=True, encoding='utf8', errors='replace', timeout=90)
            assert r.returncode == expected, (Path(argv[0]).name, r.returncode); return r.stdout.strip()
        host(installed, 'config', '--global', 'achbitfixture.private', 'host-fixture-only')
        assert host(binary, 'config', '--global', '--get', 'achbitfixture.private') == 'host-fixture-only'
        host(installed, 'init', '-q', '-b', 'workspace-test', '.'); (ws / 'seed').write_text('seed\n')
        host(installed, 'add', 'seed'); host(installed, '-c', 'user.name=Fixture', '-c', 'user.email=fixture@localhost', '-c', 'commit.gpgsign=false', 'commit', '-qm', 'seed')
        seed = host(installed, 'rev-parse', 'HEAD'); ref = 'refs/tags/product-ok'; tags = ws / '.git/refs/tags'
        owner = next(csv.reader(host('whoami', '/user', '/fo', 'csv', '/nh').splitlines()))[1]
        host('icacls', ws, '/setowner', '*' + owner, '/T', '/Q')  # Fixture only; no access grants.
        def tag_dacl(): return host('pwsh', '-NoProfile', '-Command', "(Get-Acl '.git/refs/tags').GetSecurityDescriptorSddlForm('Access')")
        class Provider(f.MockProviderHandler):
            def do_POST(self):
                try:
                    body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                    if self.respond_to_title(body): return
                    n, names, results = self.provider_state.inspect(body)
                    self.send_response(200); self.send_header('content-type', 'text/event-stream'); self.send_header('connection', 'close'); self.end_headers()
                    if n == 1: self._send_tool_calls([('check', names['bash'], self.server.operation)])
                    else:
                        assert n < 6 and 'check' in results
                        self._send_text('product-check-finished')
                except BaseException as e: self.provider_state.record_failure(e); self.close_connection = True
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider); server.provider_state = f.ProviderState(ws)
        thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start(); daemon = f.OwnedDaemon(state)
        def check(label, command, *, approve=False, expected=0):
            srv_state = f.ProviderState(ws); server.provider_state = srv_state; server.operation = {'command': command}
            if approve: server.operation['requestFileAccess'] = {'gitMetadataWrite': ['refs/tags'], 'reason': 'Create the named local fixture tag once.'}
            sid = f.create_session(daemon, ws)['sessionId']
            r = f.cli(daemon, sid, 'Run the one fixture check: ' + label, 5 if approve else 0, run_timeout_seconds=90)
            if approve:
                v = f.projection(daemon, sid)['pendingApproval']['preview']; op = v['operation']
                assert op['toolName'] == 'powershell' and op['executionScope'] == 'workspace' and op['arguments']['command'] == command
                norm = lambda p: Path(p.removeprefix('\\\\?\\')).resolve()
                assert norm(op['workspaceRoot']) == ws and [norm(p) for p in v['fileAccess']['write']] == [tags] and not v['fileAccess']['read']
                assert v['approvalReviewer'] == 'user' and not v['authorizationScopes'] and len(v['authorizationContext']['gitTagDirectoryIds']) == 4
                r = f.cli(daemon, sid, '/reply 1', run_timeout_seconds=90)
            srv_state.assert_healthy(); assert 'product-check-finished' in r.stdout
            def terminal():
                with closing(f.sqlite_read_only(state / 'data/agent-runtime/session.sqlite3')) as db:
                    events = [(k, json.loads(p)) for k,p in db.execute('SELECT event_type,payload_json FROM session_events WHERE session_id=? ORDER BY sequence', (sid,))]
                req = [p for k,p in events if k == 'tool.requested']; assert len(req) == 1 and req[0]['input']['command'] == command
                decisions = [p['decision'] for k,p in events if k == 'approval.resolved']; assert decisions == (['allow'] if approve else [])
                out = next(p['record']['output'] for k,p in events if k == 'tool.completed')
                if job := out.get('job'):
                    jobs = [p['job'] for k,p in events if k == 'process.updated' and p['job']['jobId'] == job['jobId'] and p['job']['status'] != 'active']
                    if not jobs: return None
                    out = jobs[-1]['result']
                return out
            out = f.wait_until(terminal, 30, 'No matching terminal job'); facts = out['details']['sandbox']
            assert out.get('executionScope') == 'workspace' and facts.get('actualBackend') == 'windows-lpac' and facts.get('networkGranted') is False and facts.get('processReaped') is True, (label, facts.get('phase'), facts.get('operation'), facts.get('reasonCode'))
            assert out['environment']['pathSource'] == 'preparedRunEnvironmentWithBundledGit' and out['exitCode'] == expected, (label, out.get('exitCode'), facts.get('reasonCode'))
            print('PASS', label, 'exit', expected, flush=True); return out
        cleanup = False
        try:
            f.write_configuration(state, f'http://127.0.0.1:{server.server_port}/v1', {'agent.windows.shell':'powershell7','agent.permissions.shell':'ask',
                'agent.permissions.shellAccess':'workspace','agent.permissions.workspaceMutation':'plan','agent.permissions.external':'deny','agent.permissions.networkRead':'deny','gui.autoUpdate':False})
            daemon.start(); cleanup = True
            identity = check('resolved executable', "$ErrorActionPreference='Stop'; $p=(Get-Command git.exe).Source; [ordered]@{path=$p; hash=(Get-FileHash -LiteralPath $p).Hash; version=(git --version)} | ConvertTo-Json -Compress; exit $LASTEXITCODE")
            i = json.loads(identity['stdout']); assert Path(i['path']).resolve() == binary and i['hash'].lower() == digest and i['version'].endswith('.achbit.1')
            assert check('branch','git branch --show-current; exit $LASTEXITCODE')['stdout'].strip() == 'workspace-test'
            assert Path(check('root', 'git rev-parse --show-toplevel; exit $LASTEXITCODE')['stdout'].strip()).resolve() == ws
            assert Path(check('unicode subdirectory root', "Set-Location -LiteralPath '中文'; git rev-parse --show-toplevel; exit $LASTEXITCODE")['stdout'].strip()).resolve() == ws
            config = check('host config isolated', 'git config --global --get achbitfixture.private; exit $LASTEXITCODE', expected=1); assert not config['stdout'].strip()
            before = tag_dacl(); assert before.startswith('D:')
            check('approved tag', 'git update-ref '+ref+' '+seed+'; exit $LASTEXITCODE', approve=True)
            assert host(installed, 'show-ref', '--hash', '--verify', ref) == seed and (tags / 'product-ok').read_text().strip() == seed and not (tags / 'product-ok.lock').exists()
            denial = check('tag without renewed approval', 'git update-ref refs/tags/not-approved '+seed+'; exit $LASTEXITCODE', expected=128)
            assert denial['details']['sandbox']['reasonCode'] == 'windows_git_tag_lock_reported' and not any((tags / ('not-approved' + ext)).exists() for ext in ('','.lock')) and tag_dacl() == before
        finally:
            try: daemon.close()
            finally:
                server.shutdown(); server.server_close(); thread.join(3)
                if cleanup:
                    dirs = json.loads(host(f.DAEMON_BINARY, '--user-directories')); assert Path(dirs['dataDir']).resolve() == state/'data'
                    host(f.DAEMON_BINARY, '--workspace-sandbox-reset')
        assert Path(shutil.which('git.exe')).resolve() == Path(installed).resolve()
        print('Verified normal package Git identity, repository contents, config isolation, tag/directory ACL and unchanged Host resolution.')

if __name__ == '__main__': main()
