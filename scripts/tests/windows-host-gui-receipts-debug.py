#!/usr/bin/env python3
"""Opt-in Windows Debug smoke, no production root, credentials, remote model or system-wide cleanup.

  python windows-host-gui-receipts-debug.py --artifact PACKAGE --commit FULL_SOURCE_SHA
  Default: --phase p0. Use --phase combined to verify delivery facts alongside Shell rows.
  Optional: --work-root NEW_DISPOSABLE_DIR --cases bg-locked-0,fg-locked-7

One real GUI, one loopback fixture, one fresh Session and one exact one-shot approval per command.
Reports, original requests/records and WebView screenshots stay in the printed private directory.
Do not run concurrently with another GUI automation task on the same desktop.
"""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import http.server
import importlib.util
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from contextlib import closing
from ctypes import wintypes as W
from types import SimpleNamespace
from urllib.parse import urlsplit


MODES = [f'{mode}-{cleanup}-{code}' for mode in ('fg', 'bg') for cleanup in ('locked', 'clean') for code in (0, 7)] + ['cancel', 'denied']
SHELL_RUNNING = '[data-shell-status="agent.run.status.running"]'
SHELL_UNFINISHED = '[data-shell-status="agent.tool.shell.incomplete"]'
QUIET_HEADING = '.local-agent__tool-entry-heading:not(:has([data-process-delivery], [data-shell-status]))'
TERMINAL = ('completed', 'failed', 'cancelled', 'indeterminate', 'denied')

def check(condition, fact):
    if not condition:
        raise AssertionError(str(fact))


def dump(path, obj):
    path.write_text(json.dumps(obj, indent=2, ensure_ascii=False, default=str) + '\n', encoding='utf8')


def load(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def digest(path):
    with path.open('rb') as file:
        return hashlib.file_digest(file, 'sha256').hexdigest()


def ms():
    return time.time_ns() // 1_000_000


def winpath(value):
    return Path(str(value).removeprefix('\\\\?\\')).resolve()


def owned(path, root):
    path = winpath(path)
    check(path.is_relative_to(root.resolve()) and path != root.resolve(), f'Path outside isolated root: {path}')
    return path


def until(get, seconds, reason):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        value = get()
        if value:
            return value
        time.sleep(.045)
    raise TimeoutError(reason)


class Win:
    """Observe an already-known PID; handle grants no signal, terminate or VM access."""
    def __init__(self):
        lib = ctypes.WinDLL('kernel32', use_last_error=True)
        def bind(name, result, *args):
            op = getattr(lib, name); op.argtypes = args; op.restype = result
            return op
        self.op = bind('OpenProcess', W.HANDLE, W.DWORD, W.BOOL, W.DWORD)
        self.wait = bind('WaitForSingleObject', W.DWORD, W.HANDLE, W.DWORD)
        self.query = bind('QueryFullProcessImageNameW', W.BOOL, W.HANDLE, W.DWORD, W.LPWSTR, ctypes.POINTER(W.DWORD))
        self.code = bind('GetExitCodeProcess', W.BOOL, W.HANDLE, ctypes.POINTER(W.DWORD))
        self.file = bind('CreateFileW', W.HANDLE, W.LPCWSTR, W.DWORD, W.DWORD, W.LPVOID, W.DWORD, W.DWORD, W.HANDLE)
        self.close = bind('CloseHandle', W.BOOL, W.HANDLE)

    def observe(self, pid, expected):
        check(isinstance(pid, int) and 0 < pid <= 0xffffffff, 'Unusable witness PID')
        h = self.op(0x00100000 | 0x1000, False, pid)
        if not h:
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            buf = ctypes.create_unicode_buffer(32768); size = W.DWORD(len(buf))
            check(self.query(h, 0, buf, ctypes.byref(size)), 'OS image query failed')
            check(winpath(buf.value) == winpath(expected), ['OS image drift', buf.value, expected])
            check(self.wait(h, 0) == 258, 'Process already exited before disk witness')
            return h
        except BaseException:
            self.close(h); raise

    def lock_one(self, path):
        # OPEN_EXISTING, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, deliberately no FILE_SHARE_DELETE.
        h = self.file(str(path), 0x80000000, 1 | 2, None, 3, 0x80, None)
        if h in (None, ctypes.c_void_p(-1).value):
            raise ctypes.WinError(ctypes.get_last_error())
        return h


class Control:
    def __init__(self, a):
        check(sys.platform == 'win32' and __debug__, 'Use Windows and ordinary (not -O) Python')
        self.pkg = Path(a.artifact).resolve(strict=True)
        self.build = load(self.pkg / 'BUILDINFO.json')
        check(re.fullmatch('[a-fA-F0-9]{40}', a.commit) and self.build.get('sourceCommit') == a.commit.lower(), 'Expected source commit does not match BUILDINFO')
        check(self.build.get('platform') == 'win64' and self.build.get('buildKind') == 'debug' and self.build.get('debugControl') is True, 'Not a win64 Debug-control package')
        names = ('Achbit-Debug.exe', 'achbit-cli.exe', 'achbit-kernel.exe', 'achbit-tui.exe', 'session-core/dist/debug/sessionServiceBridge.js', 'web-achbit-gui/index.html')
        self.hashes = {name: digest(self.pkg / name) for name in names}
        check(not (self.pkg / 'Achbit.exe').exists(), 'Refusing mixed ordinary/Debug package')
        repo = Path(__file__).resolve().parents[2]
        if a.work_root:
            self.root = Path(a.work_root).resolve()
            check(self.root.is_absolute() and not self.root.exists() and self.root.parent.is_dir(), 'Supply a NEW leaf in a previously authorized directory')
            check(not any((p / '.git').exists() for p in (self.root, *self.root.parents)), 'Disposable runtime data must be outside all Git worktrees')
            check(not self.root.is_relative_to(self.pkg) and not self.root.is_relative_to(repo), 'Fixture overlaps package or checkout')
            self.root.mkdir()
        else:
            # Avoid an agent shell's transient per-call TEMP; use the stable, user-owned Windows Temp.
            base = Path(os.environ['LOCALAPPDATA']).resolve() / 'Temp'
            check(base.is_dir(), 'Missing user Temp; supply an authorized --work-root')
            self.root = Path(tempfile.mkdtemp(prefix='achbit-win-smoke-', dir=base)).resolve()
        self.ws = self.root / 'project'; self.state = self.root / 'state'; self.tmp = self.root / 'host-tmp'
        self.ws.mkdir(); self.tmp.mkdir(); self.evidence = self.root / 'evidence'; self.evidence.mkdir()
        self.cli = self.pkg / 'achbit-cli.exe'; self.kernel = self.pkg / 'achbit-kernel.exe'
        self.env = {k: v for k, v in os.environ.items() if not k.upper().startswith(('ACHBIT_', 'WEBVIEW2_', 'GIT_CONFIG_', 'OTEL_')) and k.lower() not in ('http_proxy', 'https_proxy', 'all_proxy', 'node_options')}
        self.env.update(ACHBIT_USER_ROOT=str(self.state), ACHBIT_RUNTIME_DIR=str(self.pkg), ACHBIT_KERNEL_BIN=str(self.kernel),
                        ACHBIT_E2E_DAEMON=str(self.kernel), ACHBIT_E2E_CLI=str(self.cli), ACHBIT_E2E_TUI=str(self.pkg / 'achbit-tui.exe'),
                        ACHBIT_E2E_SESSION_BRIDGE=str(self.pkg / names[4]), ACHBIT_LLM_API_KEY='localhost-fixture-only',
                        WEBVIEW2_USER_DATA_FOLDER=str(self.root / 'webview'), NO_PROXY='127.0.0.1,localhost', TEMP=str(self.tmp), TMP=str(self.tmp))
        for key in ('ACHBIT_E2E_DAEMON', 'ACHBIT_E2E_CLI', 'ACHBIT_E2E_TUI', 'ACHBIT_E2E_SESSION_BRIDGE'):
            os.environ[key] = self.env[key]
        sys.dont_write_bytecode = True
        spec = importlib.util.spec_from_file_location('receipt_test_support', Path(__file__).with_name('support.py'))
        self.f = importlib.util.module_from_spec(spec); spec.loader.exec_module(self.f)
        self.win = Win(); self.handles = {}; self.sessions = set(); self.seq = 0; self.endpoint = None
        self.report = {'build': self.build, 'package': str(self.pkg), 'sha256': self.hashes, 'state': str(self.state), 'workspace': str(self.ws), 'cases': []}
        print('QA_ROOT=' + str(self.root), flush=True)

    def run(self, argv, timeout=50, cwd=None):
        return subprocess.run([str(x) for x in argv], env=self.env, cwd=cwd or self.ws, capture_output=True,
                              encoding='utf8', errors='replace', timeout=timeout, creationflags=subprocess.CREATE_NO_WINDOW)

    def debug(self, *words, params=None, timeout=55, soft=False):
        args = [self.cli, 'debug', *words, '--state-root', self.state]
        if params is not None:
            self.seq += 1; p = self.evidence / f'input-{self.seq}.json'; dump(p, params); args += ['--params', '@' + str(p)]
        p = self.run(args, timeout)
        if p.returncode and not soft:
            # Preserve failed GUI receipts too; their screenshot may explain an unmet observation.
            self.seq += 1; (self.evidence / f'failed-debug-{self.seq}.txt').write_text(p.stdout + '\n' + p.stderr, encoding='utf8')
            raise AssertionError((words[:2], p.returncode, p.stderr[-850:], p.stdout[-300:]))
        if p.stdout.strip():
            return json.loads(p.stdout)
        raise RuntimeError((words[:2], p.returncode, p.stderr[-900:]))

    def launch(self, *, gui=True):
        d = self.run([self.kernel, '--user-directories'])
        check(d.returncode == 0, d.stderr[:400]); dirs = json.loads(d.stdout)
        for prop, folder in [('dataDir', 'data'), ('tempDir', 'tmp'), ('configDir', 'config'), ('cacheDir', 'cache'), ('logDir', 'logs')]:
            check(winpath(dirs[prop]) == self.state / folder, ('Wrong private directory', prop, dirs[prop]))
        self.report['directories'] = dirs
        v = self.debug('launch', '--artifact', str(self.pkg), '--workspace', str(self.ws), *([] if gui else ['--headless']), timeout=120)
        check(v['ownsHost'] is True and winpath(v['artifact']) == self.pkg and winpath(v['stateRoot']) == self.state and winpath(v['workspace']) == self.ws, 'Launch identity mismatch')
        con = load(self.state / 'data/agent-runtime/host-connection.json'); ident = con['identity']; url = urlsplit(ident['address'])
        check(url.scheme == 'http' and url.hostname == '127.0.0.1' and url.port and url.username is None and v['instanceId'] == ident['instanceId'], 'Not the owned loopback Host')
        self.endpoint = SimpleNamespace(base_url=ident['address'], token=con['shellToken']); self.ident = ident['instanceId']
        self.handles['host'] = self.win.observe(ident['pid'], self.kernel)
        self.report['launch'] = {'hostPid': ident['pid'], 'instanceId': self.ident, 'guiPid': v.get('guiPid'), 'guiReady': v.get('gui')}
        if gui:
            self.handles['gui'] = self.win.observe(v['guiPid'], self.pkg / 'Achbit-Debug.exe')
            self.action('window.focus'); self.action('ui.overlay', {'enabled': False})

    def shutdown(self, *, exit_timeout_ms=12000):
        receipt = self.state / 'data/agent-runtime/debug-controller.json'
        try:
            if receipt.is_file():
                r = load(receipt)
                if r.get('ownsHost'):
                    check(winpath(r['artifact']) == self.pkg and winpath(r['workspace']) == self.ws, 'Will not stop a different instance')
                    if self.endpoint:
                        check(r['instanceId'] == self.ident, 'Ownership changed during test')
                        for sid in self.sessions:
                            p = self.proj(sid); run = p.get('run') or {}
                            if run.get('status') in ('waiting', 'running'):
                                self.debug('task', 'cancel', params={'sessionId': sid, 'runId': run['runId']})
                    stop = self.debug('stop', timeout=100); self.report['shutdown'] = stop
                    check(stop.get('accepted') and stop.get('cleanupComplete'), 'Matching Host did not finish cleanup')
                    self.report['osProcessExited'] = {name: self.win.wait(h, exit_timeout_ms) == 0 for name, h in self.handles.items()}
                    check(all(self.report['osProcessExited'].values()) and self.debug('instances') == {'instances': []}, 'Owned GUI/Host still running')
        finally:
            for h in self.handles.values(): self.win.close(h)
            self.handles.clear()

    def proj(self, sid):
        return self.f.projection(self.endpoint, sid)

    def action(self, name, args=None, full=False):
        return self.debug('action', '--target', 'main', '--name', name, '--observation', 'full' if full else 'state', params={'args': args or {}})

    def actions(self):
        return self.debug('surfaces', 'actions', '--target', 'main')['actions']

    def click(self, action_id, target):
        return self.action('ui.action', {'actionId': action_id, 'target': target})

    def db(self, sid):
        rt = self.state / 'data/agent-runtime'
        with closing(self.f.sqlite_read_only(rt / 'session.sqlite3')) as db:
            events = [dict(n=n, at=at, callId=c, type=t, payload=json.loads(j)) for n, at, c, t, j in db.execute(
                'select sequence,occurred_at,call_id,event_type,payload_json from session_events where session_id=? order by sequence', (sid,))]
        with closing(self.f.sqlite_read_only(rt / 'tool-record.sqlite3')) as db:
            records = [json.loads(r[0]) for r in db.execute('select record_json from tool_records where session_id=?', (sid,))]
        return events, records


def fixture_script(c):
    # The short outer command fits the GUI card. Approval checks this file's exact hash before dispatch.
    return f"""$ErrorActionPreference = 'Stop'
$b = Join-Path $PWD '{c.label}'
[IO.File]::WriteAllText((Join-Path $b 'saved.txt'),'{c.nonce}')
[IO.File]::WriteAllText((Join-Path $env:TEMP 'fixture-lock.txt'),'{c.nonce}')
$m = @{{pid=$PID; cwd=$PWD.ProviderPath; tmp=$env:TEMP; nonce='{c.nonce}'}} | ConvertTo-Json -Compress
[IO.File]::WriteAllText((Join-Path $b 'owner.part'),$m)
[IO.File]::Move((Join-Path $b 'owner.part'),(Join-Path $b 'owner.json'))
Write-Output 'stdout:{c.nonce}'
[Console]::Error.WriteLine('stderr:{c.nonce}')
$d = [DateTime]::UtcNow.AddSeconds(80)
while (-not [IO.File]::Exists((Join-Path $b 'release'))) {{
  if ([DateTime]::UtcNow -gt $d) {{ throw 'private QA gate expired' }}
  Start-Sleep -Milliseconds 10
}}
[IO.File]::WriteAllText((Join-Path $b 'after-release.txt'),'{c.nonce}')
exit {c.exit}
"""


class Case:
    def __init__(self, ctl, label):
        self.ctl = ctl; self.label = label; self.workspace = ctl.ws; self.nonce = secrets.token_hex(8)
        self.dir = ctl.ws / label; self.dir.mkdir(); self.rec = ctl.evidence / label; self.rec.mkdir()
        self.exit = 7 if label.endswith('-7') else 0; self.bg = label.startswith('bg-') or label == 'cancel'
        self.locked = '-locked-' in label; self.delivery = ctl.phase == 'combined' and label == 'bg-locked-0'
        self.script = self.dir / 'fixture.ps1'; self.script.write_text(fixture_script(self), encoding='utf-8-sig'); self.hash = digest(self.script)
        self.input = {'command': f"& './{label}/fixture.ps1'; exit $LASTEXITCODE", 'timeout': 95,
                      'requestHostPermission': 'Run exactly this private receipt fixture once; no network, external files or other programs.'}
        self.active = threading.Event(); self.return_model = threading.Event(); self.os_ready = threading.Event()
        self.allow_cancel = threading.Event(); self.release = threading.Event(); self.http = threading.Event(); self.abort = threading.Event()
        self.fstate = ctl.f.ProviderState(ctl.ws); self.wire = None; self.job = None; self.scratch = None; self.lock_handle = None
        self.error = None; self.watch = None; self.trace = {}; self.screens = {}; self.sid = None; self.aid = None

    def witness(self):
        h = None; ctl = self.ctl
        try:
            marker = self.dir / 'owner.json'
            until(lambda: marker.is_file() or self.abort.is_set(), 34, 'Shell never saved its owner receipt')
            if self.abort.is_set(): return
            m = load(marker); check(m['nonce'] == self.nonce and winpath(m['cwd']) == self.workspace and (self.dir / 'saved.txt').read_text() == self.nonce, 'Wrong saved bytes/cwd')
            self.scratch = p = owned(m['tmp'], ctl.state / 'tmp')
            check(p.parent == ctl.state / 'tmp' and re.fullmatch(r'achbit-agent-shell-com\.achbit\.process-scope\.\d+\.\d+\.\d+', p.name), ('Not this invocation scratch', p))
            lock = p / 'fixture-lock.txt'; check(owned(lock, p) == lock and lock.read_text() == self.nonce, 'Wrong lock-file content')
            h = ctl.win.observe(m['pid'], shutil.which('pwsh')); self.trace.update(pid=m['pid'], savedAt=ms(), nativeAliveAfterSave=True, scratch=str(p))
            if self.locked:
                self.lock_handle = ctl.win.lock_one(lock); self.trace['shareDelete'] = False
            self.os_ready.set()
            if self.bg and self.label != 'cancel': check(self.release.wait(65), 'Observer release gate expired')
            if self.label != 'cancel': (self.dir / 'release').write_text('go'); self.trace['releaseAt'] = ms()
            check(ctl.win.wait(h, 90000) == 0, 'OS process not signalled')
            code = W.DWORD(); check(ctl.win.code(h, ctypes.byref(code)), 'Native exit unavailable')
            self.trace.update(osExitAt=ms(), osExitCode=code.value)
        except BaseException as e:
            self.error = e; self.os_ready.set()
        finally:
            if h: ctl.win.close(h)

    def wait(self, event, label, timeout=40):
        def ready():
            if self.error: raise self.error
            self.fstate.assert_healthy(); return event.is_set()
        until(ready, timeout, label)

    def finish(self):
        self.abort.set(); self.release.set(); self.allow_cancel.set(); self.return_model.set()
        if self.watch:
            self.watch.join(4)
        if self.lock_handle:
            self.ctl.win.close(self.lock_handle); self.lock_handle = None
            # Never sweep a parent or remove unrelated files. Preserve unexpected residuals as evidence.
            p = owned(self.scratch, self.ctl.state / 'tmp'); f = p / 'fixture-lock.txt'
            if f.is_file() and owned(f, p) == f and f.read_text() == self.nonce: f.unlink()
            if p.is_dir():
                self.trace['postUnlockRemainder'] = [x.name for x in p.iterdir()]
                if not self.trace['postUnlockRemainder']: p.rmdir()
            self.trace['fixtureRemovedOwnResidue'] = not p.exists()
        if self.sid:
            events, records = self.ctl.db(self.sid); dump(self.rec / 'session-events.json', events); dump(self.rec / 'kernel-records.json', records)
        dump(self.rec / 'trace.json', self.trace)


def make_handler(ctl):
    f = ctl.f
    class Provider(f.MockProviderHandler):
        @property
        def provider_state(self): return self.server.case.fstate
        def do_POST(self):
            c = self.server.case
            try:
                check(self.client_address[0] == '127.0.0.1' and self.path == '/v1/chat/completions', 'Not the local deterministic profile')
                n = int(self.headers['Content-Length']); check(0 < n < 6 << 20, 'Oversized model input'); raw = self.rfile.read(n); body = json.loads(raw)
                if self.respond_to_title(body): return
                count, names, results = c.fstate.inspect(body)
                (c.rec / f'provider-{count}.json').write_bytes(raw); check(count <= 5, 'Unexpected model turn/retry')
                def headers():
                    self.send_response(200); self.send_header('content-type', 'text/event-stream'); self.send_header('connection', 'close'); self.end_headers()
                if count == 1:
                    headers(); self._send_tool_calls([('fixture-exec', names['bash'], c.input)]); return
                raw_receipt = results['fixture-exec']; box = raw_receipt.get('result', raw_receipt)
                job = box.get('job', box) if isinstance(box, dict) else {}
                notices = [x['process'] for x in f.json_payloads(body) if isinstance(x.get('process'), dict) and x['process'].get('jobId') == job.get('jobId') and x['process'].get('status') in TERMINAL]
                if job.get('status') == 'active' and not notices and 'fixture-cancel' not in results:
                    check(count == 2 and c.bg, 'An expected foreground command was auto-managed, or duplicate active receipt')
                    c.job = job['jobId']; c.trace['activeHttpAt'] = ms(); c.active.set()
                    if c.label == 'cancel':
                        check(c.allow_cancel.wait(70), 'Cancel owner was never observed')
                        proc = next(t['function']['name'] for t in body['tools'] if t['function']['parameters'].get('properties', {}).get('action', {}).get('enum') == ['start','wait','status','cancel'])
                        headers(); self._send_tool_calls([('fixture-cancel', proc, {'action':'cancel','jobId':c.job})]); return
                    headers(); self._send_text('Fixture is waiting for the owned process.'); return
                c.wire = notices[-1] if notices else results.get('fixture-cancel', raw_receipt)
                c.trace.update(terminalHttpAt=ms(), terminalHttpOrdinal=count, terminalCarrier='process' if notices else 'tool'); c.http.set()
                if c.delivery: check(c.return_model.wait(70), 'No GUI pending-state observation before model response')
                headers(); self._send_text('fixture-finished-' + c.label)
            except (BrokenPipeError, ConnectionResetError):
                if not c.abort.is_set(): c.fstate.record_failure(RuntimeError('Provider disconnected'))
                self.close_connection = True
            except BaseException as ex:
                c.fstate.record_failure(ex); self.close_connection = True
                try: self.send_error(500)
                except OSError: pass
    return Provider


def exact_approval(c, approval):
    preview = approval['preview']; op = preview['operation']; args = dict(op['arguments'])
    check(args.pop('executionScope', None) == 'host' and args.pop('workspaceMode', None) == 'write', ('Unexpected execution binding', op))
    check(op['toolName'] == 'powershell' and op['executionScope'] == 'host' and winpath(op['workspaceRoot']) == c.workspace, ('Unexpected approval binding', op))
    check(args == c.input and preview.get('approvalReviewer') == 'user' and not preview.get('fileAccess') and digest(c.script) == c.hash, ('Not our exact one-time command', op))
    check(not set(preview.get('effects', [])) & {'network'} and preview.get('authorizationScope') == 'runHostShell', 'Unexpected network or non-Host approval')


def open_card(c):
    ctl = c.ctl; p = ctl.proj(c.sid)
    a = [x for x in p['activities'] if x.get('callId') == c.call_id and x.get('kind') == 'tool']
    check(len(a) == 1, ('No unique tool activity for call', c.call_id)); c.aid = a[0]['activityId']
    def target(action, **params): return {'actionId': action, 'target': {'sessionId': c.sid, **params}}
    def find(catalog, spec): return [x for x in catalog if x.get('actionId') == spec['actionId'] and all(x.get('target', {}).get(k) == v for k, v in spec['target'].items())]
    alt = target('navigation.sidebar.open-session'); catalog = ctl.actions()
    # Selecting the session is idempotent; it never submits a task or answers a decision.
    if not find(catalog, target('conversation.tool.toggle', activityId=c.aid)) and not find(catalog, target('conversation.tool-group.toggle')):
        until(lambda: find(ctl.actions(), alt), 10, 'Real GUI sidebar did not mount this session'); ctl.click(alt['actionId'], alt['target'])
    entry = target('conversation.tool.toggle', activityId=c.aid)
    opened_round = False
    def mounted():
        nonlocal opened_round
        actions = ctl.actions()
        if find(actions, entry) or find(actions, target('conversation.tool-group.toggle')): return actions
        # Completed rounds collapse their process section before we open a tool group.
        row = find(actions, target('conversation.round.toggle-process', roundKey=a[0]['runId']))
        if len(row) == 1 and not opened_round:
            check(ctl.proj(c.sid)['run']['runId'] == a[0]['runId'], 'Round binding changed')
            ctl.click(row[0]['actionId'], row[0]['target']); opened_round = True
        dump(c.rec/'pending-actions.json', actions)
    catalog = until(mounted, 18, 'Selected session did not render its tool group or activity')
    if not find(catalog, entry):
        groups = find(catalog, target('conversation.tool-group.toggle'))
        check(0 < len(groups) <= 3, ('Missing or ambiguous owned tool groups', [g['target'] for g in groups]))
        groups.sort(key=lambda x: x['target'].get('groupId') != c.aid)
        for group in groups:
            # Never replay toggles: only click a currently collapsed disclosure.
            sel = group['selector'] + '[aria-expanded="false"]'
            observed = ctl.debug('action','--target','main','--name','wait','--observation','state',params={'args':{'waitFor':{'selector':sel,'visible':True,'timeoutMs':50}}},soft=True)
            if (observed.get('result', {}).get('condition') or {}).get('matched'):
                ctl.click(group['actionId'], group['target'])
            catalog = ctl.actions()
            if find(catalog, entry): break
    matches = find(catalog, entry); check(len(matches) == 1, ('GUI did not mount exact tool entry', c.aid))
    selector = matches[0]['selector']; c.card = '.local-agent__tool-entry:has([data-conversation-disclosure=' + json.dumps('tool:' + c.aid) + '])'
    ctl.action('wait', {'waitFor':{'selector':selector,'visible':True}})
    # A completed round may remount its disclosures. Observe before toggling:
    # a retained, already-open card must not be closed by the fixture.
    opened = ctl.debug('action','--target','main','--name','wait','--observation','state', params={'args':{'waitFor':{'selector':selector,'attribute':'aria-expanded','equals':'true','timeoutMs':60}}},soft=True)
    if not opened.get('result',{}).get('condition',{}).get('matched'):
        ctl.click(entry['actionId'], entry['target'])
    ctl.action('wait', {'waitFor':{'selector':selector,'attribute':'aria-expanded','equals':'true'}})


def check_delivery(c, expected):
    def state():
        for activity in c.ctl.proj(c.sid)['activities']:
            if activity.get('callId') == c.call_id and activity.get('kind') == 'tool':
                process = activity.get('tool', {}).get('process', {})
                return process.get('jobId') == c.job and process.get('delivery') == expected
        return False

    until(state, 8, f'Missing {expected} delivery fact for {c.job}')


def capture(c, label, test, text, full=True):
    sel = c.card + ' ' + test if test else c.card
    args = {'waitFor':{'selector':sel,'visible':True,'text':text,'timeoutMs':8500}}
    r = c.ctl.action('wait', args, full=full); result = r['result']; after = result['after']
    check(result['condition']['matched'] and result['timing']['rendered'] and text in after['text'], ('Expected actual rendered GUI text', text))
    entry = {'operationId':r['operationId'],'activityId':c.aid,'selector':sel,'text':text,'at':r['acceptedAtMs'],'observedFrames':result['timing']['boundary']}
    if full:
        s = r['screenshot']; path = owned(s['contentRef'], c.ctl.state / 'data/debug/ui/captures'); data = path.read_bytes()
        check(s['range'] == 'webview-viewport' and data.startswith(b'\x89PNG\r\n\x1a\n') and len(data) > 1000, 'Missing actual GUI screenshot')
        (c.rec / (label + '.png')).write_bytes(data); entry['png'] = label + '.png'; entry['sha256'] = hashlib.sha256(data).hexdigest()
    (c.rec / (label+'-dom.txt')).write_text(after['text'], encoding='utf8'); dump(c.rec / (label+'-gui.json'), entry); c.screens[label] = entry


def validate(c, p):
    ctl = c.ctl; events, records = ctl.db(c.sid); cid = c.call_id
    complete = [e['payload']['record'] for e in events if e['type'] == 'tool.completed' and e['payload']['record']['callId'] == cid]
    check(len(complete) == 1, 'Unique Session raw record missing'); r = complete[0]
    k = [x for x in records if (x['callId'], x['attemptId']) == (cid, r['attemptId'])]; check(len(k) == 1, 'Unique Kernel raw record missing')
    for key in ('recordId','toolName','input','output','outcome','error'):
        check(k[0].get(key) == r.get(key), ('Kernel/Session mismatch', key))
    check(r['input']['command'] == c.input['command'] and r['toolName'] == 'powershell', 'Call input drift')
    jobs = [e['payload']['job'] for e in events if e['type'] == 'process.updated' and e['payload']['job']['callId'] == cid and e['payload']['job']['status'] in TERMINAL]
    check(bool(jobs) == c.bg, ('Foreground/managed boundary incorrect', c.label))
    if jobs:
        j = jobs[-1]; check(j['jobId'] == c.job == r['output']['job']['jobId'] and j['attemptId'] == r['attemptId'], 'Terminal identities differ')
        out, status, err = j.get('result') or {}, j['status'], (j.get('error') or {}).get('code')
    else: out, status, err = r.get('output') or {}, r['outcome'], (r.get('error') or {}).get('code')
    wire = c.wire; check(isinstance(wire, dict), 'No matching actual HTTP input')
    if c.label == 'denied':
        check(status == 'denied' and not jobs and wire.get('status') == 'denied' and wire.get('error',{}).get('code') == err, ('Denied control', status,err,wire))
        check(out.get('exitCode') is None and wire.get('exitCode') is None and not any(e['type']=='tool.started' and e['callId']==cid for e in events), 'Deny reported execution')
        check(not (c.dir/'owner.json').exists() and not (c.dir/'saved.txt').exists(), 'Denied command touched disk')
    elif c.label == 'cancel':
        check(status == 'cancelled' and wire.get('status') == 'cancelled' and out.get('exitCode') is None and wire.get('exitCode') is None, ('Cancelled control is not a native exit', status,out.get('exitCode'),wire))
        check(c.trace.get('osExitAt') and not (c.dir/'after-release.txt').exists(), 'Cancelled process continued past gate')
    else:
        cleanup = 'failed' if c.locked else 'removed'; expected = 'failed' if c.locked or c.exit else 'completed'
        code = 'powershell_exit_nonzero' if c.exit else 'shell_cleanup_failed' if c.locked else None
        host = (out.get('details') or {}).get('host') or {}
        check(status == expected and err == code and out.get('executionScope') == 'host' and out.get('exitCode') == c.exit, ('Raw Host outcome', status,err,out.get('exitCode')))
        check(host.get('commandOutcome') == 'exited' and (host.get('secondaryError') or {}).get('code') == ('shell_cleanup_failed' if c.locked and c.exit else None), ('Lost distinct command and cleanup causes',host))
        check(host.get('tempCleanup') == cleanup and host.get('v') == 1 and host.get('processReaped') is True and host.get('outputArchived') is True, ('Host cleanup facts', host))
        check('sandbox' not in out['details'] and 'executionResult' not in out['details'], 'Host result masquerading as workspace or nested surrogate')
        check(isinstance(out.get('durationMs'), int) and out['durationMs'] >= 0, 'Original duration missing')
        check(c.trace.get('osExitCode') == c.exit and (c.dir/'after-release.txt').read_text() == c.nonce and digest(c.script) == c.hash, 'OS/disk exit witness mismatch')
        check(c.scratch.exists() == c.locked, ('Wrong scratch on disk before handle release', c.scratch))
        for stream in ['stdout','stderr']:
            marker = stream + ':' + c.nonce; archive = owned(out['fullOutput'][stream]['path'], ctl.state)
            check(marker in out[stream] and marker.encode() in archive.read_bytes(), ('Missing original stream bytes', stream))
        # Successful, ordinary commands may retain a compact success shape. The separate cleanup/exit facts are mandatory on locked failures.
        if c.locked:
            check(wire.get('status') == expected and wire.get('exitCode') == c.exit and wire.get('executionScope') == 'host' and wire.get('commandOutcome') == 'exited' and wire.get('tempCleanup') == cleanup and wire.get('error',{}).get('code') == code, ('Actual model input lost Host outcome',wire))
            check(not {'paths','fullOutput','workspaceRoot','environment','executionResult'} & wire.keys(), 'Host transport metadata leaked into summary')
        else:
            compact = wire.get('result',wire); check(compact.get('exitCode') == c.exit, ('Model lost clean command exit',wire))
    events_of = lambda name:[e for e in events if e['type']==name]
    approved = [e['payload'] for e in events_of('approval.resolved') if e['payload'].get('approvalId') == c.approval_id]
    check(len(approved) == 1 and approved[0].get('decision') == ('deny' if c.label=='denied' else 'allow') and not approved[0].get('authorizationScope'), 'Expected one single-use user decision')
    check(not [r for r in records if r.get('toolName')=='process' and (r.get('input') or {}).get('action') in ('status','wait')], 'Test/model status-poll contaminated automatic delivery')
    return {'case':c.label,'sessionId':c.sid,'runId':p['run']['runId'],'callId':cid,'attemptId':r['attemptId'],'recordId':r['recordId'],'jobId':c.job,'activityId':c.aid,'status':status,'error':err,'nativeExitCode':out.get('exitCode'),'host':(out.get('details') or {}).get('host'),'wire':wire,'httpRequests':len(c.fstate.requests),'gui':c.screens,'diskAndOs':c.trace}


def run_case(ctl, server, c):
    f = ctl.f; server.case = c
    task = ctl.debug('task','submit',params={'text':'Exercise only the single private receipt fixture: '+c.label, 'profileId':'e2e-main'})
    c.sid = task['sessionId']; ctl.sessions.add(c.sid)
    p = until(lambda: (v if (v:=ctl.proj(c.sid)).get('pendingApproval') else None), 32, 'No exact approval for '+c.label)
    a = p['pendingApproval']; c.call_id = a['callId']; c.approval_id = a['approvalId']; exact_approval(c,a)
    check(p.get('pendingApprovals') == [a] and not p.get('pendingPlan') and not (c.dir/'owner.json').exists(), 'Other decision or premature execution')
    ev, records = ctl.db(c.sid); check(not any(e['type']=='tool.started' and e['callId']==c.call_id for e in ev) and not any(r['callId']==c.call_id for r in records), 'Execution before exact approval')
    dump(c.rec/'single-use-approval.json',a)
    if c.label != 'denied':
        c.watch = threading.Thread(target=c.witness, daemon=True); c.watch.start()
    ctl.debug('task','respond',params={'sessionId':c.sid,'command':{'type':'approval.respond','runId':a['runId'],'callId':c.call_id,'approvalId':a['approvalId'],'decision':'deny' if c.label=='denied' else 'allow'}})
    if c.bg:
        c.wait(c.active, 'No active receipt on actual provider input'); c.wait(c.os_ready,'No owned native process')
        if c.delivery:
            open_card(c)
            check_delivery(c, 'running')
            capture(c, 'running', SHELL_RUNNING, '运行中')
        if c.label == 'cancel': c.allow_cancel.set()
        else: c.release.set()
    c.wait(c.http, 'No matching terminal input reached loopback model', 65)
    if c.delivery:
        check_delivery(c, 'pending')
        capture(c, 'pending', SHELL_UNFINISHED, '未完成')
        c.return_model.set()
    if c.watch:
        c.watch.join(15); check(not c.watch.is_alive() and not c.error, repr(c.error))
    final = f.wait_completed(ctl.endpoint,c.fstate,c.sid,'actual post-result continuation'); c.fstate.assert_healthy()
    check(any(m.get('content')=='fixture-finished-'+c.label for m in final['messages']), 'Model did not finish after receipt')
    open_card(c)
    if c.delivery:
        check_delivery(c, 'sent')
    if c.locked or c.exit or c.label in ('cancel', 'denied'):
        capture(c, 'unfinished', SHELL_UNFINISHED, '未完成')
    else:
        capture(c, 'completed', QUIET_HEADING, c.input['command'])
    if c.label not in ('denied','cancel'):
        capture(c,'exit','.local-agent__tool-entry-details',f'退出码 {c.exit}',full=not c.locked)
        if c.locked: capture(c,'cleanup','.local-agent__tool-entry-details','临时目录清理失败')
    return validate(c,final)


def main():
    ap=argparse.ArgumentParser(description=__doc__); ap.add_argument('--artifact',required=True); ap.add_argument('--commit',required=True); ap.add_argument('--work-root'); ap.add_argument('--phase', choices=('p0','combined'), default='p0'); ap.add_argument('--cases',default=','.join(MODES)); a=ap.parse_args()
    cases=a.cases.split(','); check(len(cases)==len(set(cases)) and all(x in MODES for x in cases),'Unknown/duplicate case')
    ctl=Control(a); ctl.phase=a.phase; ctl.report['phase']=a.phase; srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),make_handler(ctl)); th=threading.Thread(target=srv.serve_forever,daemon=True); th.start()
    settings={'agent.windows.shell':'powershell7','agent.permissions.shell':'ask','agent.permissions.shellAccess':'workspace','agent.permissions.workspaceMutation':'plan','agent.permissions.external':'ask','agent.permissions.networkRead':'deny','agent.permissions.runtimeReadRoots':[],'workbench.language':'zh-CN','gui.autoUpdate':False}
    try:
        ctl.f.write_configuration(ctl.state,f'http://127.0.0.1:{srv.server_port}/v1',settings); ctl.launch(); ctl.report['settings']=settings
        for label in cases:
            print('START',label,flush=True); c=Case(ctl,label)
            try:
                result=run_case(ctl,srv,c); ctl.report['cases'].append(result); print('PASS',label,flush=True)
            except BaseException as error:
                ctl.report['cases'].append({'case':label,'sessionId':c.sid,'error':repr(error),'fixtureError':repr(c.fstate.failure),'trace':c.trace,'gui':c.screens}); raise
            finally:
                c.finish(); dump(ctl.evidence/'report.json',ctl.report)
    except BaseException:
        ctl.report['failure']=traceback.format_exc(); raise
    finally:
        try: ctl.shutdown()
        finally:
            srv.shutdown(); srv.server_close(); th.join(3); dump(ctl.evidence/'report.json',ctl.report)


if __name__ == '__main__': main()
