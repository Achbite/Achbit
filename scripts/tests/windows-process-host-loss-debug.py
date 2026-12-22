#!/usr/bin/env python3
"""Opt-in crash test. Kills only a fresh, verified, headless fixture Host.

No caller-supplied PID, state directory, existing session, or live provider.
The original session journal and process results are never edited by the test.
Only the transient owner proof in a disposable fixture may be faulted.
Missing cleanup evidence must block settlement even after OS exit.
"""
import argparse
import ctypes
import ctypes.wintypes as W
import http.server
import importlib.util
import json
from pathlib import Path
import shutil
import sqlite3
import threading
import time

spec = importlib.util.spec_from_file_location('receipt', Path(__file__).with_name('windows-host-gui-receipts-debug.py'))
qa = importlib.util.module_from_spec(spec)
spec.loader.exec_module(qa)
check = qa.check


def interrupt_owned_host(ctl):
    # Observe the original handle on both sides of OpenProcess. A PID recycled
    # while resolving the receipt cannot pass the second liveness check.
    receipt = qa.load(ctl.state / 'data/agent-runtime/debug-controller.json')
    original = ctl.handles['host']
    check(receipt['ownsHost'] is True and receipt['instanceId'] == ctl.ident
          and qa.winpath(receipt['artifact']) == ctl.pkg and qa.winpath(receipt['workspace']) == ctl.ws
          and ctl.state.parent == ctl.root and not receipt.get('guiPid'), 'fixture identity changed')
    api = ctypes.WinDLL('kernel32', use_last_error=True)
    get_pid = api.GetProcessId
    get_pid.argtypes, get_pid.restype = [W.HANDLE], W.DWORD
    terminate = api.TerminateProcess
    terminate.argtypes, terminate.restype = [W.HANDLE, W.UINT], W.BOOL
    pid = get_pid(original)
    check(pid == ctl.report['launch']['hostPid'] == receipt['identity']['pid']
          and ctl.win.wait(original, 0) == 258, 'test Host is no longer running')
    handle = ctl.win.op(0x1000 | 0x0001, False, pid)
    check(handle, 'cannot open test Host')
    try:
        path = ctypes.create_unicode_buffer(32768)
        length = W.DWORD(len(path))
        check(ctl.win.query(handle, 0, path, ctypes.byref(length))
              and qa.winpath(path.value) == ctl.kernel and get_pid(handle) == pid
              and ctl.win.wait(original, 0) == 258, 'Host process identity mismatch')
        check(terminate(handle, 91), 'test Host did not receive simulated loss')
        check(ctl.win.wait(original, 8000) == 0, 'original Host still running')
    finally:
        ctl.win.close(handle)
    ctl.win.close(ctl.handles.pop('host'))
    ctl.endpoint = None


def inject_fault(ctl, job, fault):
    path = (ctl.state / 'data/agent-runtime/tool-record.sqlite3').resolve(strict=True)
    check(path.is_relative_to(ctl.root) and ctl.endpoint is None, 'unsafe fault target')
    keys = tuple(job[k] for k in ('sessionId', 'runId', 'callId', 'attemptId', 'jobId'))
    where = " WHERE session_id=? AND run_id=? AND call_id=? AND attempt_id=? AND job_id=? AND phase='finished'"
    with sqlite3.connect(path.as_uri()+'?mode=rw', uri=True) as db:
        qa.until(lambda: db.execute('SELECT 1 FROM windows_workspace_owners'+where, keys).fetchone(),
                 10, 'owner did not publish before fault injection')
        sql = {
            'missing': 'DELETE FROM windows_workspace_owners',
            'wrong': "UPDATE windows_workspace_owners SET job_id=job_id||'-different'",
            'incomplete': """UPDATE windows_workspace_owners SET result_json=
                json_remove(result_json,'$.output.details.sandbox.processReaped')""",
        }[fault]
        check(db.execute(sql+where, keys).rowcount == 1, 'fixture fault did not affect exactly one job')
    db.close()


def exercise(ctl, backend, terminal, fault):
    model = ctl.f.ProviderState(ctl.ws)
    ready = threading.Event()
    probe_waited = threading.Event()
    active = {}
    # Use two distinct process witnesses in the same job tree. Both
    # self-limit even if the platform fails to reap a descendant.
    command = ("[IO.File]::WriteAllText((Join-Path $env:TEMP 'parent-witness.txt'), [string]$PID); "
               "& ([Environment]::ProcessPath) -NoProfile -NonInteractive -Command "
               "'[IO.File]::WriteAllText([IO.Path]::Combine($env:TEMP,\"child-witness.txt\"),[string]$PID); "
               "Start-Sleep -Seconds 120'; exit $LASTEXITCODE")
    worker = {'command': command, 'timeout': 140}
    if terminal:
        worker.update(command="if ([Console]::ReadLine() -cne 'input') {exit 47}; " + command,
                      terminal={'stdin': 'input\n'})

    class Provider(ctl.f.MockProviderHandler):
        @property
        def provider_state(self):
            return model

        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body):
                    return
                n, names, results = model.inspect(body)
                self.send_response(200)
                self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close')
                self.end_headers()
                if n == 1:
                    # Exercise promotion in the pipes case and allow a quick
                    # completion for the corresponding ConPTY case.
                    command = ('' if terminal else 'Start-Sleep -Seconds 6; ') + 'Write-Output ready'
                    self._send_tool_calls([('backend', names['bash'], {'command': command})])
                elif n == 2 or (n == 3 and probe_waited.is_set()):
                    # A cold LPAC probe can itself be promoted to a job. Wait
                    # for its one final delivery before issuing the held job.
                    probe = results['backend']
                    probe = probe.get('result', probe)
                    job = probe.get('job', probe)
                    if job.get('status') == 'active' and not any(
                        isinstance(item.get('process'), dict) and item['process'].get('jobId') == job['jobId']
                        and item['process'].get('status') in qa.TERMINAL for item in ctl.f.json_payloads(body)
                    ):
                        check(n == 2 and job.get('jobId'), 'missing backend probe completion')
                        probe_waited.set()
                        self._send_text('Waiting for the initial probe.')
                        return
                    proc = next(t['function']['name'] for t in body['tools']
                                if 'start' in t['function']['parameters']['properties'].get('action', {}).get('enum', [])
                                and 'jobId' in t['function']['parameters']['properties'])
                    self._send_tool_calls([('held', proc, {'action': 'start', 'tool': 'powershell', 'input': worker})])
                elif n == 3 + int(probe_waited.is_set()):
                    result = results['held']
                    result = result.get('result', result)
                    job = result.get('job', result)
                    check(job['status'] == 'active' and job['jobId'], 'worker did not enter background')
                    active.update(job)
                    self._send_text('Waiting for the original job.')
                    ready.set()
                else:
                    raise AssertionError('unexpected further request')
            except BaseException as exc:
                model.record_failure(exc)
                self.close_connection = True

    srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    loop = threading.Thread(target=srv.serve_forever, daemon=True)
    loop.start()
    workers = []
    try:
        settings = {'agent.windows.shell': 'powershell7', 'agent.permissions.shell': 'ask',
                    'agent.permissions.shellAccess': 'workspace', 'agent.permissions.networkRead': 'deny',
                    'agent.permissions.workspaceMutation': 'plan', 'gui.autoUpdate': False}
        if backend == 'windows-mxc':
            settings['agent.windows.sandbox'] = backend
        ctl.f.write_configuration(ctl.state, f'http://127.0.0.1:{srv.server_port}/v1', settings)
        ctl.launch(gui=False)
        sid = ctl.debug('task', 'submit', params={'text': 'Start one bounded fixture worker.', 'profileId': 'e2e-main'})['sessionId']
        ctl.sessions.add(sid)

        def parked():
            model.assert_healthy()
            if not ready.is_set():
                return False
            events, _ = ctl.db(sid)
            return (any(e['type'] == 'process.wait.changed' and e['payload']['phase'] == 'waiting'
                        and e['payload']['jobIds'] == [active['jobId']] for e in events)
                    and len(list(ctl.tmp.parent.rglob('*-witness.txt'))) == 2)
        qa.until(parked, 45, 'worker or wait not observed')
        if backend == 'windows-lpac':
            ledger = ctl.state / 'data/agent-runtime/windows-sandbox/acl-ledger.jsonl'
            check(ledger.is_file() and any(qa.winpath(json.loads(row)['path']) == ctl.ws
                                          for row in ledger.read_text(encoding='utf8').splitlines() if row),
                  'managed workspace grant missing from the Host reset ledger')
            check(not (ctl.tmp / 'Achbit-windows-sandbox/acl-ledger.jsonl').exists(),
                  'owner used an independent temporary grant ledger')
        events, _ = ctl.db(sid)
        probe = next(e['payload']['record']['output'] for e in events
                     if e['type'] == 'tool.completed' and e['payload']['record']['toolName'] != 'process')
        if 'job' in probe:
            probe = next(e['payload']['job']['result'] for e in events if e['type'] == 'process.updated'
                         and e['payload']['job']['jobId'] == probe['job']['jobId']
                         and e['payload']['job']['status'] != 'active')
        facts = probe['details']['sandbox']
        check(probe['exitCode'] == 0 and facts['actualBackend'] == backend == facts['selectedBackend']
              and facts['networkGranted'] is False, 'wrong backend in fixture session')
        ctl.report.update(backend=backend, terminal=terminal)
        jobs = [e['payload']['record']['output']['job'] for e in events
                if e['type'] == 'tool.completed' and e['payload']['record']['toolName'] == 'process']
        check(len(jobs) == 1 and jobs[0]['jobId'] == active['jobId'], 'wrong original job')
        job = jobs[0]
        pids = [int(p.read_text()) for p in ctl.root.rglob('*-witness.txt')]
        check(len(set(pids)) == 2, 'duplicate process witness')
        for pid in pids:
            workers.append(ctl.win.observe(pid, shutil.which('pwsh.exe')))
        prior = ctl.ident
        started = time.monotonic()
        interrupt_owned_host(ctl)
        try:
            exited = [ctl.win.wait(handle, 8000) == 0 for handle in workers]
            ctl.report.update(exited=exited, observedMs=round((time.monotonic()-started)*1000))
            print('Observed worker exits', exited, flush=True)
            if fault:
                inject_fault(ctl, job, fault)
        finally:
            ctl.launch(gui=False)
        check(prior != ctl.ident, 'reattached to the old Host')

        # Opening history is read-only. Request cancellation of this exact
        # archived run; a new Host has no in-memory registry for the old job.
        projection = ctl.proj(sid)
        run = projection['run']
        check(run['runId'] == job['runId'] and run['status'] in ('waiting', 'running'), 'unexpected cold run')
        cold, _ = ctl.db(sid)
        check(cold == events, 'read-only history changed on restart')
        ctl.debug('task', 'cancel', params={'sessionId': sid, 'runId': run['runId']})

        def finalized():
            model.assert_healthy()
            current, _ = ctl.db(sid)
            return any(e['type'] in ('run.runtime.release_failed', 'run.settled') for e in current)
        try:
            qa.until(finalized, 20, 'missing settlement or explicit release failure after loss')
        finally:
            after, _ = ctl.db(sid)
            qa.dump(ctl.evidence / 'restart-events.json', after)
        terms = [e['payload']['job'] for e in after if e['type'] == 'process.updated'
                 and e['payload']['job']['jobId'] == job['jobId'] and e['payload']['job']['status'] != 'active']
        starts = sum(e['type'] == 'tool.requested' and e['payload']['input'].get('action') == 'start' for e in after)
        run = ctl.proj(sid)['run']
        ctl.report.update(jobStates=[t['status'] for t in terms], status=run['status'], starts=starts)
        print('Original job', ctl.report['jobStates'], 'run', run['status'], 'starts', starts, flush=True)
        check(all(exited) and starts == 1 and run['runId'] == job['runId'], 'lost ownership or replayed worker')
        errors = [e['payload']['error']['message'] for e in after if e['type'] == 'run.runtime.release_failed']
        check(len(model.requests) == 3 + int(probe_waited.is_set()), 'unexpected replay')
        if fault:
            check(run['status'] == 'releaseFailed' and errors == ['managed_process_cleanup_unconfirmed']
                  and not terms and not any(e['type'] in ('run.runtime.released', 'run.settled') for e in after),
                  'missing or mismatched evidence must block release')
        else:
            check(not errors and len(terms) == 1 and terms[0]['status'] == 'cancelled'
                  and all(terms[0][k] == job[k] for k in ('sessionId','runId','jobId','callId','attemptId')),
                  'expected exactly one matching cancellation')
            result = terms[0]['result']
            facts = result['details']['sandbox']
            check(result['environment']['terminal'] == terminal and facts['selectedBackend'] == backend
                  and facts['actualBackend'] == backend and facts['networkGranted'] is False
                  and facts['processReaped'] is True and facts['outputArchived'] is True
                  and facts['tempCleanup'] == 'removed', 'incomplete cleanup receipt')
            tail = [e['type'] for e in after[len(events):] if e['type'] in
                    ('process.updated','run.runtime.released','run.settled')]
            check(tail == ['process.updated','run.runtime.released','run.settled'], 'wrong cleanup order')
            with sqlite3.connect((ctl.state/'data/agent-runtime/tool-record.sqlite3').as_uri()+'?mode=ro', uri=True) as db:
                check(not db.execute('SELECT 1 FROM windows_workspace_owners WHERE session_id=? AND run_id=?',
                                     (sid, job['runId'])).fetchone(), 'owner receipt not retired')
            db.close()
        ctl.report.update(releaseErrors=errors, fault=fault, probeWaited=probe_waited.is_set())
        print('PASS', backend, 'terminal' if terminal else 'pipes', fault or 'recovered', flush=True)
    finally:
        for handle in workers:
            ctl.win.close(handle)
        try:
            if ctl.handles:
                ctl.shutdown(exit_timeout_ms=60000)
        finally:
            srv.shutdown()
            srv.server_close()
            loop.join(3)
            qa.dump(ctl.evidence / 'restart.json', ctl.report)
            if backend == 'windows-lpac':
                check(ctl.run([ctl.kernel, '--workspace-sandbox-reset'], timeout=180).returncode == 0, 'LPAC reset')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--backend', choices=['windows-lpac', 'windows-mxc'], required=True)
    parser.add_argument('--terminal', action='store_true')
    parser.add_argument('--fault', choices=['missing', 'wrong', 'incomplete'])
    parser.add_argument('--simulate-host-loss', action='store_true', required=True)
    parser.set_defaults(work_root=None)
    args = parser.parse_args()
    ctl = qa.Control(args)
    ctl.env.pop('ACHBIT_DEBUG_WINDOWS_SANDBOX', None)
    exercise(ctl, args.backend, args.terminal, args.fault)


if __name__ == '__main__':
    main()
