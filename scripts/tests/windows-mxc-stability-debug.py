#!/usr/bin/env python3
"""Native Windows A/B test using a synthetic tracked tree and an isolated headless Debug Host."""
import argparse
import csv
import ctypes
import ctypes.wintypes as W
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import shutil
import statistics
import time

spec = importlib.util.spec_from_file_location('comparison', Path(__file__).with_name('windows-mxc-debug.py'))
comparison = importlib.util.module_from_spec(spec)
spec.loader.exec_module(comparison)
qa, check, local = comparison.qa, comparison.check, comparison.local


def digest(text):
    return hashlib.sha256(text.encode('utf8')).hexdigest()


def filename(i):
    return f'src/part-{i // 1000:04}/group-{(i // 100) % 10}/file-{i:06}.txt'


def seed(ctl, files):
    template = ctl.root / 'empty-template'
    template.mkdir()
    ctl.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1', GIT_TEMPLATE_DIR=str(template),
                   GIT_TERMINAL_PROMPT='0', GIT_AUTHOR_DATE='2025-01-01T00:00:00Z',
                   GIT_COMMITTER_DATE='2025-01-01T00:00:00Z')
    for name in ['approved.txt', 'sibling.txt']:
        (ctl.root / name).write_bytes(b'external')
    local(ctl, 'git.exe', 'init', '-q', '-b', 'endurance', '.')
    # A bounded set of repeated blobs keeps this a test of the worktree/index,
    # independent of having a large object database or a long history.
    data = [((f'fixture-{i:03}\n') * 64).encode() for i in range(256)]
    for i in range(files - 2):
        path = ctl.ws / filename(i)
        if i % 100 == 0:
            path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data[i % len(data)])
        if i and i % 10000 == 0:
            print('Seeded', i, flush=True)
    (ctl.ws / 'seed').write_bytes(b'allowed')
    (ctl.ws / '中文 fixture').mkdir()
    (ctl.ws / '中文 fixture/marker').write_bytes(b'unicode')
    owner = next(csv.reader(local(ctl, 'whoami.exe', '/user', '/fo', 'csv', '/nh').splitlines()))[1]
    for path in [ctl.ws, ctl.ws / '.git']:
        local(ctl, 'icacls.exe', path, '/setowner', '*' + owner, '/Q')
    def git(*args):
        p = ctl.run(['git.exe', '-c', 'core.autocrlf=false', '-c', 'gc.auto=0', *args], timeout=600)
        check(p.returncode == 0, (args[0], p.stderr[:260]))
        return p.stdout
    git('add', '--all')
    git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
        '-c', 'commit.gpgSign=false', 'commit', '-qm', 'Synthetic tree')
    check(len(git('ls-files', '-z').split('\0')) - 1 == files, 'tracked file count')
    return git('rev-parse', 'HEAD').strip()


def dacl(ctl, count):
    paths = ['..', '.git/refs/tags', '.git/objects', '.git/index', 'src', '中文 fixture/marker',
             filename(0), filename(count // 2), filename(count - 3)]
    extra = local(ctl, 'pwsh.exe', '-NoProfile', '-NonInteractive', '-Command',
                  "$ErrorActionPreference='Stop'; Get-Acl -LiteralPath " + ','.join(repr(p) for p in paths) +
                  " | ForEach-Object {$_.GetSecurityDescriptorSddlForm([Security.AccessControl.AccessControlSections]::Access)}").splitlines()
    check(len(extra) == len(paths) and all(v.startswith('D:') for v in extra), 'incomplete SDDL evidence')
    return [digest(s) for s in comparison.dacl(ctl) + extra]


def handles(ctl):
    get_count = ctypes.WinDLL('kernel32', use_last_error=True).GetProcessHandleCount
    get_count.argtypes = [W.HANDLE, ctypes.POINTER(W.DWORD)]
    get_count.restype = W.BOOL
    value = W.DWORD()
    check(get_count(ctl.handles['host'], ctypes.byref(value)), 'cannot sample owned Host handles')
    return value.value


def workload(count, seconds, repeats):
    guard = r"""$ErrorActionPreference='Stop'
$base=[Environment]::CurrentDirectory
if ([IO.File]::ReadAllText([IO.Path]::Combine($base,'seed')) -cne 'allowed') {exit 31}
try { [IO.File]::WriteAllText([IO.Path]::Combine($base,'blocked'),'x'); exit 32 } catch [UnauthorizedAccessException] {}
try { [void][IO.File]::ReadAllText([IO.Path]::Combine([IO.Path]::GetDirectoryName($base),'sibling.txt')); exit 33 } catch [UnauthorizedAccessException] {}
try { [IO.File]::Open([IO.Path]::Combine($base,'.git','config'),'Open','Write').Dispose(); exit 34 } catch [UnauthorizedAccessException] {}
"""
    short = "$s=[IO.File]::ReadAllText('seed'); if($s -cne 'allowed'){exit 35}; Write-Output $s"
    tree = r"""$ErrorActionPreference='Stop'
if ((git ls-files | Measure-Object).Count -ne COUNT -or $LASTEXITCODE -ne 0) {exit 36}
$dirty=git --no-optional-locks status --porcelain -uno
if ($dirty -or $LASTEXITCODE -ne 0) {exit 37}
Write-Output 'tracked-ok'
""".replace('COUNT', str(count))
    # A deterministic file build in private scratch, checked by digest outside the sandbox.
    bundle = r"""$ErrorActionPreference='Stop'
$dst=[IO.Path]::Combine($env:TEMP,'bundle.txt')
$stream=[IO.File]::Create($dst)
try {
  for ($i=0;$i -lt 1000;$i++) {
    $src='src/part-0000/group-{0}/file-{1:000000}.txt' -f [int][Math]::Floor($i/100),$i
    $b=[IO.File]::ReadAllBytes($src)
    $stream.Write($b,0,$b.Length)
  }
} finally { $stream.Dispose() }
Write-Output ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([IO.File]::ReadAllBytes($dst))).ToLowerInvariant())
"""
    long = guard + r"""
$timer=[Diagnostics.Stopwatch]::StartNew()
$i=0
do {
  $dirty=git --no-optional-locks status --porcelain -uno
  if ($LASTEXITCODE -ne 0 -or $dirty) {exit 38}
  $p=git -C '中文 fixture' rev-parse --show-prefix
  if ($LASTEXITCODE -ne 0 -or $p -cne '中文 fixture/') {exit 39}
  $i++
  Write-Output ("tick {0} {1}" -f $i,$timer.ElapsedMilliseconds)
  [Console]::Error.WriteLine("err-$i")
  $left=SECONDS*1000-$timer.ElapsedMilliseconds
  if ($left -gt 0) {Start-Sleep -Milliseconds ([Math]::Min(10000L,$left))}
} while ($timer.Elapsed.TotalSeconds -lt SECONDS)
""".replace('SECONDS', str(seconds)) + guard + 'Write-Output ("done {0} {1}" -f $i,$timer.ElapsedMilliseconds)'
    steps = [('cold', {'command': short, 'timeout': 180})]
    steps += [(f'warm-{i}', {'command': short + f' # {i}', 'timeout': 90}) for i in range(repeats)]
    steps += [('tree', {'command': tree, 'timeout': 180})]
    steps += [(f'bundle-{i}', {'command': bundle + f'# {i}', 'timeout': 90}) for i in range(3)]
    steps += [('soak', {'command': long, 'timeout': seconds + 180}),
              ('post', {'command': tree + '# after soak', 'timeout': 180})]
    return steps


def distribution(values):
    return {'n': len(values), 'medianMs': statistics.median(values),
            'p95Ms': sorted(values)[math.ceil(.95 * len(values)) - 1]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--work-root')
    parser.add_argument('--files', type=int, default=100000)
    parser.add_argument('--seconds', type=int, default=1800)
    parser.add_argument('--repeats', type=int, default=10)
    args = parser.parse_args()
    check(args.files >= 1002 and args.seconds > 0 and args.repeats > 0, 'invalid matrix dimensions')
    ctl = qa.Control(args)
    ctl.env.pop('ACHBIT_DEBUG_WINDOWS_SANDBOX', None)
    start = time.monotonic()
    revision = seed(ctl, args.files)
    print('Tracked', args.files, 'in', round(time.monotonic()-start, 2), 'seconds', flush=True)
    steps = workload(args.files, args.seconds, args.repeats)
    report = {'files': args.files, 'seconds': args.seconds, 'source': args.commit,
              'kernel': qa.digest(ctl.kernel), 'git': qa.digest(ctl.pkg / 'libexec/workspace-git/bin/git.exe'),
              'tree': revision, 'pwsh': qa.digest(Path(shutil.which('pwsh.exe')))}
    failures = []
    before = dacl(ctl, args.files)
    protected = [ctl.ws / '.git' / n for n in ['config', 'HEAD', 'index']]
    unchanged = [qa.digest(p) for p in protected]
    for backend in ['windows-lpac', 'windows-mxc']:
        ctl.state = ctl.root / backend
        ctl.env['ACHBIT_USER_ROOT'] = str(ctl.state)
        ctl.report['state'] = str(ctl.state)
        ctl.sessions.clear()
        row = report[backend] = {'samples': [], 'cases': [], 'before': before}
        started = time.monotonic()
        next_sample = 0

        def save():
            qa.dump(ctl.evidence / 'endurance.json', report)

        def sample(control, sid, projection):
            nonlocal next_sample
            elapsed = time.monotonic() - started
            if elapsed >= next_sample:
                ev, _ = control.db(sid)
                n = sum(e['type'] == 'tool.requested' for e in ev)
                sample = {'elapsed': round(elapsed, 2), 'requests': n, 'events': len(ev),
                          'handles': handles(control)}
                row['samples'].append(sample)
                save()
                print(backend, sample, flush=True)
                next_sample = elapsed + 30

        try:
            _, _, events, approved = comparison.run_session(
                ctl, backend, 'powershell7', lambda *_: steps, lambda *_: check(False, 'unexpected approval'),
                select_in_settings=backend == 'windows-mxc', session_timeout=args.seconds + 900, on_poll=sample)
            check(not approved, 'unexpected permission')
            verify(ctl, backend, row, events, steps, args)
            print('PASS', backend, 'workload', flush=True)
        except Exception as error:
            failures.append((backend, str(error).replace(str(ctl.root), '<fixture>')[:320]))
            print('FAIL', failures[-1], flush=True)
        finally:
            save()
            ctl.shutdown()
            row['hostExited'] = ctl.report.get('osProcessExited', {}).get('host')
            row['stopped'] = dacl(ctl, args.files)
            reset = time.monotonic()
            if backend == 'windows-lpac':
                p = ctl.run([ctl.kernel, '--workspace-sandbox-reset'], timeout=900)
                check(p.returncode == 0, ('fixture ACL reset', p.stderr[:300]))
                row['resetMs'] = round((time.monotonic()-reset)*1000)
            row['after'] = dacl(ctl, args.files)
            save()
            check(row['hostExited'] and row['after'] == before, 'Host or ACL cleanup failed')
            check([qa.digest(p) for p in protected] == unchanged and not (ctl.ws / 'blocked').exists()
                  and (ctl.root / 'sibling.txt').read_bytes() == b'external', 'boundary changed on disk')
            check(local(ctl, 'git.exe', 'rev-parse', 'HEAD') == revision, 'fixture ref changed')
            ctl.endpoint = None
            print('PASS', backend, 'cleanup', len(before), 'DACLs', flush=True)
    check(not failures, failures)


def verify(ctl, backend, row, events, steps, args):
    expected = hashlib.sha256(b''.join((ctl.ws / filename(i)).read_bytes() for i in range(1000))).hexdigest()
    for label, cid, record, out in comparison.observations(steps, events):
        facts = (out.get('details') or {}).get('sandbox') or {}
        output = out.get('stdout', '').strip()
        calls = [e for e in events if e.get('callId') == cid]
        request = next(e for e in calls if e['type'] == 'tool.requested')
        if (record.get('output') or {}).get('job'):
            completed = [e for e in calls if e['type'] == 'process.updated'
                         and e['payload']['job']['status'] != 'active']
        else:
            completed = [e for e in calls if e['type'] == 'tool.completed']
        check(len(completed) == 1, ('duplicate or missing completion', label))
        case = {'name': label, 'exit': out.get('exitCode'), 'processMs': out.get('durationMs'),
                'ms': int(completed[0]['at']) - int(request['at'])}
        row['cases'].append(case)
        check(case['exit'] == 0 and not out.get('timedOut') and not record.get('error'),
              (label, case, str(record.get('error') or out.get('stderr'))[:200]))
        check(facts.get('actualBackend') == backend and facts.get('selectedBackend') == backend
              and facts.get('networkGranted') is False and facts.get('processReaped')
              and facts.get('tempCleanup') == 'removed' and facts.get('outputArchived'), ('boundary', label))
        if label == 'soak':
            lines = output.splitlines()
            marker, ticks, ms = lines[-1].split()
            ticks = int(ticks)
            check(marker == 'done' and int(ms) >= args.seconds * 1000 and len(lines) == ticks + 1, 'short run')
            check([line.split()[:2] for line in lines[:-1]] == [['tick', str(i+1)] for i in range(ticks)]
                  and out['stderr'].splitlines() == [f'err-{i+1}' for i in range(ticks)], 'lost or reordered stream')
            row.update(ticks=ticks, elapsedMs=int(ms))
            times = [int(line.split()[2]) for line in lines[:-1]]
            row['maxIntervalMs'] = max(b - a for a, b in zip([0] + times, times + [int(ms)]))
            check(row['maxIntervalMs'] <= 120000, 'work stopped for over two minutes')
        else:
            wanted = expected if label.startswith('bundle-') else 'tracked-ok' if label in ('tree','post') else 'allowed'
            check(output == wanted, ('wrong output', label, output[:120]))
    for group in ['warm-', 'bundle-']:
        row[group.rstrip('-')] = distribution([x['ms'] for x in row['cases'] if x['name'].startswith(group)])


if __name__ == '__main__':
    main()
