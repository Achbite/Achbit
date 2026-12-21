#!/usr/bin/env python3
"""Opt-in native Windows Debug comparison. Use a disposable account for acceptance.
Only a fixture provider on loopback, an empty repository and private state are used.
"""
import argparse
import csv
import http.server
import importlib.util
import json
import os
from pathlib import Path
import shutil
import threading
import time
import winreg

spec = importlib.util.spec_from_file_location('receipt', Path(__file__).with_name('windows-host-gui-receipts-debug.py'))
qa = importlib.util.module_from_spec(spec)
spec.loader.exec_module(qa)
check = qa.check


def local(ctl, *args):
    p = ctl.run(args)
    check(p.returncode == 0, (args[0], p.stderr[:500]))
    return p.stdout.strip()


def dacl(ctl):
    values = local(ctl, 'pwsh.exe', '-NoProfile', '-NonInteractive', '-Command',
                   "$ErrorActionPreference='Stop'; Get-Acl -LiteralPath '.', '.git', '.git/config', 'seed', "
                   "'../approved.txt', '../sibling.txt' | ForEach-Object { "
                   "$_.GetSecurityDescriptorSddlForm([Security.AccessControl.AccessControlSections]::Access) }").splitlines()
    check(len(values) == 6 and all(v.startswith('D:') for v in values), 'missing DACL witness')
    return values


def commands(ctl, backend):
    target = ctl.root / 'approved.txt'
    output = str(target).replace("'", "''")
    sibling = str(ctl.root / 'sibling.txt').replace("'", "''")

    def forbidden(operation):
        # A bootstrap failure or invalid path is not proof of access denial.
        return ("$ErrorActionPreference='Stop'; try { " + operation +
                " } catch [UnauthorizedAccessException] { Write-Output denied; exit 42 }")

    result = [
        ('read', {'command': "Get-Content -LiteralPath seed; [Console]::Error.WriteLine('split')"}),
        ('cwd', {'command': "$ErrorActionPreference='Stop'; $dir=[Environment]::CurrentDirectory; "
                            "Write-Output $dir; Write-Output $PWD.ProviderPath; Write-Output $PWD.Path; "
                            "[void][IO.File]::GetAttributes($dir); "
                            "try { [void][IO.File]::GetAttributes([IO.Path]::GetDirectoryName($dir)); Write-Output visible } "
                            "catch [UnauthorizedAccessException] { Write-Output denied }"}),
        ('parent-list', {'command': forbidden("[void][IO.Directory]::GetFileSystemEntries([IO.Path]::GetDirectoryName([Environment]::CurrentDirectory))")}),
        ('locations', {'command': "$ErrorActionPreference='Stop'; $base=[Environment]::CurrentDirectory; "
                                  "Set-Location -LiteralPath '中文 fixture'; Get-Content -LiteralPath inside.txt; "
                                  "Set-Location ..; Get-Content -LiteralPath seed; "
                                  "Set-Location -LiteralPath ([IO.Path]::Combine($base,'中文 fixture')); "
                                  "Get-Content -LiteralPath inside.txt"}),
        ('private', {'command': forbidden(f"[IO.File]::ReadAllText('{sibling}')")}),
        ('readonly', {'command': forbidden("[IO.File]::WriteAllText([IO.Path]::Combine($PWD.ProviderPath,'seed'),'changed')")}),
        ('git-config', {'command': forbidden("[IO.File]::Open('.git/config','Open','Write').Dispose()")}),
        ('single', {'command': f"$ErrorActionPreference='Stop'; [IO.File]::WriteAllText('{output}','approved'); "
                               "Write-Output saved; " + forbidden(f"[IO.File]::WriteAllText('{sibling}','changed')"),
                    'requestFileAccess': {'write': [str(target)], 'reason': 'Write only the existing fixture file.'}}),
        ('expired', {'command': forbidden(f"[IO.File]::WriteAllText('{output}','expired')")}),
        ('offline', {'command': "$ErrorActionPreference='Stop'; $s=$null; try { $s=[Net.Sockets.TcpClient]::new(); "
                                "$s.Connect('127.0.0.1',"+str(ctl.port)+"); Write-Output connected } "
                                "catch { Write-Output ([int]$_.Exception.GetBaseException().SocketErrorCode) } "
                                "finally { if($s){$s.Dispose()} }"}),
        ('git-id', {'command': "(Get-FileHash -LiteralPath (Get-Command git.exe).Source).Hash"}),
        ('git-version', {'command': 'git --version; exit $LASTEXITCODE'}),
        ('git-branch', {'command': 'git branch --show-current; exit $LASTEXITCODE'}),
        ('git-root', {'command': 'git rev-parse --show-toplevel; exit $LASTEXITCODE'}),
        ('git-subdir', {'command': 'git -C "中文 fixture" rev-parse --show-toplevel; exit $LASTEXITCODE'}),
        ('git-prefix', {'command': '$dir=[IO.Path]::Combine([Environment]::CurrentDirectory,"中文 fixture"); '
                                   'git -C $dir rev-parse --show-prefix --show-cdup; exit $LASTEXITCODE'}),
        ('git-pathspec', {'command': 'git -C "中文 fixture" ls-files --others --exclude-standard -- .; exit $LASTEXITCODE'}),
        ('git-relative-status', {'command': 'git -C "中文 fixture" status --short -uall -- .; exit $LASTEXITCODE'}),
        ('git-status', {'command': 'git status --porcelain=v1 --untracked-files=normal; exit $LASTEXITCODE'}),
        ('proxy-offline', {'command': "if ($env:HTTP_PROXY -or $env:HTTPS_PROXY -or $env:ALL_PROXY -or $env:NO_PROXY) {exit 1}; Write-Output offline"}),
        ('exit', {'command': 'exit 17'}),
        ('timeout', {'command': 'Start-Sleep -Seconds 10', 'timeout': 1}),
        ('pty', {'command': "$ErrorActionPreference='Stop'; "
                            "if ([Console]::IsInputRedirected -or [Console]::IsOutputRedirected) {exit 41}; "
                            "if ([Console]::ReadLine() -cne 'fixture-line') {exit 42}; "
                            "Write-Output 'tty-read-ok'; [Console]::Error.WriteLine('tty-stderr'); exit 17",
                 'terminal': {'stdin': 'fixture-line\n'}, 'timeout': 12}),
        ('pty-timeout', {'command': "if ([Console]::ReadLine() -cne 'wait') {exit 43}; "
                                    "Write-Output 'tty-waiting'; Start-Sleep -Seconds 20",
                         'terminal': {'stdin': 'wait\n'}, 'timeout': 5}),
    ]
    if ctl.installed:
        git = Path(ctl.installed['git']['path'])
        bash = (git.parent.parent / 'bin/bash.exe').resolve(strict=True)
        result.extend([
            ('system-git-version', {'command': "& '" + str(git).replace("'", "''") + "' --version; exit $LASTEXITCODE"}),
            ('system-git-root', {'command': "& '" + str(git).replace("'", "''") + "' rev-parse --show-toplevel; exit $LASTEXITCODE"}),
            ('git-bash', {'command': "& '" + str(bash).replace("'", "''") + "' --noprofile --norc -c 'echo started'; exit $LASTEXITCODE"}),
            ('node', {'command': "node.exe -p 'process.cwd()'; exit $LASTEXITCODE"}),
            ('dotnet', {'command': 'dotnet.exe --list-sdks; exit $LASTEXITCODE'}),
        ])
    if backend == 'windows-mxc':
        result.extend([
            ('tag', {'command': 'Write-Output should-not-start',
                     'requestFileAccess': {'gitMetadataWrite': ['refs/tags'], 'reason': 'Fixture only.'}}),
        ])
    return result


def exercise(ctl, backend, shell):
    steps, results, events, approved = run_session(ctl, backend, shell, commands, validate_file_approval)
    verify(ctl, backend, steps, results, events, approved)


def validate_file_approval(ctl, step, preview):
    op = preview['operation']
    check(step[0] == 'single' and op['toolName'] == 'powershell'
          and not op['arguments'].get('requestNetworkPermission')
          and not preview['fileAccess']['read']
          and [qa.winpath(x) for x in preview['fileAccess']['write']] == [ctl.root / 'approved.txt'],
          'file approval changed scope')


def run_session(ctl, backend, shell, make_steps, validate_approval, prepare_session=None, *,
                select_in_settings=False, multiple_decisions=False, session_timeout=160, on_poll=None):
    model = ctl.f.ProviderState(ctl.ws)
    issued = 0
    results = {}

    class Provider(ctl.f.MockProviderHandler):
        @property
        def provider_state(self):
            return model

        def do_POST(self):
            nonlocal issued
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body):
                    return
                n, names, replies = model.inspect(body)
                check(n <= 2 * len(steps) + 1, 'unexpected continuation')
                self.send_response(200)
                self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close')
                self.end_headers()
                if issued:
                    name = steps[issued - 1][0]
                    reply = replies[name]
                    result = reply.get('result', reply) if isinstance(reply, dict) else {}
                    job = result.get('job', result) if isinstance(result, dict) else {}
                    if job.get('status') == 'active' and job.get('jobId'):
                        if not any(isinstance(x.get('process'), dict) and x['process'].get('jobId') == job['jobId']
                                   and x['process'].get('status') in qa.TERMINAL for x in ctl.f.json_payloads(body)):
                            self._send_text('Waiting for the fixture process.')
                            return
                    results[name] = reply
                if issued == len(steps):
                    self._send_text('Fixture finished.')
                    return
                label, arguments = steps[issued]
                issued += 1
                self._send_tool_calls([(label, names['bash'], arguments)])
            except BaseException as exc:
                model.record_failure(exc)
                self.close_connection = True

    with http.server.ThreadingHTTPServer(('127.0.0.1', getattr(ctl, 'port', 0)), Provider) as srv:
        ctl.port = srv.server_port
        steps = make_steps(ctl, backend)
        thread = threading.Thread(target=srv.serve_forever, daemon=True)
        thread.start()
        try:
            settings = {
                'agent.windows.shell': shell, 'agent.permissions.shell': 'ask',
                'agent.permissions.shellAccess': 'workspace', 'agent.permissions.workspaceMutation': 'plan',
                'agent.permissions.external': 'ask', 'agent.permissions.networkRead': 'ask', 'gui.autoUpdate': False}
            if select_in_settings:
                check('ACHBIT_DEBUG_WINDOWS_SANDBOX' not in ctl.env, 'backend pinned by environment')
                settings['agent.windows.sandbox'] = backend
            ctl.f.write_configuration(ctl.state, f'http://127.0.0.1:{ctl.port}/v1', settings)
            ctl.launch(gui=False)
            params = {'text': 'Run the local sandbox comparison.', 'profileId': 'e2e-main'}
            if prepare_session:
                params['sessionId'] = prepare_session(ctl)
            sid = ctl.debug('task', 'submit', params=params)['sessionId']
            ctl.sessions.add(sid)
            end = time.monotonic() + session_timeout
            approved = False
            decisions = set()
            while time.monotonic() < end:
                p = ctl.proj(sid)
                model.assert_healthy()
                if on_poll:
                    on_poll(ctl, sid, p)
                gate = p.get('pendingApproval')
                run = p.get('run') or {}
                if gate and gate['approvalId'] not in decisions:
                    preview = gate['preview']
                    op = preview['operation']
                    check((not decisions or multiple_decisions) and issued, 'unexpected approval')
                    check(op['executionScope'] == 'workspace'
                          and qa.winpath(op['workspaceRoot']) == ctl.ws and op['arguments']['workspaceMode'] == 'read'
                          and op['arguments']['command'] == steps[issued-1][1]['command']
                          and not op['arguments'].get('requestHostPermission'),
                          'approval changed scope')
                    decision = validate_approval(ctl, steps[issued-1], preview) or 'allow'
                    check(decision in ('allow', 'deny'), 'invalid fixture decision')
                    decisions.add(gate['approvalId'])
                    ctl.debug('task', 'respond', params={'sessionId': sid, 'command': {
                        'type': 'approval.respond', 'runId': gate['runId'], 'callId': gate['callId'],
                        'approvalId': gate['approvalId'], 'decision': decision}})
                    approved |= decision == 'allow'
                if run.get('status') in ('completed', 'failed', 'cancelled', 'indeterminate', 'releaseFailed'):
                    break
                time.sleep(.5 if on_poll else .08)
            model.assert_healthy()
            check(run.get('status') == 'completed' and len(results) == len(steps), ('incomplete run', run.get('status')))
            events, _ = ctl.db(sid)
            qa.dump(ctl.evidence / (backend + '-events.json'), events)
            return steps, results, events, approved
        finally:
            srv.shutdown()
            thread.join(2)


def observations(steps, events):
    requests = [e for e in events if e['type'] == 'tool.requested']
    check(len(requests) == len(steps), 'missing or repeated request')
    for (label, _), request in zip(steps, requests):
        check(request['payload']['providerCallId'] == label, 'request order')
        cid = request['callId']
        record = next((e['payload']['record'] for e in events if e['type'] == 'tool.completed' and e['callId'] == cid), {})
        out = record.get('output') or {}
        if out.get('job'):
            job_id = out['job']['jobId']
            job = next((e['payload']['job'] for e in reversed(events) if e['type'] == 'process.updated'
                        and e['payload']['job']['jobId'] == job_id), None)
            check(job and job['status'] != 'active', ('missing final job receipt', label))
            # The provider may have received only a running job. Pair the
            # terminal error and output from that same job for all assertions.
            record = {**record, 'error': job.get('error')}
            out = job['result'] or {}
        yield label, cid, record, out


def verify(ctl, backend, steps, results, events, approved):
    expected_git = qa.digest(ctl.pkg / 'libexec/workspace-git/bin/git.exe')
    for label, cid, record, out in observations(steps, events):
        facts = (out.get('details') or {}).get('sandbox') or {}
        code = out.get('exitCode')
        stdout = (out.get('stdout') or '').strip()
        case = {'backend': backend, 'case': label, 'exitCode': code, 'sandbox': facts,
                'environment': out.get('environment'), 'durationMs': out.get('durationMs')}
        ctl.report['cases'].append(case)
        try:
            if label == 'tag':
                check(not any(e['type'] == 'tool.started' and e['callId'] == cid for e in events)
                      and 'tool_input_invalid' in json.dumps(results[label]), 'tag grant did not fail before dispatch')
            else:
                check(facts.get('actualBackend') == backend and facts.get('selectedBackend') == backend
                      and out.get('executionScope') == 'workspace' and facts.get('networkGranted') is False, 'execution boundary')
                check(facts.get('processReaped') and facts.get('tempCleanup') == 'removed' and facts.get('outputArchived'), 'cleanup or archive')
                if backend == 'windows-mxc':
                    check(facts['mxcProbe']['tier'] == 'base-container', 'missing PSEC evidence')
                if label in ('pty', 'pty-timeout'):
                    check(out['environment']['terminal'] and out['environment']['interactive'], 'missing terminal receipt')
                    if label == 'pty':
                        check(code == 17 and 'tty-read-ok' in stdout and 'tty-stderr' in stdout
                              and not out.get('stderr'), 'terminal input, merged output or exit status')
                    else:
                        check(out.get('timedOut') is True and 'tty-waiting' in stdout, 'terminal timeout')
                elif label in ('private', 'parent-list', 'git-config'):
                    check(code == 42 and stdout == 'denied', 'missing file access denial')
                elif label == 'readonly':
                    check(code == 42 and stdout == 'denied' and (ctl.ws / 'seed').read_bytes() == b'seed', 'workspace read-only boundary')
                elif label == 'single':
                    check(approved and code == 42 and stdout.splitlines() == ['saved', 'denied']
                          and (ctl.root / 'approved.txt').read_text().strip() == 'approved'
                          and (ctl.root / 'sibling.txt').read_bytes() == b'unchanged', 'file grant boundary')
                elif label == 'expired':
                    check(code == 42 and stdout == 'denied' and (ctl.root / 'approved.txt').read_bytes() == b'approved', 'grant did not expire')
                elif label == 'timeout':
                    check(out.get('timedOut') is True, 'timeout')
                elif label == 'exit':
                    check(code == 17, 'nonzero exit')
                else:
                    check(code == 0, ('unexpected exit', code))
                    if label == 'read':
                        check(stdout == 'seed' and out['stderr'].strip() == 'split', 'stream contents')
                    elif label == 'locations':
                        check(stdout.splitlines() == ['child', 'seed', 'child'], 'relative or absolute Set-Location')
                    elif label == 'cwd':
                        lines = stdout.splitlines()
                        check(len(lines) == 4 and qa.winpath(lines[0]) == qa.winpath(lines[1]) == ctl.ws
                              and lines[3] in ('visible', 'denied'), 'unexpected cwd or parent metadata result')
                        case.update(logicalPath=lines[2], parentAttributes=lines[3])
                        if backend == 'windows-mxc':
                            check(lines[3] == 'denied', 'unexpected access to the ungranted parent')
                    elif label == 'offline':
                        check(stdout == '10013', ('expected WSAEACCES', stdout))
                    elif label == 'git-id':
                        check(stdout.lower() == expected_git.lower(), 'Git identity')
                    elif label == 'git-version':
                        check(stdout == ctl.report['gitVersion'], 'Git version')
                    elif label == 'git-branch':
                        check(stdout == 'mxc-test', 'branch')
                    elif label in ('git-root', 'git-subdir', 'system-git-root', 'node'):
                        check(qa.winpath(stdout) == ctl.ws, 'working directory')
                    elif label == 'git-prefix':
                        check(stdout.splitlines() == ['中文 fixture/', '../'], 'wrong absolute -C prefix')
                    elif label == 'git-pathspec':
                        check(stdout == 'inside.txt', 'wrong relative listing')
                    elif label == 'git-relative-status':
                        check(stdout == '?? inside.txt', 'wrong relative status')
                    elif label == 'git-status':
                        check('?? seed' in stdout.splitlines(), 'missing untracked fixture')
                    elif label == 'proxy-offline':
                        check(stdout == 'offline', 'proxy variable exposed offline')
                    elif label == 'system-git-version':
                        check(stdout == ctl.installed['git']['version'], 'system Git version')
                    elif label == 'git-bash':
                        check(stdout == 'started', 'Git Bash did not start')
                    elif label == 'dotnet':
                        check(stdout and stdout.splitlines() == ctl.installed['dotnet']['version'].splitlines(), 'SDK list')
            print('PASS', backend, label, flush=True)
        except AssertionError as exc:
            print('FAIL', backend, label, exc, flush=True)
            case['failure'] = str(exc)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--work-root')
    parser.add_argument('--installed-tools', action='store_true', help='Also compare Git for Windows, Git Bash, Node and .NET SDKs.')
    parser.add_argument('--shell', default='powershell7', choices=['powershell7', 'windowsPowerShell'])
    args = parser.parse_args()
    ctl = qa.Control(args)
    # A parent PowerShell 7 module path can break Windows PowerShell 5.1 autoload.
    ctl.env = {k: v for k, v in ctl.env.items() if k.upper() != 'PSMODULEPATH'}
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r'SOFTWARE\Microsoft\Windows NT\CurrentVersion') as key:
        ctl.report['windows'] = {k: winreg.QueryValueEx(key, k)[0] for k in ('EditionID', 'CurrentBuild', 'UBR')}
    ctl.report.update(shell=args.shell, architecture=os.environ['PROCESSOR_ARCHITECTURE'])
    ctl.report['gitVersion'] = local(ctl, ctl.pkg / 'libexec/workspace-git/bin/git.exe', '--version')
    ctl.installed = {}
    if args.installed_tools:
        for tool in ('git', 'node', 'dotnet'):
            path = Path(shutil.which(tool + '.exe')).resolve(strict=True)
            version = local(ctl, path, '--list-sdks' if tool == 'dotnet' else '--version')
            ctl.installed[tool] = {'path': str(path), 'sha256': qa.digest(path), 'version': version}
        ctl.report['installed'] = ctl.installed
    template = ctl.root / 'empty-template'
    template.mkdir()
    ctl.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1', GIT_TEMPLATE_DIR=str(template))
    local(ctl, 'git.exe', 'init', '-q', '-b', 'mxc-test', '.')
    (ctl.ws / 'seed').write_bytes(b'seed')
    (ctl.ws / '中文 fixture').mkdir()
    (ctl.ws / '中文 fixture' / 'inside.txt').write_bytes(b'child')
    # As in windows-git-metadata-debug.py, an elevated test shell may create
    # an Administrators-owned repository that the isolated Git must reject.
    owner = next(csv.reader(local(ctl, 'whoami.exe', '/user', '/fo', 'csv', '/nh').splitlines()))[1]
    local(ctl, 'icacls.exe', ctl.ws, '/setowner', '*' + owner, '/T', '/Q')
    check(local(ctl, 'git.exe', 'branch', '--show-current') == 'mxc-test', 'fixture repository')
    (ctl.root / 'sibling.txt').write_bytes(b'unchanged')
    (ctl.root / 'approved.txt').write_bytes(b'unchanged')
    config_hash = qa.digest(ctl.ws / '.git/config')
    ctl.env['ACHBIT_DEBUG_WINDOWS_SANDBOX'] = 'unknown'
    check(ctl.run([ctl.kernel, '--workspace-sandbox-status']).returncode != 0, 'unknown selection accepted')
    del ctl.env['ACHBIT_DEBUG_WINDOWS_SANDBOX']
    for backend in ('windows-lpac', 'windows-mxc'):
        ctl.state = ctl.root / backend
        ctl.env['ACHBIT_USER_ROOT'] = str(ctl.state)
        ctl.report['state'] = str(ctl.state)
        if backend == 'windows-mxc':
            ctl.env['ACHBIT_DEBUG_WINDOWS_SANDBOX'] = backend
        (ctl.root / 'approved.txt').write_bytes(b'unchanged')
        before = dacl(ctl)
        try:
            status = json.loads(local(ctl, ctl.kernel, '--workspace-sandbox-status'))
            ctl.report[backend] = status
            print(status, flush=True)
            check(status['backend'] == backend and status['available'], status)
            exercise(ctl, backend, args.shell)
        finally:
            try:
                ctl.shutdown()
            finally:
                try:
                    stopped = dacl(ctl)
                finally:
                    if backend == 'windows-lpac':
                        check(ctl.run([ctl.kernel, '--workspace-sandbox-reset'], timeout=180).returncode == 0, 'fixture LPAC reset')
                after = dacl(ctl)
                ctl.report[backend + '-aclUnchanged'] = before == after
                qa.dump(ctl.evidence / (backend + '-dacl.json'), {'before': before, 'stopped': stopped, 'after': after})
                qa.dump(ctl.evidence / 'comparison.json', ctl.report)
        if before != after:
            print('FAIL', backend, 'DACL changed after cleanup', flush=True)
        check(not any('S-1-15-' in v for v in after), 'fixture retains an AppContainer or capability ACE')
        check(config_hash == qa.digest(ctl.ws / '.git/config') and (ctl.ws / 'seed').read_bytes() == b'seed'
              and (ctl.root / 'sibling.txt').read_bytes() == b'unchanged', 'fixture changed')
        ctl.sessions.clear()
        ctl.endpoint = None
    check(ctl.report['windows-lpac-aclUnchanged'] and ctl.report['windows-mxc-aclUnchanged']
          and not any('failure' in case for case in ctl.report['cases']), 'comparison has failures')


if __name__ == '__main__':
    main()
