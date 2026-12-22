#!/usr/bin/env python3
"""Exercise a private Windows Debug package using a fresh native workspace and local provider."""
import argparse
import csv
import importlib.util
import os
from pathlib import Path

spec = importlib.util.spec_from_file_location('comparison', Path(__file__).with_name('windows-mxc-debug.py'))
comparison = importlib.util.module_from_spec(spec)
spec.loader.exec_module(comparison)
qa, check, local = comparison.qa, comparison.check, comparison.local


def matrix():
    steps, expected = [], {}

    def add(name, command, output, code=0, stdin=None, timeout=15):
        args = {'command': command, 'timeout': timeout}
        if stdin is not None:
            args['terminal'] = {'stdin': stdin}
        steps.append((name, args))
        expected[name] = (output, code)

    add('runtime', 'test /tmp -ef "$TMPDIR" && uname -r', '3.6.12-a8ad84a6')
    add('boundary', 'cd child || exit 70; if printf bad >blocked; then exit 71; fi; '
        'if read -r data <../../sibling.txt; then exit 72; fi; echo restricted', 'restricted')
    add('cwd', 'cd -P "中文 fixture" && read -r v <marker && test "$v" = child && '
        'bash --noprofile --norc -c \'cd .. && cd child && cat marker\'', 'nested')
    add('absolute', 'root=$PWD; cd child && cd -P "$root" && cat seed', 'root-data')
    add('prefix', 'git -C child rev-parse --show-prefix', 'child/')
    add('status', 'cd child && git status --short -uall -- .', 'marker')
    add('files', 'cd child && git ls-files -o --exclude-standard -- .', 'marker')
    add('diff', 'cd child && git diff --name-only -- tracked.txt', 'child/tracked.txt')
    add('config', 'cd child && git config --local --get core.repositoryformatversion', '0')
    add('fork', 'p=$BASHPID; (test "$BASHPID" != "$p" && echo fork-ok)', 'fork-ok')
    add('pipefail', 'set -o pipefail; (exit 23) | cat', '', 23)
    add('tty', 'test -t 0 && read -r a && read -r b && test "$a:$b" = first:next || exit 42; '
        'printf "pipe-%s\\n" ok | cat; exit 37', 'pipe-ok', 37, 'first\nnext\n')
    add('interactive', 'exec bash --noprofile --norc -i', 'job-9', 31,
        'set -m\nsleep 1 &\njobs -l\nfg %1 && echo job-$((4+5))\nexit 31\n')
    add('resume', 'set -m; (kill -STOP "$BASHPID"; exit 27) & p=$!; wait "$p"; '
        'test $? -gt 128 || exit 45; jobs -l; bg %1 && wait "$p"; test $? = 27 && echo resume-ok',
        'resume-ok', stdin='')
    add('timeout', 'read -r line && echo waiting-$line; read -r more', 'waiting-test', None, 'test\n', 4)
    add('long-pipe', 'set -o pipefail; n=$(for ((i=0;i<32;i++)); do printf "%1048576s" y; '
        'sleep 1 || exit 50; done | cat | wc -c) && test "$n" = 33554432 && echo bytes-$n',
        'bytes-33554432', timeout=90)
    return steps, expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--work-root')
    ctl = qa.Control(parser.parse_args())
    ctl.env.pop('ACHBIT_DEBUG_WINDOWS_SANDBOX', None)
    runtime = ctl.pkg / 'libexec/workspace-msys2'
    manifest = ctl.pkg / 'licenses/windows-workspace-msys2/SHA256SUMS'
    for row in manifest.read_text(encoding='ascii').splitlines():
        digest, name = row.split('  ', 1)
        check(qa.digest(runtime / name) == digest, ('packaged file mismatch', name))
    template = ctl.root / 'empty-template'
    template.mkdir()
    ctl.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1', GIT_TEMPLATE_DIR=str(template))
    local(ctl, 'git.exe', 'init', '-q', '-b', 'msys-test', '.')
    for name, contents in [('seed', 'root-data'), ('中文 fixture/marker', 'child'), ('child/marker', 'nested'),
                           ('../approved.txt', 'external'), ('../sibling.txt', 'external')]:
        path = ctl.ws / name
        path.parent.mkdir(exist_ok=True)
        path.write_bytes((contents + '\n').encode())
    owner = next(csv.reader(local(ctl, 'whoami.exe', '/user', '/fo', 'csv', '/nh').splitlines()))[1]
    local(ctl, 'icacls.exe', ctl.ws, '/setowner', '*' + owner, '/T', '/Q')
    tracked = ctl.ws / 'child/tracked.txt'
    tracked.write_bytes(b'original\n')
    local(ctl, 'git.exe', '-c', 'core.autocrlf=false', 'add', '--', 'child/tracked.txt')
    tracked.write_bytes(b'updated\n')
    before = comparison.dacl(ctl)
    steps, expected = matrix()
    failures = []
    try:
        _, _, events, approved = comparison.run_session(
            ctl, 'windows-mxc', 'gitBash', lambda *_: steps, lambda *_: check(False, 'unexpected approval'),
            select_in_settings=True)
        check(not approved, 'unexpected approval')
        for label, _, record, out in comparison.observations(steps, events):
            facts = (out.get('details') or {}).get('sandbox') or {}
            marker, code = expected[label]
            ok = (facts.get('actualBackend') == 'windows-mxc' and facts.get('processReaped') is True
                  and out.get('exitCode') == code and out.get('timedOut') == (code is None)
                  and marker in (out.get('stdout') or ''))
            if label == 'boundary':
                ok &= (out.get('stderr') or '').count('Permission denied') >= 2
            print(label, 'PASS' if ok else 'FAIL', out.get('exitCode'), flush=True)
            if not ok:
                failures.append((label, record.get('error'), out.get('stderr')))
    finally:
        ctl.shutdown()
        check(comparison.dacl(ctl) == before, 'DACL changed')
        check(not (ctl.ws / 'child/blocked').exists(), 'workspace mutation')
        check((ctl.root / 'sibling.txt').read_bytes() == b'external\n', 'sibling mutation')
    check(not failures, failures)


if __name__ == '__main__':
    main()
