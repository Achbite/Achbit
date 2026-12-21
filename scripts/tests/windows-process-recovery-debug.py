#!/usr/bin/env python3
"""Exercise a real Windows or macOS Debug run while two of *its own* control RPCs stall.

A per-launch test bridge sends no headers or body to the synthetic stalled
listener. All journal, execution, retry and GUI traffic uses the unmodified
package. Nothing attaches to, pauses or restarts the normal user's Host.
"""
import argparse
import hashlib
import http.server
import importlib.util
import json
from pathlib import Path
import shutil
import os
import sys
import threading
import time

spec = importlib.util.spec_from_file_location('receipt', Path(__file__).with_name('windows-host-gui-receipts-debug.py'))
qa = importlib.util.module_from_spec(spec); spec.loader.exec_module(qa)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True); parser.add_argument('--commit', required=True); parser.add_argument('--work-root')
    parser.add_argument('--mxc-terminal', action='store_true', help='Run the owned Windows worker through MXC and ConPTY.')
    parser.add_argument('--backend', choices=['windows-lpac', 'windows-mxc'])
    parser.add_argument('--terminal', action='store_true', help='Use ConPTY on the selected backend.')
    parser.add_argument('--headless', action='store_true', help='Observe the recovery projection without opening a GUI.')
    parser.add_argument('--descendant', action='store_true', help='Verify the exit of a nested PowerShell process too.')
    args = parser.parse_args()
    macos = sys.platform == 'darwin'
    if (args.mxc_terminal or args.backend or args.terminal or args.headless or args.descendant) and sys.platform != 'win32':
        parser.error('Windows recovery options require Windows')
    if args.mxc_terminal and args.backend == 'windows-lpac':
        parser.error('Conflicting backend selections')
    backend = 'windows-mxc' if args.mxc_terminal else (args.backend or 'windows-lpac')
    terminal = args.terminal or args.mxc_terminal
    if macos:
        from macos_recovery_fixture import MacRecoveryControl
        ctl = MacRecoveryControl(args, qa)
    else:
        ctl = qa.Control(args)
    configured_ms = 5000  # include cold catalog preparation on a real Windows Host
    gate = ctl.root / 'block-cleanup'; gate.touch()
    c = ctl.f.ProviderState(ctl.ws)
    stalls, release = [], threading.Event()
    command = "[IO.File]::WriteAllText((Join-Path $env:TEMP 'fault-owned-pid.txt'), [string]$PID); Start-Sleep -Seconds 90; Write-Output 'unexpected-normal-end'"
    if macos:
        command = 'printf "owned-worker:%s\\n" "$$"; sleep 90; echo unexpected-normal-end'
    elif args.descendant:
        command = ("[IO.File]::WriteAllText((Join-Path $env:TEMP 'fault-owned-pid.txt'), [string]$PID); "
                   "& ([Environment]::ProcessPath) -NoLogo -NoProfile -NonInteractive -Command "
                   "'[IO.File]::WriteAllText([IO.Path]::Combine($env:TEMP,\"child-owned-pid.txt\"),[string]$PID); "
                   "Start-Sleep -Seconds 90'; exit $LASTEXITCODE")
    worker = {'command': command, 'timeout': 100}
    if not macos:
        if backend == 'windows-mxc':
            ctl.env['ACHBIT_DEBUG_WINDOWS_SANDBOX'] = backend
        status = ctl.run([ctl.kernel, '--workspace-sandbox-status'])
        qa.check(status.returncode == 0, 'Windows probe failed')
        native = json.loads(status.stdout)
        qa.check(native.get('backend') == backend and native.get('available'), 'Windows backend unavailable')
        ctl.report['native'] = native
    if terminal:
        worker['command'] = ("if ([Console]::IsInputRedirected -or [Console]::ReadLine() -cne 'owned') {exit 44}; "
                             + command)
        worker['terminal'] = {'stdin': 'owned\n'}
    target = ctl.ws / 'fault-control.txt'; target.write_text('read-only fixture')

    class Provider(ctl.f.MockProviderHandler):
        @property
        def provider_state(self): return c

        def do_GET(self):
            try:
                qa.check(self.path in ('/stall/prepare', '/stall/cancel', '/stall/health'), 'unknown stalled endpoint')
                qa.check(not any(key.lower() in ('authorization','x-achbit-session-service-token','x-achbit-host-shell-token') for key in self.headers), 'test listener received a credential')
                stalls.append((self.path, qa.ms())); release.wait(12); self.close_connection = True
            except BaseException as error:
                c.record_failure(error); self.close_connection = True

        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body): return
                n, names, results = c.inspect(body)
                self.send_response(200); self.send_header('content-type','text/event-stream'); self.send_header('connection','close'); self.end_headers()
                if n == 1:
                    name = next(t['function']['name'] for t in body['tools'] if t['function']['parameters']['properties'].get('jobId') and 'start' in t['function']['parameters']['properties']['action']['enum'])
                    self._send_tool_calls([('one-worker', name, {'action':'start','tool':('bash' if macos else 'powershell'),'input':worker})])
                elif n == 2:
                    box = results['one-worker']; job = box.get('result', box); job = job.get('job', job)
                    qa.check(job['status']=='active' and job['jobId'], 'worker not active')
                    # Only mutations use the file-preparation RPC. The gate must
                    # prevent this synthetic edit before approval or execution.
                    self._send_tool_calls([('blocked-prepare', names['edit'], {'path':target.name,'edits':[{'oldText':'read-only fixture','newText':'not expected to execute'}]})])
                else: raise AssertionError('recovery issued another main model request')
            except BaseException as error:
                c.record_failure(error); self.close_connection = True

    srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    thread = threading.Thread(target=srv.serve_forever, daemon=True); thread.start()
    base = f'http://127.0.0.1:{srv.server_port}'
    # Override the bridge only on the new, private Host. Import the packaged
    # bridge unchanged, after substituting transport for three named requests.
    bridge = ctl.root / 'fault-bridge.mjs'
    bridge.write_text('''import { existsSync } from 'node:fs';
const original = globalThis.fetch;
const base = process.env.ACHBIT_LOCAL_AGENT_API_BASE;
if (new URL(base).hostname !== '127.0.0.1') throw Error('expected private loopback Host');
let run;
globalThis.fetch = (url, options) => {
  let route;
  if (url === base + '/api/local-agent/kernel/prepare') {
    const req = JSON.parse(options.body).requests;
    if (req.length === 1 && req[0].input.path === 'fault-control.txt') { run = req[0].runId; route = 'prepare'; }
  } else if (run && existsSync(GATE) && url === base + '/api/local-agent/kernel/processes') {
    const req = JSON.parse(options.body); if (req.runId === run && req.cancel === true) route = 'cancel';
  } else if (run && existsSync(GATE) && url === base + '/api/host/identity') route = 'health';
  return route ? original(STALL + route, {signal: options.signal}) : original(url, options);
};
await import(BRIDGE);
'''.replace('GATE', json.dumps(str(gate))).replace('STALL', json.dumps(base+'/stall/')).replace('BRIDGE', json.dumps(((ctl.runtime if macos else ctl.pkg)/'session-core/dist/debug/sessionServiceBridge.js').as_uri())), encoding='utf8')
    ctl.env.update(ACHBIT_SESSION_BRIDGE=str(bridge), ACHBIT_KERNEL_CONTROL_TIMEOUT_MS=str(configured_ms))
    sid = None; handles = []
    def launch():
        if args.headless:
            ctl.launch(gui=False)
        else:
            ctl.launch()
    try:
        ctl.f.write_configuration(ctl.state, base+'/v1', {'workbench.language':'zh-CN','gui.autoUpdate':False,'agent.windows.shell':'powershell7','agent.permissions.shell':'ask','agent.permissions.shellAccess':'workspace','agent.permissions.workspaceMutation':'plan','agent.permissions.networkRead':'deny'})
        launch()
        sid = ctl.debug('task','submit',params={'text':'Start one owned idle worker, then prepare an edit to the disposable fixture.','profileId':'e2e-main'})['sessionId']; ctl.sessions.add(sid)
        # The sidebar can advertise the session while activationBusy still
        # disables the button. Only retry this idempotent navigation action.
        def open_session():
            action = 'navigation.sidebar.open-session'
            if not any(a['actionId'] == action and a['target'].get('sessionId') == sid for a in ctl.actions()):
                return False
            try:
                ctl.click(action, {'sessionId': sid})
            except AssertionError as exc:
                if 'debug_element_disabled' not in str(exc):
                    raise
                return False
            return True
        if not args.headless:
            qa.until(open_session, 4, 'fixture session did not become selectable')
        def state():
            c.assert_healthy(); ev,_ = ctl.db(sid)
            return ev if any(e['type']=='run.runtime.release_failed' for e in ev) else None
        ev = qa.until(state, 30, 'no durable release failure')
        before = ctl.proj(sid); run = before['run']; qa.check(run['status']=='releaseFailed', run)
        if not args.headless:
            gui = ctl.action('wait', {'waitFor':{'selector':'.local-agent__terminal-error','text':'重试结束运行','visible':True,'timeoutMs':4000}}, full=True)
            qa.check(gui['result']['timing']['rendered'] and '资源释放失败' in gui['result']['after']['text'], 'real GUI did not offer retry')
            capture = qa.owned(gui['screenshot']['contentRef'], ctl.state/'data/debug/ui/captures')
            shutil.copyfile(capture, ctl.evidence/'recovery-gui.png')
        observed = qa.ms(); first = dict((k, min(t for route,t in stalls if route==k)) for k in ('/stall/prepare','/stall/cancel','/stall/health'))
        qa.check(observed-first['/stall/prepare'] < 2*(configured_ms+1500)+3500, ('missed control, health and cleanup deadline',stalls,observed))
        qa.check(target.read_text()=='read-only fixture', 'edit unexpectedly ran')
        qa.check(not any(e['type'] in ('run.runtime.released','run.settled') for e in ev), 'unconfirmed cleanup claimed success')
        jobs = [e['payload']['record']['output']['job'] for e in ev if e['type']=='tool.completed' and e['payload']['record']['toolName']=='process']
        jobs += [e['payload']['job'] for e in ev if e['type']=='process.updated']
        qa.check(jobs and all(j['runId']==run['runId'] and j['status']=='active' for j in jobs), 'unexpected process state before retry')
        job = jobs[-1]
        if macos:
            # Active stream snapshots are sampled. The owning attempt's stdout archive
            # already contains the shell's own PID before any other control RPC is sent.
            def key(value): return 'sha256-' + hashlib.sha256(value.encode()).hexdigest()
            path = ctl.state/'data/agent-runtime/tool-record.outputs'/key(sid)/key(job['attemptId'])/'stdout.log'
            marker = qa.until(lambda: path.read_text().strip() if path.exists() else '', 4, 'no stdout witness for this exact attempt')
            prefix, pid_text = marker.split(':')
            qa.check(prefix == 'owned-worker' and pid_text.isascii() and pid_text.isdecimal(), 'incorrect worker witness')
            pid = int(pid_text)
            qa.check(pid > 1, 'invalid worker PID')
            os.kill(pid, 0)
        else:
            names = ['fault-owned-pid.txt'] + (['child-owned-pid.txt'] if args.descendant else [])
            pids = set()
            for name in names:
                markers = list(ctl.root.rglob(name))
                qa.check(len(markers) == 1, ('no unique owned OS witness', name))
                pid = int(markers[0].read_text())
                qa.check(pid not in pids, 'duplicate process witness')
                pids.add(pid)
                handles.append(ctl.win.observe(pid, shutil.which('pwsh')))
        # Retry only the same original run. Its Kernel owns the job; the test
        # does not kill the PID, write the journal, or fabricate a terminal fact.
        gate.unlink(); release.set(); ctl.debug('task','cancel',params={'sessionId':sid,'runId':run['runId']})
        qa.until(lambda: ctl.proj(sid)['run']['status']=='failed',12,'retry did not settle original fault')
        if macos:
            def exited():
                try: os.kill(pid, 0)
                except ProcessLookupError: return True
                return False
            qa.until(exited, 3, 'owned worker still alive after release')
        else:
            for handle in handles:
                qa.check(ctl.win.wait(handle, 3000)==0, 'owned worker or descendant still alive after release')
            ctl.report['verifiedExits'] = len(handles)
        ev,_ = ctl.db(sid); terms=[e for e in ev if e['type']=='process.updated' and e['payload']['job']['status']!='active']
        qa.check(len(terms)==1 and terms[0]['payload']['job']['status']=='cancelled' and all(terms[0]['payload']['job'].get(k)==job.get(k) for k in ('sessionId','runId','jobId','callId','attemptId')), 'wrong job cancelled')
        if not macos:
            result = terms[0]['payload']['job']['result']
            sandbox = result['details']['sandbox']
            qa.check(result['environment']['terminal'] == terminal and sandbox['actualBackend'] == backend
                     and sandbox['processReaped'] and sandbox['tempCleanup'] == 'removed'
                     and sandbox['outputArchived'] and sandbox['networkGranted'] is False, 'missing Windows cancellation evidence')
        def only(kind):
            found=[e for e in ev if e['type']==kind]; qa.check(len(found)==1,kind); return found[0]
        qa.check(only('run.runtime.release_failed')['n'] < terms[0]['n'] < only('run.runtime.released')['n'] < only('run.settled')['n'], 'wrong cleanup order')
        qa.check(only('run.settled')['payload']['error']['code']=='kernel_unresponsive',only('run.settled')['payload']); qa.check(len(c.requests)==2,'command replay')
        ctl.report.update(sessionId=sid, runId=run['runId'], jobId=job['jobId'], originalError='kernel_unresponsive',
                          retryOrder=[only('run.runtime.release_failed')['n'], terms[0]['n'], only('run.runtime.released')['n'], only('run.settled')['n']])
        if macos: ctl.report['workerPid'] = pid
        qa.dump(ctl.evidence/'recovery-events.json',ev); ctl.report.update(stalls=stalls,deadlineMs=configured_ms,workerExited=True)
        ctl.report['projectionObservedMs' if args.headless else 'guiObservedMs'] = observed-first['/stall/prepare']
        ctl.shutdown(); first_stop = ctl.report['shutdown']; ctl.env.pop('ACHBIT_SESSION_BRIDGE'); launch()
        p = ctl.proj(sid); qa.check(p['run']['status']=='failed' and p['run']['runId']==run['runId'], 'restarted Host lost original run terminal state')
        again,_=ctl.db(sid); qa.check(again==ev and len(c.requests)==2, 'restart reran a command or rewrote the archive')
        qa.check(not any(a.get('status')=='active' and a.get('tool',{}).get('process') for a in p['activities']), 'active residue after restart')
        ctl.report.update(firstShutdownComplete=first_stop['cleanupComplete'],restartClean=True)
        print('PASS bounded stall,', 'headless' if args.headless else 'GUI',
              'retry, original job cancellation, OS exit, clean restart',flush=True)
    finally:
        gate.unlink(missing_ok=True); release.set()
        for handle in handles:
            ctl.win.close(handle)
        try: ctl.shutdown()
        finally:
            srv.shutdown(); srv.server_close(); thread.join(2); qa.dump(ctl.evidence/'recovery.json',ctl.report)
            if not macos:
                result=ctl.run([ctl.kernel,'--workspace-sandbox-reset'],timeout=180); qa.check(result.returncode==0,'owned sandbox reset failed')

if __name__ == '__main__': main()
