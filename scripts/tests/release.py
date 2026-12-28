#!/usr/bin/env python3
"""Real disposable Git effects with compiler/Docker/GitHub boundaries replaced, never a live release."""
import base64
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts'))
import release
import version

spec = importlib.util.spec_from_file_location('package_updates', ROOT / 'scripts/package-updates.py')
updates = importlib.util.module_from_spec(spec)
spec.loader.exec_module(updates)


def write(root, name, data):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data, encoding='utf-8')
    return path


def git(root, *args):
    result = subprocess.run(['git', *args], cwd=root, text=True, capture_output=True, check=True)
    return result.stdout.rstrip('\n')


class Boundaries(release.Workflow):
    """Use real git/version/manifest code; replace only external services and compilers."""
    def __init__(self, *args, remote, **kwargs):
        super().__init__(*args, **kwargs)
        self.remote = remote
        self.calls = []
        self.machine = 'x86_64'
        self.missing_cli_sdk = False
        self.fail_test = False
        self.wrong_mount = False
        self.bad_assets = False
        self.base_changed = False
        self.pr = None
        self.published = None
        self.uploaded = {}

    def verify_desktop_inputs(self):
        # These fixtures have no real signed binaries or Docker compiler.
        self.calls.append(['fixture', 'verify_desktop_inputs'])

    def archive(self, name, platform, *, minimal=False):
        artifact = self.output / 'bin' / name
        artifact.parent.mkdir(parents=True, exist_ok=True)
        plugins = [] if minimal else [p['uri'] for p in release.native_plugins.contracts().values()]
        info = dict(platform=platform, version=version.project_version(self.root),
                    bundledNativePlugins=plugins, bundledSkills=not minimal,
                    pluginKeyFingerprints=release.native_plugins.fingerprints(),
                    extraField='never copied to receipt')
        if plugins:
            info['preinstallSha256'] = 'a' * 64
        metadata = write(self.output, 'BUILDINFO.json', json.dumps(info))
        folder = name.removesuffix('.tar.xz') if minimal else platform
        with tarfile.open(artifact, 'w:xz' if minimal else 'w:gz') as output:
            output.add(metadata, arcname=folder + '/BUILDINFO.json')
        return artifact

    def minimal(self, arch):
        name = f'Achbit-CLI-{version.project_version(self.root)}-linux-{arch}-minimal.tar.xz'
        artifact = self.archive(name, 'linux-' + arch, minimal=True)
        digest = hashlib.sha256(artifact.read_bytes()).hexdigest()
        write(self.output, 'bin/' + name + '.sha256', f'{digest}  {name}\n')

    def run(self, command, env=None, pid_file=None):
        command = list(map(str, command))
        self.calls.append(command)
        if command[0] == 'make':
            return 'container=fixture-dev\nworkdir=/workspace'
        if command[:2] == ['docker', 'inspect']:
            source = str(self.root / 'wrong') if self.wrong_mount else str(self.root)
            return json.dumps({'running': True, 'mounts': [{'Source': source, 'Destination': '/workspace'}]})
        if command[:2] == ['docker', 'exec']:
            args = command[command.index('setsid') + 7:]
            if args[:2] == ['bash', '-c']:
                return '/usr/local/cargo/bin/cargo\n/usr/local/bin/pnpm\n/usr/local/bin/node\n/usr/bin/python3'
            if args == ['uname', '-m']:
                return self.machine
            if args == ['bash', 'scripts/build-platforms.sh', '--check-linux-cli']:
                if self.missing_cli_sdk:
                    raise release.WorkflowError('Missing Linux CLI SDK')
                return 'ready'
            if args[:2] == ['python3', 'scripts/version.py']:
                return super().run([sys.executable, *args[1:]])
            if args == ['bash', './test.sh', 'required']:
                if self.fail_test:
                    raise release.WorkflowError('fixture test failure', 23)
                return 'fixture test command completed'
            if args[:1] == ['env']:
                clean = ['env', '-u', 'ACHBIT_DEV_PREINSTALL', '-u', 'ACHBIT_PREINSTALL_ALLOW_LOOPBACK']
                for key in (*release.native_plugins.KEY_NAMES, 'ACHBIT_PREINSTALL_DIR', 'ACHBIT_PREINSTALL_SHA256'):
                    if key not in os.environ:
                        clean += ['-u', key]
                if args[:len(clean)] != clean:
                    raise AssertionError(f'Unexpected build environment: {args}')
                args = args[len(clean):]
            if args[:2] == ['bash', './build.sh']:
                self.build_calls = getattr(self, 'build_calls', []) + [args]
                if any(a.startswith('package-') for a in args):
                    if 'package-linux-cli' in args:
                        for arch in ('x64', 'arm64'):
                            self.minimal(arch)
                    suffix = 'arm64' if self.machine == 'aarch64' else 'x64'
                    current = version.project_version(self.root)
                    if 'package-linux' in args:
                        self.archive(f'Achbit-{current}-linux-{suffix}.tar.gz', 'linux-' + suffix)
                        write(self.output, f'bin/Achbit-{current}-linux-{suffix}.AppImage', 'compiler fixture asset')
                return 'fixture compiler completed'
            raise AssertionError(f'Unexpected container command: {args}')
        if command[:3] == ['python3', 'scripts/package-updates.py', 'sign']:
            for artifact in command[3:]:
                Path(artifact + '.sig').write_text('fixture signature\n')
            return 'fixture signer completed'
        if command[0] == 'gh':
            return self.github(command[1:])
        return super().run(command, env=env, pid_file=pid_file)

    def github(self, args):
        if '--repo' in args:
            args = args[:args.index('--repo')]
        if args[:2] == ['repo', 'view']:
            return json.dumps({'nameWithOwner': 'fixture/achbit', 'url': 'https://github.com/fixture/achbit'})
        if args == ['api', 'repos/fixture/achbit']:
            return json.dumps({'allow_merge_commit': True, 'delete_branch_on_merge': False})
        if args == ['api', 'repos/fixture/achbit/releases/latest']:
            return json.dumps({'tag_name': self.published['tagName']})
        if args[:2] == ['pr', 'list']:
            return '[]' if self.pr is None else '[{"number": 1}]'
        if args[:2] == ['pr', 'create']:
            self.pr = {'number': 1, 'url': 'https://github.com/fixture/achbit/pull/1',
                       'title': args[args.index('--title') + 1],
                       'body': Path(args[args.index('--body-file') + 1]).read_text(),
                       'baseRefName': self.data['base'], 'headRefName': self.data['branch'],
                       'headRefOid': git(self.remote, 'rev-parse', self.data['branch']),
                       'state': 'OPEN', 'isCrossRepository': False, 'statusCheckRollup': []}
            return self.pr['url']
        if args[:2] == ['pr', 'edit']:
            self.pr.update(title=args[args.index('--title') + 1],
                           body=Path(args[args.index('--body-file') + 1]).read_text())
            return self.pr['url']
        if args[:2] == ['pr', 'view']:
            return json.dumps(self.pr)
        if args[:2] == ['pr', 'merge']:
            head = git(self.remote, 'rev-parse', self.data['branch'])
            if head != args[args.index('--match-head-commit') + 1]:
                raise AssertionError('head mismatch')
            tree = git(self.remote, 'rev-parse', head + '^{tree}')
            if self.base_changed:
                tree = git(self.remote, 'rev-parse', 'main^{tree}')
            commit = git(self.remote, 'commit-tree', tree, '-p', 'main', '-p', head,
                         '-m', args[args.index('--subject') + 1])
            git(self.remote, 'update-ref', 'refs/heads/main', commit)
            self.pr.update(state='MERGED', mergeCommit={'oid': commit})
            return ''
        if args[:2] == ['release', 'list']:
            return '[]'
        if args[:2] == ['release', 'create']:
            self.published = {'tagName': args[2], 'name': args[args.index('--title') + 1],
                              'body': Path(args[args.index('--notes-file') + 1]).read_text(),
                              'isDraft': True, 'isPrerelease': '--prerelease' in args,
                              'assets': [], 'url': 'https://github.com/fixture/achbit/releases/tag/' + args[2]}
            return self.published['url']
        if args[:2] == ['release', 'upload']:
            self.uploaded = {Path(p).name: Path(p).read_bytes() for p in args[3:]}
            self.published['assets'] = [{'name': name, 'size': len(data)} for name, data in self.uploaded.items()]
            if self.bad_assets:
                self.published['assets'].pop()
            return ''
        if args[:2] == ['release', 'view']:
            return json.dumps(self.published)
        if args[:2] == ['release', 'edit']:
            self.published['isDraft'] = False
            return ''
        if args[:2] == ['release', 'download']:
            directory = Path(args[args.index('--dir') + 1])
            directory.mkdir()
            (directory / 'latest.json').write_bytes(self.uploaded['latest.json'])
            return ''
        raise AssertionError(f'Unexpected GitHub command: {args}')


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix='achbit-release-')
        self.addCleanup(scratch.cleanup)
        self.directory = Path(scratch.name)
        self.root = self.directory / 'source'
        self.root.mkdir()
        self.remote = self.directory / 'origin.git'
        self.remote.mkdir()
        git(self.remote, 'init', '--bare', '--initial-branch=main')
        git(self.root, 'init', '--initial-branch=main')
        for repo in (self.root, self.remote):
            git(repo, 'config', 'user.email', 'fixture@example.invalid')
            git(repo, 'config', 'user.name', 'Release Fixture')
            git(repo, 'config', 'commit.gpgsign', 'false')
            git(repo, 'config', 'core.hooksPath', str(self.directory / 'no-hooks'))
            git(repo, 'config', 'core.untrackedCache', 'false')
        write(self.root, '.gitignore', '.task-artifacts/\n.build-cache/\nCargo.lock\n**/target/\n**/__pycache__/\n')
        write(self.root, 'Cargo.toml', '[workspace]\nmembers = []\n\n[workspace.package]\nversion = "0.1.0"\n')
        write(self.root, version.GUI_MANIFEST, '[workspace]\n\n[package]\nname = "achbit-gui-tauri-shell"\nversion = "0.1.0"\nedition = "2021"\n')
        write(self.root, version.GUI_MANIFEST.parent / 'src/lib.rs', '')
        for name in version.JSON_FILES:
            write(self.root, name, '{"version": "0.1.0"}\n')
        write(self.root, 'CITATION.cff', 'cff-version: 1.2.0\nversion: 0.1.0\n')
        subprocess.run(['cargo', 'generate-lockfile', '--offline', '--manifest-path', str(self.root / version.GUI_MANIFEST)], check=True, capture_output=True)
        for name in ('release.sh', 'release.py', 'version.py', 'package-updates.py', 'native_plugins.py'):
            write(self.root, 'scripts/' + name, (ROOT / 'scripts' / name).read_text())
        write(self.root, 'first.txt', 'old first\n')
        write(self.root, 'second.txt', 'old second\n')
        git(self.root, 'add', '.')
        git(self.root, 'commit', '-m', 'fixture initial')
        git(self.root, 'remote', 'add', 'origin', str(self.remote))
        git(self.root, 'push', 'origin', 'main')
        git(self.root, 'switch', '-c', 'test/automation')
        write(self.root, 'first.txt', 'new first\n')
        write(self.root, 'second.txt', 'new second\n')
        self.initial = git(self.root, 'rev-parse', 'HEAD')
        self.data = {'mode': 'local', 'branch': 'test/automation', 'commits': [
            {'message': 'feat: first change', 'paths': ['first.txt']},
            {'message': 'docs: second change', 'paths': ['second.txt']} ]}
        self.output = self.root / '.task-artifacts/run'
        self.environment = {k: v for k, v in os.environ.items() if k not in ('ACHBIT_BUILD_VERSION', 'ACHBIT_BUILD_KIND')}
        self.env_patch = patch.dict(os.environ, self.environment, clear=True)
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)

    def workflow(self, mode='local'):
        self.data['mode'] = mode
        if mode != 'local':
            self.data.update(base='main', pr={
                'title': 'Preserve the original CLI diagnostic',
                'body': '### Problem and impact\nCLI users lose the diagnostic “未完成”.\n\n'
                        '### Reproduction or change\nPreserve the original message.\n\n'
                        '### Verification and results\nThe CLI fixture returned “未完成”.',
            })
        if mode == 'release':
            self.data.update(version='0.1.1', version_message='chore: version 0.1.1',
                             release={'title': 'Release 0.1.1', 'platforms': ['linux'],
                                      'notes': '## English\n\nThe guide explains how to update.\n\n'
                                               '## 简体中文\n\n指南说明了如何更新。'})
        path = write(self.root, '.task-artifacts/input.json', json.dumps(self.data, ensure_ascii=False))
        data = release.load_input(path)
        return Boundaries(self.root, data, self.output, remote=self.remote)

    def receipt(self):
        return json.loads((self.output / 'receipt.json').read_text())

    def test_public_entrypoint_without_confirm_is_read_only(self):
        self.workflow()
        before = git(self.root, 'status', '--porcelain')
        result = subprocess.run(['bash', 'scripts/release.sh', '--input', '.task-artifacts/input.json'],
                                cwd=self.root, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(json.loads(result.stdout)['execute'])
        self.assertEqual(git(self.root, 'status', '--porcelain'), before)
        self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)
        self.assertFalse(self.output.exists())

    def test_submission_rejects_incomplete_pr_bodies_before_any_action(self):
        self.workflow('release')
        path = self.root / '.task-artifacts/input.json'
        template = (ROOT / '.github/pull_request_template.md').read_text()
        valid = self.data['pr']['body']
        comment_only = valid.rsplit('\n', 1)[0] + '\n<!-- add the checks here -->'
        fenced_heading = valid.replace('### Verification and results', '```md\n### Verification and results') + '\n```'
        decision_only = (valid.partition('### Verification and results')[0] + '## Verification and results\n'
                         '### Maintainer decision (if needed)\nPlease confirm the scope.')
        for mode, body, missing in (
            ('pr', template, 'Problem and impact'),
            ('pr', comment_only, 'Verification and results'),
            ('merge', valid.replace('### Reproduction or change', '### Other'), 'Reproduction or change'),
            ('release', fenced_heading, 'Verification and results'),
            ('pr', decision_only, 'Verification and results'),
        ):
            with self.subTest(mode=mode, missing=missing):
                manifest = dict(self.data, mode=mode, pr={**self.data['pr'], 'body': body})
                if mode != 'release':
                    manifest.pop('release')
                path.write_text(json.dumps(manifest))
                result = subprocess.run(['bash', 'scripts/release.sh', '--input', str(path),
                                         '--output', str(self.output), '--confirm'],
                                        cwd=self.root, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('pr.body needs a heading with body text: ### ' + missing, result.stderr)
                self.assertEqual(result.stdout, '')
                self.assertFalse(self.output.exists())
                self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)
                self.assertEqual(git(self.remote, 'rev-parse', '--branches'), self.initial)

    def test_pr_accepts_nested_evidence_and_explicit_verification_gaps(self):
        self.workflow('pr')
        path = self.root / '.task-artifacts/input.json'
        for evidence in ('#### Linux CLI\n```console\n$ achbit --version\n0.7.93\n```',
                         'Windows was unavailable. Its installer still needs verification.'):
            with self.subTest(evidence=evidence):
                body = ('## Problem and impact\n#123\n\n## Reproduction or change\n'
                        'Preserve the diagnostic.\n\n## Verification and results\n' + evidence)
                self.data['pr']['body'] = body
                path.write_text(json.dumps(self.data, ensure_ascii=False))
                self.assertEqual(release.load_input(path)['pr']['body'], body)

    def test_release_requires_visible_notes_in_both_languages_before_planning(self):
        self.workflow('release')
        path = self.root / '.task-artifacts/input.json'
        before = git(self.root, 'status', '--porcelain')
        for notes, missing in (
            ('## English\nChanges for users.', '## 简体中文'),
            ('## 简体中文\n更新说明。', '## English'),
            ('## English\n\n## 简体中文\n更新说明。', '## English'),
            ('## English\nChanges.\n## 简体中文\n<!-- 待填写 -->\n### 下载\n', '## 简体中文'),
            ('## English\nExample:\n```md\n## 简体中文\n示例。\n```', '## 简体中文'),
        ):
            with self.subTest(notes=notes):
                self.data['release']['notes'] = notes
                path.write_text(json.dumps(self.data, ensure_ascii=False))
                result = subprocess.run(['bash', 'scripts/release.sh', '--input', str(path)],
                                        cwd=self.root, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('release.notes needs a heading with body text: ' + missing, result.stderr)
                self.assertFalse(self.output.exists())
        self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)
        self.assertEqual(git(self.root, 'status', '--porcelain'), before)

        notes = '## 简体中文\r\n\r\n### 下载\r\n使用安装包。\r\n\r\n## English\r\n\r\nUse the installer.\r\n'
        self.data['release']['notes'] = notes
        path.write_text(json.dumps(self.data, ensure_ascii=False))
        self.assertEqual(release.load_input(path)['release']['notes'], notes)

    def test_local_groups_real_commits_and_uses_required_then_code_build(self):
        flow = self.workflow()
        flow.execute()
        self.assertEqual(git(self.root, 'status', '--porcelain'), '')
        self.assertEqual(git(self.root, 'log', '-2', '--format=%s'), 'docs: second change\nfeat: first change')
        self.assertEqual(git(self.root, 'diff-tree', '--no-commit-id', '--name-only', '-r', 'HEAD'), 'second.txt')
        self.assertEqual(self.receipt()['status'], 'completed')
        self.assertEqual([s['name'] for s in self.receipt()['stages']], ['preflight', 'commit-1', 'commit-2', 'version', 'test', 'compile'])
        self.assertEqual(flow.build_calls, [['bash', './build.sh', '--stage', 'code']])
        self.assertFalse(any(call[0] == 'gh' or call[:2] == ['git', 'push'] for call in flow.calls))
        self.assertFalse((self.root / '.build-cache/release.lock').exists())
        self.assertTrue(all(b'\0' not in path.read_bytes() for path in self.output.glob('*.log')))

    def test_rename_group_verifies_both_paths_even_with_git_rename_detection(self):
        git(self.root, 'config', 'diff.renames', 'true')
        git(self.root, 'restore', 'first.txt')
        (self.root / 'first.txt').rename(self.root / 'renamed.txt')
        self.data['commits'][0]['paths'] = ['first.txt', 'renamed.txt']
        flow = self.workflow()
        flow.execute()
        first, second = self.receipt()['commits']
        self.assertEqual(git(self.root, 'diff', '--no-renames', '--name-status', self.initial, first['sha']),
                         'D\tfirst.txt\nA\trenamed.txt')
        self.assertEqual(git(self.root, 'rev-parse', first['sha'] + ':renamed.txt'),
                         git(self.root, 'rev-parse', self.initial + ':first.txt'))
        self.assertEqual(git(self.root, 'diff', '--name-only', first['sha'], second['sha']), 'second.txt')

    def test_windows_packaging_inherits_explicit_timestamp_without_logging_url(self):
        flow = self.workflow()
        flow.container, flow.workdir = 'fixture-dev', '/workspace'
        git(self.root, 'commit', '-am', 'fixture source')
        for service in ('https://timestamp.example.invalid/fixture', ''):
            with self.subTest(service=service), patch.dict(os.environ, ACHBIT_WINDOWS_TIMESTAMP_URL=service):
                flow.build(['package-windows'])
                command = next(call for call in reversed(flow.calls) if call[:2] == ['docker', 'exec'])
                forwarded = [command[i + 1] for i, arg in enumerate(command[:-1]) if arg == '-e']
                self.assertIn('ACHBIT_WINDOWS_TIMESTAMP_URL', forwarded)
                if service:
                    self.assertNotIn(service, ' '.join(command))

    def test_failure_retains_commits_exit_status_and_stops_before_compile_push(self):
        flow = self.workflow('pr')
        flow.fail_test = True
        with self.assertRaises(release.WorkflowError) as error:
            flow.execute()
        self.assertEqual(error.exception.code, 23)
        self.assertEqual(self.receipt()['status'], 'failed')
        self.assertEqual(self.receipt()['stages'][-1]['name'], 'test')
        self.assertEqual(self.receipt()['stages'][-1]['exit_code'], 23)
        self.assertEqual(len(self.receipt()['commits']), 2)
        self.assertFalse(any(call[:2] == ['git', 'push'] for call in flow.calls))
        self.assertFalse(hasattr(flow, 'build_calls'))
        with self.assertRaisesRegex(release.WorkflowError, 'Output already exists'):
            flow.execute()

    def test_input_unlisted_changes_and_staged_content_are_not_committed(self):
        flow = self.workflow()
        write(self.root, 'unrelated.txt', 'unrelated\n')
        with self.assertRaisesRegex(release.WorkflowError, 'unlisted='):
            flow.check_source()
        (self.root / 'unrelated.txt').unlink()
        git(self.root, 'add', 'first.txt')
        with self.assertRaisesRegex(release.WorkflowError, 'Existing staged'):
            flow.check_source()
        self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)
        self.assertEqual(git(self.root, 'diff', '--cached', '--name-only'), 'first.txt')

    def test_mismatched_container_rejected_before_commits(self):
        flow = self.workflow()
        flow.wrong_mount = True
        with self.assertRaisesRegex(release.WorkflowError, 'another worktree'):
            flow.execute()
        self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)

    def test_invalid_manifest_and_unknown_fields_rejected(self):
        path = write(self.root, '.task-artifacts/bad.json', json.dumps({**self.data, 'skip_tests': True}))
        with self.assertRaisesRegex(release.WorkflowError, 'unknown fields'):
            release.load_input(path)
        self.data['commits'][1]['paths'] = ['first.txt']
        path.write_text(json.dumps(self.data))
        with self.assertRaisesRegex(release.WorkflowError, 'multiple groups'):
            release.load_input(path)
        self.data['commits'][1]['paths'] = ['.']
        path.write_text(json.dumps(self.data))
        with self.assertRaisesRegex(release.WorkflowError, 'source file'):
            release.load_input(path)

    def test_pr_scope_pushes_to_bare_remote_but_does_not_merge(self):
        flow = self.workflow('pr')
        flow.execute()
        self.assertEqual(git(self.remote, 'rev-parse', 'test/automation'), git(self.root, 'rev-parse', 'HEAD'))
        self.assertEqual(git(self.remote, 'rev-parse', 'main'), self.initial)
        self.assertEqual(flow.pr['body'], self.data['pr']['body'])
        self.assertEqual(self.receipt()['pr']['state'], 'OPEN')
        self.assertFalse(any(call[:3] == ['gh', 'pr', 'merge'] for call in flow.calls))

    def existing_pr(self, mode):
        first = self.workflow('pr')
        first.execute()
        self.data['commits'] = []
        self.output = self.output.with_name('subsequent-run')
        followup = self.workflow(mode)
        followup.pr = first.pr.copy()
        return followup

    def test_matching_existing_pr_is_reused_without_edit(self):
        flow = self.existing_pr('merge')
        flow.execute()
        self.assertEqual(flow.pr['state'], 'MERGED')
        self.assertFalse(any(cmd[:3] in (['gh', 'pr', 'edit'], ['gh', 'pr', 'create']) for cmd in flow.calls))

    def test_stale_manifest_preserves_maintainer_title_evidence_and_media(self):
        flow = self.existing_pr('merge')
        flow.pr['title'] = 'Clarify the CLI verification scope'
        flow.pr['body'] += '\n\nWindows was cross-compiled only.\n![Screen](https://example.invalid/screen.png)\n'
        before = flow.pr.copy()
        with self.assertRaisesRegex(release.WorkflowError, 'PR-text.diff'):
            flow.execute()
        self.assertEqual(flow.pr, before)
        self.assertEqual(git(self.remote, 'rev-parse', 'main'), self.initial)
        self.assertFalse(any(cmd[:3] in (['gh', 'pr', 'edit'], ['gh', 'pr', 'merge']) for cmd in flow.calls))
        diff = (self.output / 'PR-text.diff').read_text()
        for value in ('live/title', 'manifest/title', '-Windows was cross-compiled only.', '-![Screen]'):
            self.assertIn(value, diff)

    def test_title_change_between_verification_and_merge_stops_before_merge(self):
        flow = self.existing_pr('merge')
        github = flow.github
        reads = []
        def change_during_review(args):
            if args[:2] == ['pr', 'view']:
                reads.append(args)
                if len(reads) == 2:
                    flow.pr['title'] = 'Maintainer requested another review'
            return github(args)
        with patch.object(flow, 'github', side_effect=change_during_review), self.assertRaisesRegex(release.WorkflowError, 'PR-text.diff'):
            flow.execute()
        self.assertEqual(flow.pr['title'], 'Maintainer requested another review')
        self.assertEqual(flow.pr['state'], 'OPEN')
        self.assertFalse(any(cmd[:3] == ['gh', 'pr', 'merge'] for cmd in flow.calls))

    def test_existing_pr_from_another_repository_is_not_reused(self):
        flow = self.existing_pr('merge')
        flow.pr['isCrossRepository'] = True
        with self.assertRaisesRegex(release.WorkflowError, 'source/target/state'):
            flow.execute()
        self.assertFalse(any(cmd[:3] in (['gh', 'pr', 'merge'], ['gh', 'pr', 'edit']) for cmd in flow.calls))

    def test_core_cli_and_desktop_have_separate_builds_and_only_inherit_public_keys(self):
        flow = self.workflow('release')
        settings = dict(ACHBIT_BUNDLED_PLUGINS='none', ACHBIT_BUNDLED_DOCUMENTS='0',
                        ACHBIT_MARKET_PUBLIC_KEY=base64.b64encode(b'm' * 32).decode(),
                        ACHBIT_NATIVE_PUBLIC_KEY=base64.b64encode(b'p' * 32).decode(),
                        ACHBIT_PILOT_MARKET_URL='private-address', ACHBIT_NATIVE_PRIVATE_KEY='private-key')
        with patch.dict(os.environ, settings):
            flow.execute()
        builds = [cmd for cmd in flow.calls if './build.sh' in cmd]
        self.assertEqual(len(builds), 3)
        for command in builds:
            self.assertIn('ACHBIT_MARKET_PUBLIC_KEY', command)
            self.assertIn('ACHBIT_NATIVE_PUBLIC_KEY', command)
            self.assertNotIn('ACHBIT_NATIVE_PRIVATE_KEY', command)
            self.assertNotIn('ACHBIT_PILOT_MARKET_URL', command)
            self.assertNotIn(settings['ACHBIT_NATIVE_PUBLIC_KEY'], ' '.join(command))
            self.assertIn('env -u ACHBIT_DEV_PREINSTALL -u ACHBIT_PREINSTALL_ALLOW_LOOPBACK -u ACHBIT_PDF_PUBLIC_KEY -u ACHBIT_PREINSTALL_DIR -u ACHBIT_PREINSTALL_SHA256 bash ./build.sh', ' '.join(command))
        for stage in (builds[0], builds[2]):
            self.assertIn('ACHBIT_BUNDLED_DOCUMENTS', stage)
        for slug in ('PDF', 'ARXIV', 'DOCUMENTS', 'GITHUB'):
            flag = 'ACHBIT_BUNDLED_' + slug
            self.assertIn(flag + '=1', builds[1])
            self.assertNotIn(flag, builds[1])
            self.assertNotIn(flag + '=0', builds[1])
        self.assertIn('ACHBIT_BUNDLED_PLUGINS=', builds[1])
        self.assertIn('package-linux', builds[1])
        self.assertNotIn('package-linux-cli', builds[1])
        self.assertIn('ACHBIT_BUNDLED_PLUGINS', builds[2])
        self.assertIn('package-linux-cli', builds[2])
        self.assertEqual(flow.receipt['pluginBuild']['bundledNativePlugins'], [])
        self.assertEqual(flow.receipt['pluginBuild']['pluginKeyFingerprints']['publisher'],
                         hashlib.sha256(b'p' * 32).hexdigest())
        receipt = self.receipt()
        self.assertEqual(receipt['pluginBuild']['scope'], 'input')
        packages = receipt['packagePlugins']
        self.assertEqual(len(packages), 3)
        desktop = packages['Achbit-0.1.1-linux-x64.tar.gz']
        self.assertCountEqual(desktop['bundledNativePlugins'], [
            'plugin://pdf@first-party', 'plugin://arxiv@first-party',
            'plugin://documents@builtin', 'plugin://github@first-party'])
        self.assertTrue(desktop['bundledSkills'])
        self.assertEqual(desktop['preinstallSha256'], 'a' * 64)
        self.assertEqual(desktop['pluginKeyFingerprints'], receipt['pluginBuild']['pluginKeyFingerprints'])
        self.assertNotIn('never copied to receipt', json.dumps(receipt))
        for arch in ('x64', 'arm64'):
            cli = packages[f'Achbit-CLI-0.1.1-linux-{arch}-minimal.tar.xz']
            self.assertEqual(cli['platform'], 'linux-' + arch)
            self.assertEqual(cli['bundledNativePlugins'], [])
            self.assertFalse(cli['bundledSkills'])
            self.assertNotIn('preinstallSha256', cli)

    def test_windows_receipt_reads_the_package_and_rejects_foreign_build_info(self):
        flow = self.workflow('release')
        flow.data['release']['platforms'] = ['windows']
        flow.receipt['version'] = '0.1.1'
        flow.receipt['pluginBuild'] = {'pluginKeyFingerprints': {}}
        installer = write(self.output, 'bin/Achbit-0.1.1-win64-setup.exe', 'fixture')
        archive = installer.with_name('Achbit-0.1.1-win64.zip')
        info = dict(platform='win64', version='0.1.1', bundledNativePlugins=[],
                    bundledSkills=True, pluginKeyFingerprints={})
        for incorrect in (None, dict(info, platform='linux-x64'), dict(info, version='0.1.0'),
                          dict(info, pluginKeyFingerprints={'publisher': 'a' * 64})):
            with zipfile.ZipFile(archive, 'w') as output:
                if incorrect:
                    output.writestr('win64/BUILDINFO.json', json.dumps(incorrect))
            with self.assertRaisesRegex(release.WorkflowError, 'BUILDINFO'):
                flow.artifact_paths()
        with zipfile.ZipFile(archive, 'w') as output:
            output.writestr('win64/BUILDINFO.json', json.dumps(info))
        flow.artifact_paths()
        self.assertEqual(flow.receipt['packagePlugins'][archive.name]['platform'], 'win64')

    def test_macos_metadata_comes_from_the_application_resources(self):
        flow = self.workflow('release')
        flow.receipt.update(version='0.1.1', pluginBuild={'pluginKeyFingerprints': {}})
        archive = self.output / 'macos-arm64.tar.gz'
        info = dict(platform='macos-arm64', version='0.1.1', bundledNativePlugins=[],
                    bundledSkills=True, pluginKeyFingerprints={})
        metadata = write(self.output, 'BUILDINFO.json', json.dumps(info))
        with tarfile.open(archive, 'w:gz') as output:
            output.add(metadata, arcname='macos-arm64/Achbit.app/Contents/Resources/BUILDINFO.json')
        flow.record_package_plugins(archive, 'macos-arm64')
        self.assertEqual(flow.receipt['packagePlugins'][archive.name]['platform'], 'macos-arm64')

    def test_locked_preinstall_cannot_disappear_or_change_in_the_desktop_archive(self):
        flow = self.workflow('release')
        flow.receipt.update(version='0.1.1', pluginBuild={'pluginKeyFingerprints': {}},
                            desktopPreinstallSha256='a' * 64)
        archive = self.output / 'linux-arm64.tar.gz'
        info = dict(platform='linux-arm64', version='0.1.1', bundledNativePlugins=[],
                    bundledSkills=True, pluginKeyFingerprints={})
        for invalid in (dict(info, bundledNativePlugins=['plugin://pdf@first-party'],
                             preinstallSha256='b' * 64), info):
            metadata = write(self.output, 'BUILDINFO.json', json.dumps(invalid))
            with tarfile.open(archive, 'w:gz') as output:
                output.add(metadata, arcname='linux-arm64/BUILDINFO.json')
            with self.assertRaisesRegex(release.WorkflowError, 'BUILDINFO'):
                flow.record_package_plugins(archive, 'linux-arm64')
        self.assertNotIn('packagePlugins', flow.receipt)

    def test_minimal_cli_cannot_inherit_desktop_skills(self):
        flow = self.workflow('release')
        flow.receipt.update(version='0.1.1', pluginBuild={'pluginKeyFingerprints': {}})
        archive = self.output / 'linux-x64-minimal.tar.xz'
        info = dict(platform='linux-x64', version='0.1.1', bundledNativePlugins=[],
                    bundledSkills=True, pluginKeyFingerprints={})
        metadata = write(self.output, 'BUILDINFO.json', json.dumps(info))
        with tarfile.open(archive, 'w:xz') as output:
            output.add(metadata, arcname='linux-x64-minimal/BUILDINFO.json')
        with self.assertRaisesRegex(release.WorkflowError, 'minimal CLI'):
            flow.record_package_plugins(archive, 'linux-x64', minimal=True)

    def test_release_preflights_desktop_before_git_or_publication(self):
        flow = self.workflow('release')
        flow.machine = 'aarch64'
        flow.verify_desktop_inputs = release.Workflow.verify_desktop_inputs.__get__(flow)
        with patch.dict(os.environ, PATH=os.environ['PATH'], clear=True):
            with self.assertRaisesRegex(release.WorkflowError, 'both plugin public keys'):
                flow.preflight()
            os.environ['ACHBIT_MARKET_PUBLIC_KEY'] = base64.b64encode(b'm' * 32).decode()
            os.environ['ACHBIT_NATIVE_PUBLIC_KEY'] = base64.b64encode(b'p' * 32).decode()
            with self.assertRaisesRegex(release.WorkflowError, 'locked desktop export'):
                flow.preflight()
            os.environ['ACHBIT_PREINSTALL_DIR'] = str(self.root)
            with patch.object(flow, 'container_run', return_value='1' * 64) as runner:
                flow.verify_desktop_inputs()
                self.assertEqual(flow.receipt['desktopPreinstallSha256'], '1' * 64)
                self.assertIn('--digest', runner.call_args.args)
                os.environ['ACHBIT_PREINSTALL_SHA256'] = '2' * 64
                with self.assertRaisesRegex(release.WorkflowError, 'approved snapshot'):
                    flow.verify_desktop_inputs()
            flow.machine = 'x86_64'
            with self.assertRaisesRegex(release.WorkflowError, 'linux-arm64'):
                flow.preflight()
        self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)
        self.assertFalse(any(cmd[:2] in (['gh','pr'], ['git','commit']) for cmd in flow.calls))

    def test_bad_plugin_pins_rejected_at_preflight(self):
        market = base64.b64encode(b'm' * 32).decode()
        flow = self.workflow('release')
        for settings in [dict(ACHBIT_BUNDLED_PLUGINS='none'),
                         dict(ACHBIT_MARKET_PUBLIC_KEY=market),
                         dict(ACHBIT_MARKET_PUBLIC_KEY=market, ACHBIT_PDF_PUBLIC_KEY=market),
                         dict(ACHBIT_MARKET_PUBLIC_KEY=market, ACHBIT_NATIVE_PUBLIC_KEY='bad')]:
            with self.subTest(settings=list(settings)), patch.dict(os.environ, settings):
                with self.assertRaisesRegex(release.WorkflowError, 'public keys|Invalid native plugin build'):
                    flow.preflight()
        self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)
        self.assertFalse(any(command[:2] == ['docker', 'exec'] for command in flow.calls))

    def test_every_public_omission_requires_two_distinct_valid_pins_before_build(self):
        flow = self.workflow('release')
        flags = ['ACHBIT_BUNDLED_' + slug for slug in ('PDF', 'ARXIV', 'DOCUMENTS', 'GITHUB')]
        market = base64.b64encode(b'm' * 32).decode()
        for omitted in [{flag: '0'} for flag in flags] + [dict.fromkeys(flags, '0')]:
            for pins in [{}, dict(ACHBIT_MARKET_PUBLIC_KEY=market),
                         dict(ACHBIT_MARKET_PUBLIC_KEY=market, ACHBIT_NATIVE_PUBLIC_KEY=market),
                         dict(ACHBIT_MARKET_PUBLIC_KEY=market, ACHBIT_NATIVE_PUBLIC_KEY='bad')]:
                with self.subTest(omitted=list(omitted), pins=list(pins)), patch.dict(os.environ, omitted, **pins):
                    with self.assertRaisesRegex(release.WorkflowError, 'public keys|Invalid native plugin build'):
                        flow.preflight()
        self.assertFalse(any(command[:2] == ['docker', 'exec'] for command in flow.calls))
        self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)

    def test_partial_public_release_accepts_legacy_publisher_pin(self):
        flow = self.workflow('release')
        with patch.dict(os.environ, ACHBIT_BUNDLED_GITHUB='0',
                        ACHBIT_MARKET_PUBLIC_KEY=base64.b64encode(b'm' * 32).decode(),
                        ACHBIT_PDF_PUBLIC_KEY=base64.b64encode(b'p' * 32).decode()):
            flow.preflight()
        self.assertCountEqual(flow.receipt['pluginBuild']['bundledNativePlugins'], [
            'plugin://pdf@first-party', 'plugin://arxiv@first-party', 'plugin://documents@builtin'])
        self.assertEqual(flow.receipt['pluginBuild']['pluginKeyFingerprints']['publisher'],
                         hashlib.sha256(b'p' * 32).hexdigest())

    def test_never_release_development_or_loopback_preinstalls(self):
        flow = self.workflow('release')
        for flag in ('ACHBIT_DEV_PREINSTALL', 'ACHBIT_PREINSTALL_ALLOW_LOOPBACK'):
            with self.subTest(flag=flag), patch.dict(os.environ, {flag: '1'}):
                with self.assertRaisesRegex(release.WorkflowError, 'Development and loopback'):
                    flow.preflight()
        self.assertFalse(any(command[:2] == ['docker', 'exec'] for command in flow.calls))

    def test_invalid_switches_rejected_even_when_core_profile_would_mask_them(self):
        flow = self.workflow()
        for key, value in [('PDF', ''), ('ARXIV', 'true'), ('DOCUMENTS', 'off'), ('GITHUB', '2')]:
            flag = 'ACHBIT_BUNDLED_' + key
            for extra in [{}, {'ACHBIT_BUNDLED_PLUGINS': 'none'}]:
                with self.subTest(flag=flag, extra=extra), patch.dict(os.environ, {flag: value, **extra}):
                    with self.assertRaisesRegex(release.WorkflowError, flag):
                        flow.preflight()
        self.assertFalse(any(command[:2] == ['docker', 'exec'] for command in flow.calls))

    def test_local_structure_build_allows_no_pins(self):
        flow = self.workflow()
        with patch.dict(os.environ, ACHBIT_BUNDLED_PLUGINS='none'):
            flow.preflight()
        self.assertEqual(flow.receipt['pluginBuild']['bundledNativePlugins'], [])
        self.assertEqual(flow.receipt['pluginBuild']['pluginKeyFingerprints'], {})

    def test_host_and_packager_require_lowercase_ascii_slugs(self):
        contract = self.directory / 'contract.json'
        for slug in ('pdf2', 'Test', 'PDF', 'pdf-reader', '', 'résumé'):
            contract.write_text(json.dumps([dict(slug=slug, id='achbit-' + slug)]))
            with self.subTest(slug=slug), patch.object(release.native_plugins, 'CONTRACT', contract):
                with self.assertRaisesRegex(ValueError, 'plugin identity'):
                    release.native_plugins.contracts()

    def test_release_uses_merged_source_real_version_and_complete_draft(self):
        flow = self.workflow('release')
        flow.execute()
        receipt = self.receipt()
        head = git(self.root, 'rev-parse', 'HEAD')
        self.assertEqual(git(self.remote, 'rev-parse', 'main'), head)
        self.assertEqual(git(self.remote, 'rev-parse', 'test/automation'), head)
        self.assertEqual(git(self.remote, 'rev-parse', 'refs/tags/0.1.1'), head)
        self.assertEqual(version.check(self.root), '0.1.1')
        self.assertEqual(len(receipt['commits']), 3)
        self.assertEqual(receipt['release_head'], head)
        self.assertEqual(receipt['status'], 'completed')
        self.assertFalse(flow.published['isDraft'])
        self.assertEqual(flow.published['body'], self.data['release']['notes'])
        headless = {f'Achbit-CLI-0.1.1-linux-{arch}-minimal.tar.xz{suffix}'
                    for arch in ('x64', 'arm64') for suffix in ('', '.sha256')}
        desktop = {'latest.json', 'Achbit-0.1.1-linux-x64.tar.gz', 'Achbit-0.1.1-linux-x64.AppImage',
                   'Achbit-0.1.1-linux-x64.AppImage.sig'}
        self.assertEqual(set(flow.uploaded), desktop | headless)
        targets = json.loads(flow.uploaded['latest.json'])['platforms']
        self.assertEqual(set(targets), {'linux-x86_64'})
        self.assertTrue(targets['linux-x86_64']['url'].endswith('/Achbit-0.1.1-linux-x64.AppImage'))
        self.assertEqual(json.loads(flow.uploaded['latest.json'])['version'], '0.1.1')
        package_call = next(call for call in flow.calls if 'package-linux' in call)
        self.assertIn('ACHBIT_BUILD_COMMIT=' + head, package_call)

    def test_missing_cli_sdk_stops_release_before_committing(self):
        flow = self.workflow('release')
        flow.missing_cli_sdk = True
        before = git(self.root, 'status', '--porcelain')
        with self.assertRaisesRegex(release.WorkflowError, 'Missing Linux CLI SDK'):
            flow.execute()
        self.assertEqual(git(self.root, 'rev-parse', 'HEAD'), self.initial)
        self.assertEqual(git(self.root, 'status', '--porcelain'), before)
        self.assertFalse(any(call[0] == 'gh' for call in flow.calls))

    def test_arm_builder_publishes_both_cli_targets_and_only_the_arm_desktop_update(self):
        flow = self.workflow('release')
        flow.machine = 'aarch64'
        flow.execute()
        self.assertEqual(set(json.loads(flow.uploaded['latest.json'])['platforms']), {'linux-aarch64'})
        packages = self.receipt()['packagePlugins']
        self.assertTrue(packages['Achbit-0.1.1-linux-arm64.tar.gz']['bundledNativePlugins'])
        for arch in ('x64', 'arm64'):
            name = f'Achbit-CLI-0.1.1-linux-{arch}-minimal.tar.xz'
            self.assertEqual(packages[name]['bundledNativePlugins'], [])
            self.assertFalse(packages[name]['bundledSkills'])
            self.assertIn(name, flow.uploaded)
            self.assertIn(name + '.sha256', flow.uploaded)

    def test_mismatched_cli_digest_stops_before_tagging(self):
        flow = self.workflow('release')
        build = flow.minimal

        def corrupt(arch):
            build(arch)
            if arch == 'arm64':
                write(flow.output, 'bin/Achbit-CLI-0.1.1-linux-arm64-minimal.tar.xz', 'truncated')

        with patch.object(flow, 'minimal', side_effect=corrupt), self.assertRaisesRegex(release.WorkflowError, 'checksum'):
            flow.execute()
        self.assertEqual(git(self.remote, 'tag', '--list'), '')
        self.assertEqual(flow.uploaded, {})

    def test_changed_merge_tree_stops_before_package_or_tag(self):
        flow = self.workflow('release')
        flow.base_changed = True
        with self.assertRaisesRegex(release.WorkflowError, 'Merged tree differs'):
            flow.execute()
        self.assertEqual(git(self.remote, 'tag', '--list'), '')
        self.assertFalse(any('package-linux' in call for call in flow.calls))
        self.assertEqual(self.receipt()['merge']['state'], 'MERGED')

    def test_incomplete_upload_stays_draft_with_original_failure(self):
        flow = self.workflow('release')
        flow.bad_assets = True
        with self.assertRaisesRegex(release.WorkflowError, 'asset names/sizes differ'):
            flow.execute()
        self.assertTrue(flow.published['isDraft'])
        self.assertFalse(any(call[:3] == ['gh', 'release', 'edit'] for call in flow.calls))
        self.assertEqual(self.receipt()['stages'][-1]['name'], 'upload-draft')


class AppImageToolTests(unittest.TestCase):
    def test_interrupted_download_resumes_without_executing_unverified_bytes(self):
        with tempfile.TemporaryDirectory(prefix='achbit-tool-') as directory:
            root = Path(directory)
            write(root, 'bin/sleep', '#!/bin/sh\nexit 0\n').chmod(0o755)
            write(root, 'bin/curl', r'''#!/bin/bash
set -eu
[[ " $* " == *" --continue-at - "* ]] || exit 41
while [[ "$1" != --output ]]; do shift; done
partial=$2
if [[ ! -s "$partial" ]]; then
    printf '#!/bin/sh\ntouch executed\n' > "$partial"
elif [[ -f online ]]; then
    echo resumed >> "$partial"
    exit 0
fi
echo 'transfer timed out' >&2
exit 28
''').chmod(0o755)
            env = {**os.environ, 'CARGO_TARGET_DIR': str(root / 'target'),
                   'PATH': f'{root}/bin:{os.environ["PATH"]}'}

            def launch():
                return subprocess.run(['bash', ROOT / 'scripts/appimagetool.sh', '--version'],
                                      cwd=root, env=env, capture_output=True, text=True)

            failed = launch()
            self.assertEqual(failed.returncode, 28, failed.stderr)
            self.assertIn('transfer timed out', failed.stderr)
            partial, = (root / 'target').rglob('*.part')
            self.assertFalse(os.access(partial, os.X_OK))
            self.assertFalse(partial.with_suffix('').exists())

            (root / 'online').touch()
            corrupt = launch()
            self.assertIn('SHA-256 mismatch', corrupt.stderr)
            self.assertNotEqual(corrupt.returncode, 0)
            self.assertFalse(partial.exists())
            self.assertFalse(partial.with_suffix('').exists())
            self.assertFalse((root / 'executed').exists())


class AppImageRuntimeTests(unittest.TestCase):
    def test_linux_producer_passes_cached_runtime_to_appimagetool(self):
        with tempfile.TemporaryDirectory(prefix='achbit-appimage-') as directory:
            root = Path(directory)
            write(root, 'stage/program', 'program')
            write(root, 'shells/achbit-gui/src-tauri/icons/icon.png', 'icon')
            cached = write(root, '.build-cache/prior/runtime-aarch64', 'runtime')
            with patch.object(updates, 'ROOT', root), patch.object(updates.platform, 'machine', return_value='aarch64'), \
                    patch.dict(os.environ, {'ACHBIT_APPIMAGE_RUNTIME': ''}), patch.object(updates.subprocess, 'run') as run:
                updates.linux(root / 'stage', root / 'out/program.AppImage')
                args = run.call_args.args[0]
                self.assertEqual(args[:4], ['appimagetool', '--no-appstream', '--runtime-file', str(cached)])
                self.assertTrue(run.call_args.kwargs['check'])

    def test_host_signer_honors_configured_container_mount(self):
        with tempfile.TemporaryDirectory(prefix='achbit sign ') as directory:
            root = Path(directory).resolve()
            artifact = write(root, 'out/program.AppImage', 'artifact')
            container_id = 'a' * 64
            actual_is_file = Path.is_file
            actual_exists = Path.exists
            def exists(path):
                return False if str(path) == '/.dockerenv' else actual_exists(path)
            def is_file(path):
                return True if str(path).endswith('.sig') else actual_is_file(path)
            with patch.object(updates, 'ROOT', root), patch.object(Path, 'exists', exists), \
                    patch.object(Path, 'is_file', is_file), patch.object(updates.subprocess, 'check_output') as inspect, \
                    patch.object(updates.subprocess, 'run') as run, patch.dict(os.environ, {
                        'TAURI_SIGNING_PRIVATE_KEY': 'fixture-key', 'WORKDIR_IN_CTNR': '/source', 'CONTAINER_NAME': 'fixture-dev'}, clear=True):
                inspect.return_value = f'{container_id} {root}\n'
                run.return_value.returncode = 0
                updates.sign(artifact)
                args = run.call_args.args[0]
                self.assertEqual(inspect.call_args.args[0][-1], 'fixture-dev')
                self.assertIn('.Destination "/source"', inspect.call_args.args[0][-2])
                self.assertEqual(args[args.index('-w') + 1], '/source')
                self.assertEqual(args[args.index('-w') + 2], container_id)
                self.assertEqual(args[-1], '/source/out/program.AppImage')
                self.assertNotIn('fixture-key', args)

    def test_host_signer_rejects_missing_or_wrong_mount_from_checkout_root(self):
        root = Path.cwd()
        container_id = 'a' * 64
        with patch.object(updates, 'ROOT', root), patch.object(Path, 'exists', return_value=False), \
                patch.object(updates.subprocess, 'check_output') as inspect, patch.dict(os.environ, {}, clear=True), \
                patch.object(Path, 'read_text', side_effect=AssertionError('Signing key read before mount check')):
            for evidence in ('', f'{container_id} \n', f'{container_id} .\n', f'{container_id} /another-checkout\n', f' {root}\n'):
                with self.subTest(evidence=evidence), patch.object(updates.subprocess, 'run') as run:
                    inspect.return_value = evidence
                    with self.assertRaisesRegex(ValueError, 'worktree'):
                        updates.sign(root / 'fixture.AppImage')
                    run.assert_not_called()

    def test_explicit_runtime_then_arch_cache_then_existing_download_behavior(self):
        with tempfile.TemporaryDirectory(prefix='achbit-runtime-') as directory:
            root = Path(directory)
            cached = write(root, '.build-cache/prior/runtime-aarch64', 'cached runtime')
            explicit = write(root, 'chosen', 'explicit runtime')
            with patch.object(updates, 'ROOT', root), patch.object(updates.platform, 'machine', return_value='aarch64'):
                with patch.dict(os.environ, {'ACHBIT_APPIMAGE_RUNTIME': str(explicit)}):
                    self.assertEqual(updates.appimage_runtime(), explicit)
                with patch.dict(os.environ, {'ACHBIT_APPIMAGE_RUNTIME': ''}):
                    self.assertEqual(updates.appimage_runtime(), cached)
                    cached.unlink()
                    self.assertIsNone(updates.appimage_runtime())
                with patch.dict(os.environ, {'ACHBIT_APPIMAGE_RUNTIME': str(root / 'missing')}):
                    with self.assertRaises(FileNotFoundError):
                        updates.appimage_runtime()


if __name__ == '__main__':
    unittest.main()
