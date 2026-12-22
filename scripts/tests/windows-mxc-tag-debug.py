#!/usr/bin/env python3
"""Exercise exact, single-call MXC Git tag decisions in a disposable Debug project."""
import argparse
import csv
import importlib.util
import json
import os
from pathlib import Path

spec = importlib.util.spec_from_file_location('comparison', Path(__file__).with_name('windows-mxc-debug.py'))
comparison = importlib.util.module_from_spec(spec)
spec.loader.exec_module(comparison)
qa, check, local = comparison.qa, comparison.check, comparison.local


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--work-root')
    parser.add_argument('--shell', choices=['powershell7', 'gitBash'], default='powershell7')
    args = parser.parse_args()
    ctl = qa.Control(args)
    ctl.env.pop('ACHBIT_DEBUG_WINDOWS_SANDBOX', None)
    template = ctl.root / 'empty-template'
    template.mkdir()
    ctl.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1', GIT_TEMPLATE_DIR=str(template))
    local(ctl, 'git.exe', 'init', '-q', '-b', 'tag-test', '.')
    (ctl.ws / 'seed').write_bytes(b'seed')
    for path in ('approved.txt', 'sibling.txt'):
        (ctl.root / path).write_bytes(b'external')
    local(ctl, 'git.exe', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
          'commit', '--allow-empty', '-qm', 'fixture')
    oid = local(ctl, 'git.exe', 'rev-parse', 'HEAD')
    blob = local(ctl, 'git.exe', 'hash-object', '-w', 'seed')
    tags = ctl.ws / '.git/refs/tags'
    local(ctl, 'git.exe', 'tag', 'packed', oid)
    local(ctl, 'git.exe', 'pack-refs', '--all')
    (tags / 'held.lock').write_bytes(b'foreign')
    (tags / 'existing').write_bytes((oid + '\n').encode())
    owner = next(csv.reader(local(ctl, 'whoami.exe', '/user', '/fo', 'csv', '/nh').splitlines()))[1]
    local(ctl, 'icacls.exe', ctl.ws, '/setowner', '*' + owner, '/T', '/Q')
    before = comparison.dacl(ctl)
    config = qa.digest(ctl.ws / '.git/config')
    packed = qa.digest(ctl.ws / '.git/packed-refs')
    steps, expected, seen = [], {}, set()

    def add(label, command, name=None, **kwargs):
        if label in ('default', 'expired') and args.shell == 'powershell7':
            command += '; exit $LASTEXITCODE'
        arguments = {'command': command, **kwargs}
        if label not in ('default', 'expired'):
            arguments['requestFileAccess'] = {'gitMetadataWrite': ['refs/tags'], 'reason': 'Create one fixture tag.'}
        if name:
            expected[label] = name
        steps.append((label, arguments))

    add('default', f'git tag blocked {oid}')
    add('compound', f'git tag chained {oid}; echo never')
    add('terminal', f'git tag interactive {oid}', terminal={'stdin': 'never\n'})
    add('symbolic', 'git tag mutable HEAD')
    add('network', f'git tag online {oid}', requestNetworkPermission='Fixture only, must not start.')
    add('deny', f'git tag declined {oid}', 'declined')
    add('allow', f'git tag approved {oid}', 'approved')
    add('expired', f'git tag unapproved {oid}')
    add('update', f'git update-ref refs/tags/update {oid} ' + '0' * 40, 'update')
    add('existing', f'git tag existing {oid}', 'existing')
    add('packed', f'git tag packed {oid}', 'packed')
    add('held', f'git tag held {oid}', 'held')
    add('blob', f'git tag blob {blob}', 'blob')
    add('missing', 'git tag missing ' + 'f' * 40, 'missing')
    add('rebound', f'git tag replaced {oid}', 'replaced')
    saved = tags.with_name('saved-tags')
    repeated = []

    def decide(_ctl, step, preview):
        label = step[0]
        check(label in expected, ('unexpected approval', label))
        dest = tags / expected[label]
        check(preview['approvalReviewer'] == 'user' and preview['authorizationScopes'] == []
              and not preview.get('authorizationScope') and not preview['fileAccess']['read']
              and [qa.winpath(x) for x in preview['fileAccess']['write']] == [dest, dest.with_name(dest.name + '.lock')]
              and not preview['operation']['arguments'].get('requestNetworkPermission'), ('incorrect scope', label))
        if label in seen:
            check(label == 'rebound' and not repeated and not list(tags.iterdir()), ('unexpected replay', label))
            repeated.append(label)
            return 'deny'
        seen.add(label)
        if label == 'rebound':
            tags.rename(saved)
            tags.mkdir()
        return 'deny' if label == 'deny' else 'allow'

    try:
        _, results, events, _ = comparison.run_session(
            ctl, 'windows-mxc', args.shell, lambda *_: steps, decide,
            select_in_settings=True, multiple_decisions=True)
        qa.dump(ctl.evidence / 'tag-results.json', results)
        check(set(expected) == seen, ('missing decision', set(expected) - seen))
        check(repeated == ['rebound'] and saved.is_dir() and not list(tags.iterdir()) and not (saved / 'replaced').exists(),
              'approval followed a replaced directory')
        tags.rmdir()
        saved.rename(tags)
        for label, cid, record, out in comparison.observations(steps, events):
            code = out.get('exitCode')
            started = any(e['type'] == 'tool.started' and e['callId'] == cid for e in events)
            if label in ('compound', 'terminal', 'symbolic', 'network'):
                check(not started and 'tool_input_invalid' in json.dumps(results[label]), ('unrestricted input', label))
            elif label == 'deny':
                check(not started, 'denied transaction started')
            elif label in ('allow', 'update'):
                dest = tags / expected[label]
                facts = (out.get('details') or {}).get('sandbox') or {}
                check(code == 0 and facts.get('actualBackend') == 'windows-mxc'
                      and facts.get('networkGranted') is False and facts.get('processReaped')
                      and facts.get('tempCleanup') == 'removed', ('transaction receipt', label, code, record.get('error')))
                check(dest.read_bytes() == (oid + '\n').encode()
                      and local(ctl, 'git.exe', 'rev-parse', 'refs/tags/' + dest.name) == oid, 'wrong commit')
                check(out.get('gitTagTransaction') == {'created': 'refs/tags/' + dest.name, 'oid': oid},
                      'missing exact tag receipt')
                check(out.get('stdout', '').strip() == 'commit', 'missing original verifier output')
            elif label in ('default', 'expired'):
                check(started and code == 128 and 'Permission denied' in out.get('stderr', ''), ('unexpected write', label))
            elif label == 'missing':
                check(started and code == 128 and 'could not get object info' in out.get('stderr', ''), 'unverified object')
            elif label == 'rebound':
                check(not started or results[label].get('error'), 'replaced directory was accepted')
            else:
                reason = {'held': 'Create exclusive tag lock', 'blob': 'not a commit',
                          'existing': 'cannot replace', 'packed': 'packed ref conflicts'}[label]
                refusal = (record.get('error') or {}).get('message', '')
                check(reason in refusal, ('missing refusal', label))
            print('PASS', args.shell, label, flush=True)
        check({p.name for p in tags.iterdir()} == {'existing', 'held.lock', 'approved', 'update'}, 'residual file')
        check((tags / 'held.lock').read_bytes() == b'foreign' and (tags / 'existing').read_bytes() ==
              (oid + '\n').encode(), 'foreign file changed')
        check(qa.digest(ctl.ws / '.git/config') == config and qa.digest(ctl.ws / '.git/packed-refs') == packed,
              'unrelated metadata changed')
    finally:
        ctl.shutdown()
        check(before == comparison.dacl(ctl), 'project DACL drift')


if __name__ == '__main__':
    main()
