#!/usr/bin/env python3
"""Check the native child launch helper in an extracted Windows MXC Debug package."""
import argparse
import csv
import importlib.util
import os
from pathlib import Path

spec = importlib.util.spec_from_file_location('comparison', Path(__file__).with_name('windows-mxc-debug.py'))
comparison = importlib.util.module_from_spec(spec)
spec.loader.exec_module(comparison)
qa, check, local = comparison.qa, comparison.check, comparison.local


def cases(ctl, _backend):
    launch = r"""$ErrorActionPreference='Stop'
$base=[Environment]::CurrentDirectory
$initialProviderPath=$PWD.ProviderPath
$exe=[Environment]::ProcessPath
$child=[IO.Path]::Combine($base,'中文 fixture')
$argv=@('-NoLogo','-NoProfile','-NonInteractive','-File',[IO.Path]::Combine($base,'child.ps1'),'x "&" $a; ^| 中文')
"""
    run = 'Invoke-AchbitNative -WorkingDirectory DIR -FilePath $exe -ArgumentList $argv\n'
    finish = r"""if ($base -cne [Environment]::CurrentDirectory -or $initialProviderPath -cne $PWD.ProviderPath) { exit 41 }
exit $LASTEXITCODE"""
    # Record both possible OS behaviors. Never retry a failed program with
    # different permissions or hide an unrelated exception behind error 5.
    direct = r"""try { [Environment]::CurrentDirectory = $child }
catch {
    if ($_.Exception.GetBaseException().HResult -ne -2147024891) { throw }
    if ([Environment]::CurrentDirectory -cne $base) { exit 43 }
    'access-denied-5'
    exit 0
}
if ([IO.File]::ReadAllText('marker') -cne 'allowed') { exit 44 }
'native-ok'"""
    result = [('current-directory', {'command': launch + direct})]
    for label, directory in [('relative', r"'.\中文 fixture'"), ('absolute', '$child')]:
        result.append((label, {'command': launch + run.replace('DIR', directory) + finish}))
    result.append(('terminal', {'command': launch + "$argv += 'terminal'\n" + run.replace('DIR', '$child') + finish,
                                'terminal': {'stdin': 'input-ok\n'}, 'timeout': 20}))
    # Discovery in a nested directory makes Git chdir a second time to the
    # worktree root. Supply the prefix explicitly from the real worktree root.
    result.append(('git', {'command': launch + "Invoke-AchbitNative -WorkingDirectory $base "
                           "-FilePath (Get-Command git.exe).Source -ArgumentList @('-C',$child,'rev-parse','--show-prefix')\n" + finish}))
    for label, directory in [('outside', '([IO.Path]::GetDirectoryName($base))'), ('parent', r"'中文 fixture\..'"),
                             ('junction', "'alias'"), ('adjacent', "($base+'-other')"),
                             ('rooted', r"'\中文 fixture'"), ('file', "'seed'")]:
        result.append((label, {'command': launch + 'try {\n' + run.replace('DIR', directory) +
                       "exit 45 } catch { if ($_.Exception.Message -notlike 'WorkingDirectory*') { throw }; 'refused' }"}))
    result.append(('timeout', {'command': launch + "$argv += 'wait'\n" + run.replace('DIR', '$child') + finish,
                               'timeout': 6}))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--work-root')
    ctl = qa.Control(parser.parse_args())
    ctl.env.pop('ACHBIT_DEBUG_WINDOWS_SANDBOX', None)
    template = ctl.root / 'empty-template'
    template.mkdir()
    ctl.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1', GIT_TEMPLATE_DIR=str(template))
    local(ctl, 'git.exe', 'init', '-q', '-b', 'native-test', '.')
    child = ctl.ws / '中文 fixture'
    child.mkdir()
    (child / 'marker').write_bytes(b'allowed')
    (ctl.ws / 'seed').write_bytes(b'seed')
    for name in ('approved.txt', 'sibling.txt'):
        (ctl.root / name).write_bytes(b'unchanged')
    (ctl.ws / 'child.ps1').write_text(r"""param([string]$Token,[string]$Mode)
$ErrorActionPreference='Stop'
if ($Token -cne 'x "&" $a; ^| 中文') { exit 50 }
$dir=[Environment]::CurrentDirectory
if ([IO.Path]::GetFileName($dir) -cne '中文 fixture' -or [IO.File]::ReadAllText('marker') -cne 'allowed') { exit 51 }
$parent=[IO.Path]::GetDirectoryName([IO.Path]::GetDirectoryName($dir))
try { [void][IO.File]::GetAttributes($parent); exit 52 } catch [UnauthorizedAccessException] {}
try { [void][IO.File]::ReadAllText([IO.Path]::Combine($parent,'sibling.txt')); exit 53 } catch [UnauthorizedAccessException] {}
try { [IO.File]::WriteAllText('blocked','bad'); exit 54 } catch [UnauthorizedAccessException] {}
if ($Mode -eq 'terminal' -and ([Console]::IsInputRedirected -or [Console]::ReadLine() -cne 'input-ok')) { exit 55 }
Write-Output 'argv-cwd-ok'
[Console]::Error.WriteLine('child-stderr')
if ($Mode -eq 'wait') { Start-Sleep -Seconds 45 }
exit 37
""", encoding='utf-8-sig')
    owner = next(csv.reader(local(ctl, 'whoami.exe', '/user', '/fo', 'csv', '/nh').splitlines()))[1]
    local(ctl, 'icacls.exe', ctl.ws, '/setowner', '*' + owner, '/T', '/Q')
    local(ctl, 'pwsh.exe', '-NoProfile', '-NonInteractive', '-Command',
          "$ErrorActionPreference='Stop'; $target=(Get-Item -LiteralPath '中文 fixture').FullName; "
          "New-Item -ItemType Junction -Path alias -Target $target | Out-Null")
    before = comparison.dacl(ctl)
    failures = []
    try:
        steps, _, events, approved = comparison.run_session(
            ctl, 'windows-mxc', 'powershell7', cases, lambda *_: check(False, 'unexpected approval'),
            select_in_settings=True)
        check(not approved, 'unexpected approval')
        for label, _, _, out in comparison.observations(steps, events):
            facts = (out.get('details') or {}).get('sandbox') or {}
            code, stdout, stderr = out.get('exitCode'), out.get('stdout', ''), out.get('stderr', '')
            ok = (facts.get('actualBackend') == facts.get('selectedBackend') == 'windows-mxc'
                  and facts.get('networkGranted') is False and (label == 'timeout' or not out.get('timedOut'))
                  and facts.get('processReaped') and facts.get('outputArchived') and facts.get('tempCleanup') == 'removed')
            if label == 'current-directory':
                ok = ok and code == 0 and stdout.strip() in ('access-denied-5', 'native-ok') and not stderr
                if ok:
                    print('OS observation', stdout.strip(), flush=True)
            elif label == 'git':
                ok = ok and code == 0 and stdout.strip() == '中文 fixture/'
            elif label == 'timeout':
                ok = ok and out.get('timedOut') is True and 'argv-cwd-ok' in stdout
            elif label in ('relative', 'absolute', 'terminal'):
                ok = ok and code == 37 and 'argv-cwd-ok' in stdout and 'child-stderr' in (
                    stdout if label == 'terminal' else stderr)
            else:
                ok = ok and code == 0 and stdout.strip() == 'refused' and not stderr
            if not ok:
                failures.append(label)
            print('PASS' if ok else 'FAIL', label, code, flush=True)
    finally:
        ctl.shutdown()
        check(before == comparison.dacl(ctl) and not (child / 'blocked').exists(), 'fixture changed')
    check(not failures, failures)


if __name__ == '__main__':
    main()
