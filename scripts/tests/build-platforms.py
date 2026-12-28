#!/usr/bin/env python3
"""Current build entrypoint and publisher behavior with disposable compiler outputs."""
from contextlib import ExitStack
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest
import zipfile
from unittest.mock import Mock, patch
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts'))
import macos_signing
import preinstall
import windows_signing

spec = importlib.util.spec_from_file_location('package_runtime', ROOT / 'scripts/package-runtime.py')
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)
bridge_spec = importlib.util.spec_from_file_location('macos_bridge', ROOT / 'scripts/macos-build-bridge.py')
bridge = importlib.util.module_from_spec(bridge_spec)
bridge_spec.loader.exec_module(bridge)
installer_spec = importlib.util.spec_from_file_location('package_installers', ROOT / 'scripts/package-installers.py')
installers = importlib.util.module_from_spec(installer_spec)
installer_spec.loader.exec_module(installers)

# These commands stand in for native compilers/host availability only. The real
# build.sh owns target selection, shared preparation, error handling and cleanup.
STEP = r'''import json,sys
from pathlib import Path
root=Path(__file__).resolve().parents[1]
config=json.loads((root/'fixture.json').read_text())
args=sys.argv[1:]
mac=Path(__file__).name=='macos-build-bridge.py'
action=args[0]
platform='macos' if mac else args[1] if action in ('--check','--check-runtime','--runtime','--package') else None
with (root/'calls.jsonl').open('a') as log:
    log.write(json.dumps({'action':action,'platform':platform})+'\n')
if action in ('--check','check','--check-runtime','check-runtime'):
    sys.exit(config.get('check',{}).get(platform,0))
if action=='--check-windows-publish':
    assert Path(args[1]).name == 'win64'
    sys.exit(config.get('publish_check', 0))
if action=='--shared':
    target=Path(args[1]);target.mkdir(parents=True)
    (target/'input.txt').write_text(config.get('content','current'))
elif action in ('--runtime','runtime','--package','package'):
    shared=Path(args[args.index('--shared')+1] if mac else args[2])
    output=Path(args[args.index('--output')+1] if mac else args[3])
    status=config.get('build',{}).get(platform,0)
    if mac and status==130:(shared.parent/'macos-request').write_text('owned-request')
    if status:sys.exit(status)
    output.mkdir(parents=True,exist_ok=True)
    (output/(platform+'.txt')).write_text((shared/'input.txt').read_text())
elif action=='cancel':
    shared=Path(args[args.index('--shared')+1])
    assert shared.is_dir(), 'shared assets disappeared before host cancellation'
    sys.exit(config.get('cancel',0))
'''


def write(root, name, data):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def files(root):
    return {str(p.relative_to(root)): p.read_bytes() for p in root.rglob('*') if p.is_file()}


# Exercise real Host receipt verification and launcher generation with probe programs.
# The signed export itself is covered by scripts/tests/preinstall.py.
PRELOAD_PROGRAMS = {'pdf': 'achbit-plugin-pdf', 'arxiv': 'achbit-arxiv',
                    'documents': 'achbit-documents', 'github': 'achbit-github'}
PROBE_RECEIPT = json.dumps(PRELOAD_PROGRAMS).encode()
PROBE_DIGEST = hashlib.sha256(PROBE_RECEIPT).hexdigest()


def install_probe_programs(destination, target):
    write(destination, 'preinstall.json', PROBE_RECEIPT)
    for slug, program in PRELOAD_PROGRAMS.items():
        binary = destination / slug / program
        binary.parent.mkdir()
        shutil.copyfile(destination.parent / 'achbit-kernel', binary)
        binary.chmod(0o555)
    return PROBE_DIGEST


class DevelopmentLanguageTests(unittest.TestCase):
    def test_terminal_messages_follow_locale_precedence_and_keep_exit_codes(self):
        env = dict(os.environ)
        for key in ('ACHBIT_DEV_LANGUAGE', 'LANG', 'LC_ALL', 'LC_MESSAGES'):
            env.pop(key, None)
        for locale, expected in [
            ({}, 'Unknown verification profile'),
            ({'LANG': 'zh_CN.UTF-8'}, '未知验证范围'),
            ({'LANG': 'zh_CN.UTF-8', 'LC_MESSAGES': 'C'}, 'Unknown verification profile'),
            ({'LANG': 'C', 'LC_MESSAGES': 'zh_TW.UTF-8'}, '未知验证范围'),
            ({'LC_ALL': 'C', 'LC_MESSAGES': 'zh_TW.UTF-8'}, 'Unknown verification profile'),
            ({'LC_ALL': 'C', 'ACHBIT_DEV_LANGUAGE': 'zh-CN'}, '未知验证范围'),
        ]:
            with self.subTest(locale=locale):
                result = subprocess.run(['bash', 'test.sh', 'unknown'], cwd=ROOT, env={**env, **locale},
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn(expected, result.stderr)
                self.assertEqual(result.stdout, '')


MAKE_SOURCES = ('Makefile', 'rust-toolchain.toml', 'scripts/dev-language.sh', 'scripts/dev-preflight.sh', 'scripts/dev-container-id.sh')


class DevelopmentContainerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='achbit-dev-')
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.bin = self.home / 'bin'
        self.bin.mkdir()
        self.root = self.checkout('Developer Projects/协作 工作区')
        self.make = shutil.which('make')
        self.env = {'HOME': str(self.home), 'PATH': f'{self.bin}:{os.environ["PATH"]}',
                    'ACHBIT_DEV_LANGUAGE': 'en-US'}
        self.docker = self.bin / 'docker'
        self.docker.write_text(r'''#!/bin/sh
echo "$*" >> "$HOME/commands"
case "$1 $2" in
  'buildx version') test "$FIXTURE" != no-buildx ;;
  'info --format')
    if test "$FIXTURE" = offline; then echo 'fixture daemon unavailable' >&2; exit 1; fi
    echo "${ENGINE_OS:-linux}" ;;
  'container inspect')
    case "$FIXTURE" in ours) owner=$(pwd -P) ;; other) owner=/elsewhere ;; *) exit 1 ;; esac
    case "$4" in *".Id"*) printf '%064d ' 1 ;; esac
    echo "$owner" ;;
  'container port') echo "127.0.0.1:$BOUND_PORT" ;;
  *) exit 99 ;;
esac
''')
        self.docker.chmod(0o755)

    def checkout(self, name):
        root = self.home / name
        (root / 'scripts').mkdir(parents=True)
        for source in MAKE_SOURCES:
            shutil.copy2(ROOT / source, root / source)
        return root

    def run_make(self, *args, root=None):
        return subprocess.run([self.make, '-s', *args], cwd=root or self.root, env=self.env,
                              text=True, capture_output=True, timeout=10)

    def settings(self, root, *args):
        result = self.run_make('docker-info', '_validate_config', *args, root=root)
        self.assertEqual(result.returncode, 0, result.stderr)
        return dict(line.split('=', 1) for line in result.stdout.splitlines())

    def test_project_root_and_cache_names_survive_spaces_and_unicode(self):
        scopes = set()
        for root in (self.root, self.checkout('中文/项目'), self.checkout('one/Achbit'),
                     self.checkout('two/Achbit')):
            config = self.settings(root)
            self.assertEqual(config['projectRoot'], str(root.resolve()))
            self.assertEqual(config, self.settings(root))
            for key in ('cargoTargetVolume', 'nodeModulesVolume'):
                self.assertRegex(config[key], r'^[a-zA-Z0-9][a-zA-Z0-9_.-]+$')
                self.assertNotIn(config[key], scopes)
                scopes.add(config[key])
        manual = self.settings(self.root, 'ACHBIT_CACHE_SCOPE=previous', 'VOL_NODE_MODULES=custom')
        self.assertEqual(manual['cargoTargetVolume'], 'achbit-previous-cargo-target')
        self.assertEqual(manual['nodeModulesVolume'], 'custom')

    def test_signing_directory_inside_a_spaced_checkout_stays_forbidden(self):
        result = self.run_make('_validate_config', f'ACHBIT_WINDOWS_SIGNING_DIR={self.root}/scripts')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('outside the checkout', result.stderr)

    def test_preflight_stops_before_build_and_keeps_docker_diagnostics(self):
        for env, expected in [({'FIXTURE': 'no-buildx'}, 'Buildx'),
                              ({'FIXTURE': 'offline'}, 'fixture daemon unavailable'),
                              ({'ENGINE_OS': 'windows'}, 'Linux containers'),
                              ({'FIXTURE': 'other'}, 'CONTAINER_NAME')]:
            with self.subTest(env=env), patch.dict(self.env, env):
                result = self.run_make('shell')
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(expected, result.stderr)
        commands = (self.home / 'commands').read_text().splitlines()
        self.assertFalse(any(line.startswith(('build ', 'run ', 'rm ')) for line in commands))

    def test_missing_host_tools_do_not_block_configuration_queries(self):
        for tool in ['bash', 'awk', 'uname', 'pwd', 'cksum', 'echo', 'printf']:
            (self.bin / tool).symlink_to(shutil.which(tool))
        self.env['PATH'] = str(self.bin)
        result = self.run_make('docker-check', 'ACHBIT_BUILD_HOST_OS=Darwin')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Python 3', result.stderr)
        self.docker.unlink()
        info = self.run_make('docker-info')
        self.assertEqual(info.returncode, 0, info.stderr)
        result = self.run_make('shell', 'ACHBIT_DEV_LANGUAGE=zh-CN')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('安装带 Buildx 的 Docker', result.stderr)

    def test_occupied_port_blocks_creation_but_allows_our_running_container(self):
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            listener.listen()
            port = str(listener.getsockname()[1])
            option = 'ACHBIT_HOST_PORT=' + port
            failed = self.run_make('shell', option)
            self.assertNotEqual(failed.returncode, 0)
            self.assertIn('127.0.0.1:' + port, failed.stderr)
            self.assertIn('ACHBIT_HOST_PORT', failed.stderr)
            self.assertNotIn('build --', (self.home / 'commands').read_text())
            with patch.dict(self.env, FIXTURE='ours', BOUND_PORT=port):
                reused = self.run_make('docker-check', option)
                self.assertEqual(reused.returncode, 0, reused.stderr)
        free = self.run_make('docker-check', option)
        self.assertEqual(free.returncode, 0, free.stderr)


class ProgramCleanupTests(unittest.TestCase):
    def test_process_query_failure_preserves_macos_program(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            script = root / 'scripts/clean-caches.sh'
            script.parent.mkdir()
            shutil.copy2(ROOT / 'scripts/clean-caches.sh', script)
            write(root, 'scripts/package-runtime.py', b'PROGRAM_ENTRIES = ["achbit-cli"]')
            write(root, 'bin/macos-arm64/achbit-cli', b'program')
            write(root, 'commands/ps', b'#!/bin/sh\necho "process query failed" >&2\nexit 4\n')
            (root / 'commands/ps').chmod(0o755)
            result = subprocess.run(
                ['bash', str(script), '--yes', '--skip-docker', '--skip-local'],
                cwd=root, text=True, capture_output=True, timeout=10,
                env={**os.environ, 'PATH': f"{root}/commands:{os.environ['PATH']}"},
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('process query failed', result.stderr)
            self.assertEqual((root / 'bin/macos-arm64/achbit-cli').read_bytes(), b'program')


    @unittest.skipUnless(Path('/.dockerenv').exists(), 'maintenance targets the development container')
    def test_routine_maintenance_preserves_builds_and_removes_only_disposable_caches(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            root, scratch, commands = base / 'source', base / 'scratch', base / 'commands'
            (root / 'scripts').mkdir(parents=True)
            scratch.mkdir()
            commands.mkdir()
            script = root / 'scripts/clean-caches.sh'
            shutil.copy2(ROOT / 'scripts/clean-caches.sh', script)
            for name in ('node_modules/.vite/deps', 'userspace/gui/node_modules/.vite-temp/file',
                         '.pytest_cache/data', 'target/debug/incremental/reuse', 'target/release/achbit',
                         'node_modules/required-package/module.js', 'bin/debug/app', '.task-artifacts/report'):
                write(root, name, b'keep or discard by ownership')
            for name in ('npm', 'apt-get'):
                executable = commands / name
                executable.write_text('#!/bin/sh\nexit 0\n')
                executable.chmod(0o755)
            old = scratch / ('kernel-test-outputs-' + 'a' * 32)
            current = scratch / ('kernel-test-outputs-' + 'b' * 32)
            unrelated = scratch / 'kernel-test-outputs-user'
            for path in (old, current, unrelated):
                path.mkdir()
            for path in (old, unrelated):
                os.utime(path, (1, 1))
            env = dict(os.environ, TMPDIR=str(scratch), PATH=f"{commands}:{os.environ['PATH']}")
            def run(*args):
                return subprocess.run(['bash', str(script), '--maintenance', *args], env=env,
                                      capture_output=True, text=True, timeout=15)
            before = files(root)
            self.assertEqual(run().returncode, 0)
            self.assertEqual(files(root), before)
            lock = root / '.build-cache/build.lock'
            lock.mkdir(parents=True)
            self.assertNotEqual(run('--yes').returncode, 0)
            self.assertTrue(old.exists())
            lock.rmdir()
            for _ in range(2):
                result = run('--yes')
                self.assertEqual(result.returncode, 0, result.stderr)
            removed = {'node_modules/.vite/deps', 'userspace/gui/node_modules/.vite-temp/file', '.pytest_cache/data'}
            self.assertEqual(files(root), {p: data for p, data in before.items() if p not in removed})
            self.assertFalse(old.exists())
            self.assertTrue(current.is_dir())
            self.assertTrue(unrelated.is_dir())

    def test_dry_run_reads_program_ownership_without_removing_files(self):
        with tempfile.TemporaryDirectory(prefix='achbit-clean-dry-run-') as directory:
            root = Path(directory)
            (root / 'scripts').mkdir()
            for name in ('clean-caches.sh', 'package-runtime.py', 'native_plugins.py', 'gui_assets.py', 'macos_signing.py', 'computer_use_package.py',
                         'windows_signing.py', 'version.py'):
                shutil.copy2(ROOT / 'scripts' / name, root / 'scripts' / name)
            write(root, 'bin/macos-arm64/achbit-cli', b'program')
            write(root, 'bin/macos-arm64/config/settings.json', b'user settings')
            before = files(root)

            result = subprocess.run(
                ['bash', str(root / 'scripts/clean-caches.sh'), '--dry-run', '--skip-docker', '--skip-local'],
                cwd=root, text=True, capture_output=True, timeout=10,
            )

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(str(root / 'bin/macos-arm64/achbit-cli'), result.stdout)
            self.assertNotIn('config/settings.json', result.stdout)
            self.assertEqual(files(root), before)


class SharedResourcesTests(unittest.TestCase):
    def test_only_public_documentation_enters_runtime_resources(self):
        with tempfile.TemporaryDirectory(prefix='achbit-shared-resources-') as directory:
            root = Path(directory) / 'source'
            destination = Path(directory) / 'resources'
            for name in ('session-core', 'protocol'):
                write(root, f'userspace/{name}/package.json', json.dumps({
                    'name': f'@achbit/{name}', 'version': '0.0.0', 'license': 'MIT',
                    'type': 'module', 'main': './dist/index.js',
                }).encode())
                write(root, f'userspace/{name}/dist/index.js', b'export {};')
            write(root, 'userspace/session-core/dist/debug/sessionServiceBridge.js', b'DEBUG_ONLY')
            write(root, 'userspace/gui/dist-achbit-gui/index.html', b'GUI')
            write(root, 'plugins/chrome-devtools/node_modules/chrome-devtools-mcp/index.js', b'upstream')
            write(root, 'LICENSE', b'license')
            write(root, 'skills/achbit-documents/licenses/typst.txt', b'Native renderer license')
            write(root, 'skills/achbit-documents/THIRD_PARTY_NOTICES.md', b'Native renderer notices')
            catalog = 'userspace/protocol/src/bundledSkills.json'
            write(root, catalog, (ROOT / catalog).read_bytes())
            guidance = {
                'achbit-frontend-design/SKILL.md': b'Frontend guidance',
                'achbit-backend-design/SKILL.md': b'Backend guidance',
                'achbit-code-simplification/SKILL.md': b'Simplification',
                'achbit-skill-creator/SKILL.md': b'Creator',
                'achbit-skill-creator/references/templates.md': b'Creator templates',
            }
            for name, body in guidance.items():
                write(root, f'skills/{name}', body)
            write(root, 'skills/achbit-frontend-design/references/private.md', b'Local iteration only')
            write(root, 'dependencies.json', b'[]')
            public = {
                'distribution.md': (ROOT / 'docs/distribution.md').read_bytes(),
                'product/operations.md': b'User operations',
                'plugins/README.md': b'Plugin contracts',
                'plugins/README.zh-CN.md': b'Bilingual plugin contracts',
                'product/images/example.svg': b'<svg/>',
            }
            for name, content in public.items():
                write(root, f'docs/{name}', content)
            for name in ('task-receipts/local/TCR.md', 'architecture/draft.md', 'build.log'):
                write(root, f'docs/{name}', b'local internal material')

            package.shared(root, destination, root / 'dependencies.json')

            public.update({f'plugins/{name}': body for name, body in guidance.items()})
            self.assertEqual(files(destination / 'docs'), public)
            development = Path(directory) / 'development'
            subprocess.run([sys.executable, '-I', '-S', '-B', ROOT / 'scripts/package-runtime.py', 'guides',
                            root, development], check=True)
            self.assertEqual(files(development), {f'docs/{name}': body for name, body in public.items()})
            guide = (destination / 'docs/distribution.md').read_text().splitlines()
            for heading in ('## English', '## 简体中文'):
                self.assertIn(heading, guide)
            self.assertEqual((destination / 'licenses/documents/licenses/typst.txt').read_bytes(), b'Native renderer license')
            self.assertEqual((destination / 'licenses/documents/THIRD_PARTY_NOTICES.md').read_bytes(), b'Native renderer notices')
            self.assertEqual((destination / 'session-core/dist/index.js').read_bytes(), b'export {};')
            self.assertFalse((destination / 'session-core/dist/debug').exists())

    def test_headless_elf_rejects_wrong_cpu_and_incompatible_glibc(self):
        header = 'Machine: AArch64\n'
        with patch.object(subprocess, 'check_output') as readelf:
            readelf.return_value = header + 'GLIBC_2.9 GLIBC_2.28'
            package.check_cli_elf(Path('kernel'), 'aarch64')
            with self.assertRaisesRegex(ValueError, 'x86_64'):
                package.check_cli_elf(Path('kernel'), 'x86_64')
            for symbols in ('', 'GLIBC_2.28 GLIBC_2.29', 'GLIBC_2.35'):
                readelf.return_value = header + symbols
                with self.assertRaisesRegex(ValueError, 'glibc'):
                    package.check_cli_elf(Path('kernel'), 'aarch64')

    @unittest.skipUnless(sys.platform == 'linux', 'exercise the Linux ELF loader')
    def test_headless_archive_checks_prerequisites_before_creating_state(self):
        with tempfile.TemporaryDirectory(prefix='achbit cli ') as scratch:
            root = Path(scratch)
            native = root / 'native'
            native.mkdir()
            # Link only _exit, avoiding a dependency on the builder's startup symbol versions.
            subprocess.run(['cc', '-x', 'c', '-nostartfiles', '-', '-o', native / 'probe'],
                           input=(f'const char receipt[] = "{PROBE_DIGEST}";\n'.encode()
                                  + b'#include <unistd.h>\nvoid _start(void) { _exit(0); }'), check=True)
            for program in [*package.HOST_PROGRAMS, 'Achbit', 'achbit-tui', 'node']:
                shutil.copyfile(native / 'probe', native / program)
            for name in ('session-core', 'protocol'):
                write(root, f'userspace/{name}/package.json', json.dumps({
                    'name': '@achbit/' + name, 'version': '1', 'type': 'module',
                    'main': './dist/index.js', 'license': 'MIT'}).encode())
                write(root, f'userspace/{name}/dist/index.js', b'export {};')
            write(root, 'userspace/session-core/dist/sessionServiceBridge.js', b'export {};')
            write(root, 'userspace/session-core/dist/debug/demo.js', b'no')
            write(root, 'userspace/protocol/src/bundledSkills.json', b'{}')
            for directory in ('docs/product', 'docs/plugins', 'skills/achbit-documents/licenses'):
                write(root, directory + '/notice', b'test')
            for name in ('LICENSE', 'docs/distribution.md', 'skills/achbit-documents/THIRD_PARTY_NOTICES.md',
                         'scripts/installers/linux-cli.sh', 'scripts/installers/linux-cli.md'):
                write(root, name, (ROOT / name).read_bytes())
            with patch.object(package, 'build_version', return_value='1.2.3'), \
                    patch.object(preinstall, 'install', side_effect=install_probe_programs) as install:
                package.linux_cli(root, native, root / 'out', os.uname().machine)
            install.assert_called_once()
            platform = 'linux-arm64' if os.uname().machine == 'aarch64' else 'linux-x64'
            self.assertEqual(install.call_args.args[1], platform)
            archive, = (root / 'out').glob('*.tar.xz')
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            self.assertEqual(archive.with_suffix('.xz.sha256').read_text(), f'{digest}  {archive.name}\n')
            with tarfile.open(archive) as bundle:
                for member in bundle:
                    self.assertTrue(member.isdir() or member.isfile())
                    self.assertFalse(Path(member.name).is_absolute())
                    self.assertNotIn('..', Path(member.name).parts)
                    bundle.extract(member, root)
            folder = root / archive.name.removesuffix('.tar.xz')
            names = {p.name for p in folder.iterdir()}
            self.assertEqual(names, {'achbit-cli', 'achbit-cli.bin', 'achbit-kernel', 'preinstalled',
                                     'achbit-host-web', 'README.md', 'session-core', 'node_modules', 'docs', 'licenses', 'LICENSE',
                                     'BUILDINFO.json'})
            metadata = json.loads((folder / 'BUILDINFO.json').read_text())
            self.assertEqual(metadata['version'], '1.2.3')
            self.assertEqual(metadata['platform'], platform)
            self.assertEqual(metadata['preinstallSha256'], PROBE_DIGEST)
            self.assertEqual((folder / 'preinstalled/preinstall.json').read_bytes(), PROBE_RECEIPT)
            self.assertCountEqual(metadata['bundledNativePlugins'], [
                'plugin://pdf@first-party', 'plugin://arxiv@first-party',
                'plugin://documents@builtin', 'plugin://github@first-party'])
            self.assertFalse((folder / 'session-core/dist/debug').exists())
            state = root / 'unused'
            def run(node, *args):
                return subprocess.run([folder / 'achbit-cli', *args], cwd=root, text=True, capture_output=True,
                                      env={'ACHBIT_NODE': str(node), 'ACHBIT_USER_ROOT': str(state), 'PATH': os.environ['PATH']})
            old = root / 'old node'
            old.write_text('#!/bin/sh\necho v18.20.0\n')
            old.chmod(0o755)
            for node in (root / 'missing', old):
                for args in (['--check-env'], ['status']):
                    failure = run(node, *args)
                    self.assertNotEqual(failure.returncode, 0)
                    self.assertIn('ACHBIT_NODE', failure.stderr)
            checked = run(shutil.which('node'), '--check-env')
            self.assertEqual(checked.returncode, 0, checked.stderr)
            self.assertIn('glibc', checked.stdout)
            for slug, program in PRELOAD_PROGRAMS.items():
                with self.subTest(plugin=slug):
                    relative = f'preinstalled/{slug}/{program}'
                    binary = folder / relative
                    binary.chmod(0o444)
                    for missing in (False, True):
                        if missing:
                            binary.unlink()
                        failure = run(shutil.which('node'), '--check-env')
                        self.assertNotEqual(failure.returncode, 0)
                        self.assertIn(f'Missing or non-executable {relative}', failure.stderr)
                    shutil.copy2(native / 'probe', binary)
            self.assertEqual(run(shutil.which('node'), '--check-env').returncode, 0)
            (folder / 'achbit-host-web').unlink()
            self.assertNotEqual(run(shutil.which('node'), '--check-env').returncode, 0)
            self.assertFalse(state.exists())
            write(root, 'userspace/protocol/src/bundledSkills.json', b'{"uninstalled": {}}')
            write(root, 'userspace/protocol/dist/bundledSkills.json', b'{"uninstalled": {}}')
            write(root, 'skills/uninstalled/SKILL.md', b'not bundled')
            with patch.dict(os.environ, ACHBIT_BUNDLED_PLUGINS='none'), \
                    patch.object(package, 'build_version', return_value='1.2.3'):
                package.linux_cli(root, native, root / 'core', os.uname().machine)
            with tarfile.open(root / 'core' / archive.name) as bundle:
                for member in bundle:
                    self.assertTrue(member.isdir() or member.isfile())
                    self.assertFalse(Path(member.name).is_absolute())
                    self.assertNotIn('..', Path(member.name).parts)
                    bundle.extract(member, root / 'core')
            folder = root / 'core' / folder.name
            self.assertEqual({p.name for p in folder.iterdir()}, names - {'preinstalled', 'licenses'})
            metadata = json.loads((folder / 'BUILDINFO.json').read_text())
            self.assertEqual(metadata['bundledNativePlugins'], [])
            self.assertNotIn('preinstallSha256', metadata)
            self.assertFalse(metadata['bundledSkills'])
            self.assertFalse((folder / 'docs/plugins/uninstalled').exists())
            self.assertEqual(json.loads((folder / 'node_modules/@achbit/protocol/dist/bundledSkills.json').read_text()), {})
            self.assertEqual(run(shutil.which('node'), '--check-env').returncode, 0)
            (folder / 'achbit-host-web').unlink()
            self.assertIn('achbit-host-web', run(shutil.which('node'), '--check-env').stderr)
            self.assertFalse(state.exists())
            with patch.object(package, 'build_version', return_value='1.2.3'), \
                    patch.object(preinstall, 'install', return_value='0' * 64), \
                    self.assertRaisesRegex(ValueError, 'compiled for a different preinstall'):
                package.linux_cli(root, native, root / 'out', os.uname().machine)
            self.assertEqual(hashlib.sha256(archive.read_bytes()).hexdigest(), digest)
            self.assertEqual(archive.with_suffix('.xz.sha256').read_text(), f'{digest}  {archive.name}\n')
            (root / 'userspace/session-core/dist/sessionServiceBridge.js').unlink()
            with patch.object(package, 'build_version', return_value='1.2.3'), self.assertRaisesRegex(ValueError, 'sessionServiceBridge'):
                package.linux_cli(root, native, root / 'out', os.uname().machine)
            self.assertEqual(hashlib.sha256(archive.read_bytes()).hexdigest(), digest)

    def test_gui_business_assets_are_shared_and_only_debug_attaches_diagnostics(self):
        with tempfile.TemporaryDirectory(prefix='achbit-gui-parity-') as directory:
            root = Path(directory)
            entry = b'<html><head><script type="module" src="./assets/main.js"></script></head><body></body></html>'
            write(root, 'userspace/gui/dist-achbit-gui/index.html', entry)
            write(root, 'userspace/gui/dist-achbit-gui/assets/main.js', b'BUSINESS')
            write(root, 'userspace/gui/dist-achbit-gui/assets/main.css', b'STYLES')
            write(root, '.build-cache/gui-diagnostics/ui.js', b'DIAGNOSTICS')
            package.copy_gui(root, root / 'normal')
            package.copy_gui(root, root / 'debug', debug=True)
            for name in ('main.js', 'main.css'):
                self.assertEqual((root / 'normal/assets' / name).read_bytes(),
                                 (root / 'debug/assets' / name).read_bytes())
            self.assertEqual((root / 'normal/index.html').read_bytes(), entry)
            self.assertFalse((root / 'normal/debug').exists())
            self.assertEqual((root / 'debug/debug/ui.js').read_bytes(), b'DIAGNOSTICS')
            self.assertEqual((root / 'debug/index.html').read_text().replace(
                '<script src="./debug/ui.js"></script>\n</head>', '</head>'), entry.decode())

    def test_runtime_json_modules_are_copied_and_importable(self):
        with tempfile.TemporaryDirectory(prefix='achbit-runtime-json-') as directory:
            root = Path(directory)
            write(root, 'package.json', json.dumps({'name': 'example', 'version': '1', 'license': 'MIT', 'type': 'module', 'main': 'dist/index.js'}).encode())
            write(root, 'dist/index.js', b'import policy from "./policy.json" with {type:"json"}; console.log(policy.level);')
            write(root, 'dist/policy.json', b'{"level":"high"}')
            write(root, 'dist/index.d.ts', b'export {};')
            write(root, 'dist/index.js.map', b'{}')
            package.copy_js_package(root, root / 'runtime')
            self.assertEqual(set(files(root / 'runtime/dist')), {'index.js', 'policy.json'})
            result = subprocess.run(['node', str(root / 'runtime/dist/index.js')], text=True, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.strip(), 'high')

    def test_debug_js_is_only_published_when_explicitly_selected(self):
        with tempfile.TemporaryDirectory(prefix='achbit-debug-modules-') as directory:
            root = Path(directory)
            write(root, 'package.json', json.dumps({'name': 'example', 'version': '1', 'license': 'MIT', 'type': 'module', 'main': 'dist/index.js'}).encode())
            write(root, 'dist/index.js', b'export {};')
            write(root, 'dist/debug/entry.js', b'DEBUG_ONLY')
            package.copy_js_package(root, root / 'normal')
            package.copy_js_package(root, root / 'debug', debug=True)
            self.assertFalse((root / 'normal/dist/debug/entry.js').exists())
            self.assertEqual((root / 'debug/dist/debug/entry.js').read_bytes(), b'DEBUG_ONLY')


class CodeCompilationTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix='achbit-code-build-')
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        for name in ('build.sh', 'scripts/source-identity.sh', 'scripts/dev-language.sh',
                     'scripts/build-readers.sh', 'scripts/build-platforms.sh', 'scripts/native_plugins.py',
                     'userspace/session-core/src/local-agent/pluginCapabilities.json'):
            destination = self.root / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, destination)
        (self.root / 'commands').mkdir()
        # Only compilers are replaced. The public entrypoint and internal build
        # script run unchanged, without any packaging scripts in the fixture.
        compiler = '#!' + sys.executable + '\n' + r'''import json,os,sys
from pathlib import Path
root=Path(__file__).resolve().parents[1]
name=Path(__file__).name
args=sys.argv[1:]
with (root/'calls.jsonl').open('a') as log:
    selection={slug:os.environ.get('ACHBIT_BUNDLED_'+slug) for slug in ('PDF','ARXIV','DOCUMENTS','GITHUB')}
    log.write(json.dumps({'name':name,'args':args,'sourceCommit':os.environ.get('ACHBIT_BUILD_COMMIT'),
                          'selection':selection})+'\n')
if os.environ.get('FAIL_COMPILER')==name:
    sys.exit(47)
def emit(relative):
    path=root/relative
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text('compiled')
if name=='pnpm':
    if 'install' in args or 'typecheck' in args: pass
    elif 'build:userspace-shared' in args:
        for package in ('protocol','session-core'):
            emit('userspace/'+package+'/dist/index.js')
    elif 'build:web' in args: emit('userspace/gui/dist-achbit-gui/index.html')
    else: sys.exit('Unexpected non-compilation command: '+str(args))
elif '--manifest-path' in args:
    emit('target/release/Achbit')
elif '--workspace' in args:
    for binary in ('achbit-kernel-daemon','achbit-host-web','achbit-cli','achbit-tui'):
        emit('target/release/'+binary)
else: sys.exit('Expected workspace compilation: '+str(args))
'''
        for name in ('cargo', 'pnpm'):
            command = self.root / 'commands' / name
            command.write_text(compiler)
            command.chmod(0o755)
        self.environment = {
            **os.environ,
            'PATH': str(self.root / 'commands') + os.pathsep + os.environ['PATH'],
            'ACHBIT_BUILD_COMMIT': 'fixture',
            'ACHBIT_OUTPUT_DIR': str(self.root / 'bin'),
            'ACHBIT_DISABLE_SCCACHE': '1',
            'CARGO_TARGET_DIR': str(self.root / 'target'),
            'PNPM_STORE_DIR': str(self.root / 'store'),
        }
        for key in list(self.environment):
            if key.startswith(('ACHBIT_BUNDLED_', 'ACHBIT_PREINSTALL_')):
                del self.environment[key]

    def build(self, *arguments):
        return subprocess.run(['bash', str(self.root / 'build.sh'), *arguments],
                              env=self.environment, text=True, capture_output=True, timeout=20)

    def assert_host_selection(self, settings, expected):
        calls = self.root / 'calls.jsonl'
        calls.write_text('')
        with patch.dict(self.environment, settings):
            result = self.build('--stage', 'code')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        commands = [json.loads(line) for line in calls.read_text().splitlines()]
        host, gui = [call for call in commands if call['name'] == 'cargo']
        self.assertEqual(host['args'], ['build', '--release', '--workspace'])
        self.assertEqual(host['selection'], expected)
        self.assertEqual(gui['args'], ['build', '--release', '--manifest-path',
                                       str(self.root / 'shells/achbit-gui/src-tauri/Cargo.toml')])
        self.assertEqual(gui['selection'], {slug: settings.get('ACHBIT_BUNDLED_' + slug) for slug in expected})

    def test_code_build_honors_reader_selection_only_for_host(self):
        for pdf, arxiv in [('1', '1'), ('0', '1'), ('1', '0'), ('0', '0')]:
            with self.subTest(pdf=pdf, arxiv=arxiv):
                self.assert_host_selection(
                    {'ACHBIT_BUNDLED_PDF': pdf, 'ACHBIT_BUNDLED_ARXIV': arxiv},
                    {'PDF': pdf, 'ARXIV': arxiv, 'DOCUMENTS': '1', 'GITHUB': '1'})

    def test_core_and_optional_preinstalls_share_the_host_selection(self):
        for settings, expected in [
            ({'ACHBIT_BUNDLED_PLUGINS': 'none'}, {'PDF': '0', 'ARXIV': '0', 'DOCUMENTS': '0', 'GITHUB': '0'}),
            ({'ACHBIT_BUNDLED_DOCUMENTS': '0', 'ACHBIT_BUNDLED_GITHUB': '0'},
             {'PDF': '1', 'ARXIV': '1', 'DOCUMENTS': '0', 'GITHUB': '0'}),
        ]:
            with self.subTest(settings=settings):
                self.assert_host_selection(settings, expected)

    def test_explicit_code_compiles_without_touching_packages(self):
        write(self.root, 'bin/macos-arm64/running-product', b'existing macOS')
        write(self.root, 'bin/win64/running-product', b'existing Windows')
        write(self.root, 'bin/Achbit-existing.zip', b'existing archive')
        before = files(self.root / 'bin')
        for arguments in (['--stage', 'code'],):
            with self.subTest(arguments=arguments):
                result = self.build(*arguments)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('packages=0 updated="code"', result.stdout)
                self.assertEqual(files(self.root / 'bin'), before)
                self.assertFalse((self.root / '.build-cache/build.lock').exists())
                for package_name in ('protocol', 'session-core'):
                    self.assertTrue((self.root / f'userspace/{package_name}/dist/index.js').is_file())
                self.assertTrue((self.root / 'userspace/gui/dist-achbit-gui/index.html').is_file())
                for binary in ('achbit-kernel-daemon', 'achbit-host-web',
                               'achbit-cli', 'achbit-tui', 'Achbit'):
                    self.assertTrue((self.root / 'target/release' / binary).is_file())
                self.assertFalse((self.root / 'target/release/achbit-first-party-provider').exists())
        calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
        self.assertFalse(any('--target' in call['args'] for call in calls))
        self.assertFalse(any('list' in call['args'] for call in calls))
        self.assertTrue(all('--release' in call['args'] for call in calls if call['name'] == 'cargo'))
        self.assertTrue(all(call['sourceCommit'] == 'fixture' for call in calls))

    @unittest.skipUnless(os.geteuid() == 0, 'different-owner bind mount requires container root')
    def test_build_reads_current_commit_from_a_different_owner_without_global_git_changes(self):
        self.environment.pop('ACHBIT_BUILD_COMMIT', None)
        subprocess.run(['git', 'init', '-q', str(self.root)], check=True, capture_output=True)
        os.chown(self.root, 1001, -1)
        plain = subprocess.run(['git', '-c', 'safe.directory=', '-C', str(self.root), 'status'],
                               text=True, capture_output=True)
        self.assertNotEqual(plain.returncode, 0)
        self.assertIn('dubious ownership', plain.stderr)
        global_config = ['git', 'config', '--global', '--list']
        before = subprocess.run(global_config, text=True, capture_output=True)
        commits = []
        git = ['git', '-c', f'safe.directory={self.root}', '-C', str(self.root)]
        for message in ('first', 'second'):
            subprocess.run([*git, '-c', 'user.name=Build fixture', '-c', 'user.email=build@example.invalid',
                            '-c', 'commit.gpgsign=false', 'commit', '--allow-empty', '-qm', message],
                           check=True, capture_output=True)
            expected = subprocess.check_output([*git, 'rev-parse', 'HEAD'], text=True).strip()
            commits.append(expected)
            (self.root / 'calls.jsonl').unlink(missing_ok=True)
            result = self.build('--stage', 'code')
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
            self.assertTrue(calls)
            self.assertEqual({call['sourceCommit'] for call in calls}, {expected})
        self.assertNotEqual(commits[0], commits[1])
        after = subprocess.run(global_config, text=True, capture_output=True)
        self.assertEqual((after.returncode, after.stdout, after.stderr),
                         (before.returncode, before.stdout, before.stderr))

    def test_missing_source_identity_preserves_git_error_and_stops_before_compilation(self):
        self.environment.pop('ACHBIT_BUILD_COMMIT', None)
        result = self.build('--stage', 'code')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('not a git repository', result.stderr)
        self.assertFalse((self.root / 'calls.jsonl').exists())
        self.assertFalse((self.root / 'bin').exists())
        self.assertFalse((self.root / '.build-cache/build.lock').exists())
        help_result = self.build('--help')
        self.assertEqual(help_result.returncode, 0, help_result.stdout + help_result.stderr)

    def test_compiler_failure_stops_build_and_releases_owned_resources(self):
        for compiler, stage in (('pnpm', 'shared'), ('cargo', 'code')):
            with self.subTest(compiler=compiler):
                self.environment['FAIL_COMPILER'] = compiler
                (self.root / 'calls.jsonl').unlink(missing_ok=True)
                result = self.build('--stage', 'code')
                self.assertEqual(result.returncode, 47, result.stdout + result.stderr)
                self.assertIn(f'[FAILED]== stage={stage} exit=47', result.stderr)
                self.assertNotIn('[build][DONE]', result.stdout)
                self.assertFalse((self.root / 'bin').exists())
                self.assertEqual(list((self.root / '.build-cache').iterdir()), [])
                calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
                self.assertEqual(sum(call['name'] == compiler for call in calls), 1)
                self.assertEqual(calls[-1]['name'], compiler)


class BuildTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix='achbit-build-')
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        (self.root / 'scripts').mkdir()
        for name in ('build.sh', 'scripts/source-identity.sh', *MAKE_SOURCES):
            shutil.copy2(ROOT / name, self.root / name)
        (self.root / 'scripts/step.py').write_text(STEP)
        (self.root / 'scripts/macos-build-bridge.py').write_text(STEP)
        (self.root / 'scripts/build-platforms.sh').write_text('#!/usr/bin/env bash\nexec python3 "$(dirname "$0")/step.py" "$@"\n')
        self.environment = {**os.environ, 'ACHBIT_OUTPUT_DIR': str(self.root / 'output'),
                            'ACHBIT_BUILD_COMMIT': 'fixture'}

    def build(self, config, *arguments, via_make=False):
        (self.root / 'fixture.json').write_text(json.dumps(config))
        command = ['make', 'build'] if via_make else ['bash', str(self.root / 'build.sh'), *arguments]
        return subprocess.run(command, cwd=self.root, env=self.environment,
                              text=True, capture_output=True, timeout=20)

    def test_default_updates_only_the_development_host_runtime(self):
        self.environment.pop('WSL_DISTRO_NAME', None)
        for host, platform in (('Darwin', 'macos'), ('Windows_NT', 'windows'), ('Linux', 'linux')):
            self.environment['ACHBIT_BUILD_HOST_OS'] = host
            for content in ('first', 'changed'):
                with self.subTest(host=host, content=content):
                    (self.root / 'calls.jsonl').write_text('')
                    result = self.build({'content': content})
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertIn(f'runtimes=1 packages=0 updated="{platform}"', result.stdout)
                    self.assertEqual((self.root / f'output/{platform}.txt').read_text(), content)
                    calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
                    self.assertEqual([call['platform'] for call in calls if call['platform']], [platform, platform])
                    self.assertEqual(sum(call['action'] == '--shared' for call in calls), 1)
                    self.assertTrue(any(call['action'] in ('runtime', '--runtime') for call in calls))
                    self.assertFalse(any(call['action'] in ('package', '--package') for call in calls))
                    self.assertFalse((self.root / '.build-cache/build.lock').exists())

    def test_busy_windows_output_fails_before_shared_build_even_for_all_platforms(self):
        self.environment['ACHBIT_BUILD_HOST_OS'] = 'Windows_NT'
        for args in ([], ['--stage', 'package']):
            with self.subTest(args=args):
                (self.root / 'calls.jsonl').write_text('')
                result = self.build({'publish_check': 23}, *args)
                self.assertEqual(result.returncode, 23, result.stdout + result.stderr)
                self.assertIn('stage=check-windows-publish', result.stderr)
                self.assertIn('updated="none"', result.stderr)
                calls = [json.loads(line)['action'] for line in (self.root / 'calls.jsonl').read_text().splitlines()]
                self.assertEqual(calls[-1], '--check-windows-publish')
                self.assertNotIn('--shared', calls)
                self.assertFalse((self.root / 'output').exists())
                self.assertFalse((self.root / '.build-cache/build.lock').exists())

    def test_default_container_build_requires_host_platform_before_compilation(self):
        for value in (None, ''):
            with self.subTest(value=value):
                self.environment.pop('ACHBIT_BUILD_HOST_OS', None)
                if value is not None:
                    self.environment['ACHBIT_BUILD_HOST_OS'] = value
                result = self.build({})
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertIn('Container host platform is missing', result.stderr)
                self.assertFalse((self.root / 'calls.jsonl').exists())
                self.assertFalse((self.root / 'output').exists())
                self.assertFalse((self.root / '.build-cache/build.lock').exists())

    def test_explicit_runtime_does_not_require_host_platform(self):
        self.environment.pop('ACHBIT_BUILD_HOST_OS', None)
        result = self.build({}, '--stage', 'runtime-linux')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('runtimes=1 packages=0 updated="linux"', result.stdout)

    def test_make_build_preserves_inherited_host_platform_inside_container(self):
        self.environment['ACHBIT_BUILD_HOST_OS'] = 'Darwin'
        result = self.build({}, via_make=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('runtimes=1 packages=0 updated="macos"', result.stdout)
        self.assertEqual({path.name for path in (self.root / 'output').iterdir()}, {'macos.txt'})

    def prepare_container_fixture(self):
        signing = tempfile.TemporaryDirectory(prefix='achbit-mount-fixture-')
        self.addCleanup(signing.cleanup)
        self.environment[windows_signing.PROFILE_ENV] = signing.name
        commands = self.root / 'commands'
        commands.mkdir()
        docker = commands / 'docker'
        docker.write_text(r'''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
root = Path(__file__).resolve().parents[1]
state_path = root / 'docker-state.json'
state = json.loads(state_path.read_text())
args = sys.argv[1:]
with (root / 'docker-calls.jsonl').open('a') as log:
    log.write(json.dumps(args) + '\n')
if args == ['buildx', 'version']: print('fixture-buildx')
elif args == ['info', '--format', '{{.OSType}}']: print('linux')
elif args[:2] == ['container', 'inspect']:
    if not state['exists']: sys.exit(1)
    if '-f' in args:
        field = args[args.index('-f') + 1]
        if '.Mounts' in field and '/run/secrets/achbit-windows-signing' in field:
            source = state.get('signingSource', os.environ['ACHBIT_WINDOWS_SIGNING_DIR'])
            print(source + (':rw' if '.RW' in field and state.get('signingWritable') else ''))
        elif 'com.achbit.project.root' in field:
            owner = state.get('owner', str(root))
            print((state.get('id', 'a' * 64) + ' ' if '.Id' in field else '') + owner)
        elif '.Mounts' in field: print(root)
        elif '.Config.Env' in field:
            if state['host'] is not None: print('ACHBIT_BUILD_HOST_OS=' + state['host'])
        elif '.Image' in field: print('fixture-image')
        elif '.PortBindings' in field: print('127.0.0.1:31246')
        elif '.CapAdd' in field: print('SYS_ADMIN')
        elif '.SecurityOpt' in field: print('apparmor=unconfined\nseccomp=unconfined')
        elif '.MaskedPaths' in field: print('0 0')
        elif '.State.Status' in field: print(state.get('status', 'running'))
        else: sys.exit('Unexpected inspect query: ' + field)
elif args[:2] == ['image', 'inspect']:
    if not state.get('imageExists', True): sys.exit(1)
    print('fixture-image')
elif args[:2] == ['container', 'port']: print('127.0.0.1:31246')
elif args[0] == 'build':
    if state.get('buildExit'):
        print('fixture image build failed', file=sys.stderr)
        sys.exit(state['buildExit'])
    state['imageExists'] = True
    state.update(state.get('afterBuild', {}))
    state_path.write_text(json.dumps(state))
elif args[0] == 'exec':
    print('fixture shell entered')
elif args[0] in ('start', 'unpause'):
    pass
elif args[0] in ('rm', 'run'):
    state['exists'] = args[0] == 'run'
    if state['exists']: state.update(id='b' * 64, status='running')
    state_path.write_text(json.dumps(state))
else: sys.exit('Unexpected Docker invocation: ' + repr(args))
''')
        docker.chmod(0o755)
        self.environment.update(ACHBIT_BUILD_HOST_OS='Darwin',
                                PATH=str(commands) + os.pathsep + self.environment['PATH'])
        (self.root / 'fixture.json').write_text('{}')

    def test_shell_rechecks_ownership_after_build_and_uses_the_verified_id(self):
        self.prepare_container_fixture()
        for after, operation in [
                ({'owner': '/another/checkout', 'host': 'Linux'}, None),
                ({'owner': '', 'status': 'dead'}, None),
                ({'id': 'broken', 'status': 'dead'}, None),
                ({'status': 'dead'}, 'rm'), ({'host': 'Linux'}, 'rm'),
                ({'status': 'exited'}, 'start'), ({'status': 'paused'}, 'unpause'),
                ({'exists': False}, 'run'), ({}, 'exec')]:
            with self.subTest(after=after):
                (self.root / 'docker-state.json').write_text(json.dumps(
                    {'host': 'Darwin', 'exists': True, 'afterBuild': after}))
                calls_file = self.root / 'docker-calls.jsonl'
                calls_file.write_text('')
                result = subprocess.run(['make', 'shell'], cwd=self.root, env=self.environment,
                                        text=True, capture_output=True, timeout=20)
                calls = [json.loads(line) for line in calls_file.read_text().splitlines()]
                self.assertTrue(any(args[0] == 'build' for args in calls))
                actions = [args for args in calls if args[0] in ('rm', 'run', 'exec', 'start', 'unpause')]
                if operation is None:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(actions, [])
                    continue
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(actions[0][0], operation)
                if operation != 'run':
                    self.assertIn('a' * 64, actions[0])
                self.assertEqual(actions[-1][-2:], [('b' if operation in ('rm', 'run') else 'a') * 64, 'bash'])

    def test_container_refreshes_missing_or_changed_host_platform(self):
        self.prepare_container_fixture()
        for host in (None, 'Linux', 'Darwin'):
            with self.subTest(host=host):
                (self.root / 'docker-state.json').write_text(json.dumps({'host': host, 'exists': True}))
                (self.root / 'docker-calls.jsonl').write_text('')
                result = subprocess.run(['make', '_ensure_container'], cwd=self.root,
                                        env=self.environment, text=True, capture_output=True, timeout=20)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                calls = [json.loads(line) for line in (self.root / 'docker-calls.jsonl').read_text().splitlines()]
                self.assertEqual(sum(call[0] == 'build' for call in calls), 1)
                self.assertEqual(sum(call[0] == 'rm' for call in calls), int(host != 'Darwin'))
                launches = [call for call in calls if call[0] == 'run']
                self.assertEqual(len(launches), int(host != 'Darwin'))
                if launches:
                    self.assertIn('ACHBIT_BUILD_HOST_OS=Darwin', launches[0])

    def test_container_refreshes_missing_or_writable_signing_mount(self):
        self.prepare_container_fixture()
        profile = self.environment[windows_signing.PROFILE_ENV]
        for source in ('', profile):
            with self.subTest(source=source):
                (self.root / 'docker-state.json').write_text(json.dumps(
                    {'host': 'Darwin', 'exists': True, 'signingSource': source, 'signingWritable': bool(source)}))
                (self.root / 'docker-calls.jsonl').write_text('')
                result = subprocess.run(['make', '_ensure_container'], cwd=self.root, env=self.environment,
                                        text=True, capture_output=True, timeout=20)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                calls = [json.loads(line) for line in (self.root / 'docker-calls.jsonl').read_text().splitlines()]
                launches = [args for args in calls if args[0] == 'run']
                self.assertEqual(len(launches), 1)
                self.assertIn(profile + ':/run/secrets/achbit-windows-signing:ro', launches[0])

    def test_shell_updates_image_inputs_before_entering(self):
        self.prepare_container_fixture()
        for exists in (True, False):
            with self.subTest(image_exists=exists):
                (self.root / 'docker-state.json').write_text(json.dumps(
                    {'host': 'Darwin', 'exists': True, 'imageExists': exists}))
                (self.root / 'docker-calls.jsonl').write_text('')
                result = subprocess.run(['make', 'shell', 'ACHBIT_NODE_VERSION=22.22.4'],
                                        cwd=self.root, env=self.environment,
                                        text=True, capture_output=True, timeout=20)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('fixture shell entered', result.stdout)
                calls = [json.loads(line) for line in (self.root / 'docker-calls.jsonl').read_text().splitlines()]
                builds = [call for call in calls if call[0] == 'build']
                self.assertEqual(len(builds), 1)
                self.assertIn('ACHBIT_NODE_VERSION=22.22.4', builds[0])
                self.assertLess(calls.index(['buildx', 'version']), calls.index(builds[0]))
                self.assertLess(calls.index(builds[0]), next(i for i, call in enumerate(calls) if call[0] == 'exec'))
                self.assertFalse(any(call[0] in ('rm', 'run') for call in calls))

    def test_image_update_failure_stops_shell_even_with_an_existing_image(self):
        self.prepare_container_fixture()
        for exists in (True, False):
            with self.subTest(image_exists=exists):
                (self.root / 'docker-state.json').write_text(json.dumps(
                    {'host': 'Darwin', 'exists': True, 'imageExists': exists, 'buildExit': 37}))
                (self.root / 'docker-calls.jsonl').write_text('')
                result = subprocess.run(['make', 'shell'], cwd=self.root, env=self.environment,
                                        text=True, capture_output=True, timeout=20)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('fixture image build failed', result.stderr)
                calls = [json.loads(line) for line in (self.root / 'docker-calls.jsonl').read_text().splitlines()]
                self.assertEqual(sum(call[0] == 'build' for call in calls), 1)
                self.assertFalse(any(call[0] in ('rm', 'run', 'exec') for call in calls))

    def test_default_macos_runtime_does_not_fall_back_when_host_is_unavailable(self):
        self.environment['ACHBIT_BUILD_HOST_OS'] = 'Darwin'
        result = self.build({'check': {'macos': 3}})
        self.assertEqual(result.returncode, 3, result.stdout + result.stderr)
        calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
        self.assertEqual(calls, [{'action': 'check-runtime', 'platform': 'macos'}])
        self.assertFalse((self.root / 'output').exists())

    def test_debug_uses_available_windows_and_macos_and_preserves_normal_outputs(self):
        self.environment.pop('ACHBIT_OUTPUT_DIR')
        write(self.root, 'bin/macos-arm64/running-product', b'unchanged')
        write(self.root, 'bin/win64/running-product', b'unchanged')
        result = self.build({'content': 'debug'}, '-debug')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual((self.root / 'bin/debug/macos.txt').read_text(), 'debug')
        self.assertEqual((self.root / 'bin/debug/windows.txt').read_text(), 'debug')
        self.assertEqual((self.root / 'bin/macos-arm64/running-product').read_bytes(), b'unchanged')
        self.assertEqual((self.root / 'bin/win64/running-product').read_bytes(), b'unchanged')
        calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
        self.assertEqual([c['platform'] for c in calls if c['action'] == 'package'], ['macos'])
        self.assertEqual([c['platform'] for c in calls if c['action'] == '--package'], ['windows'])
        self.assertEqual(sum(c['action'] == '--shared' for c in calls), 1)

    def test_debug_windows_build_needs_no_macos_host(self):
        self.environment.pop('ACHBIT_OUTPUT_DIR')
        result = self.build({'check': {'macos': 3}}, '-debug', '--stage', 'package-windows')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((self.root / 'bin/debug/windows.txt').is_file())
        calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
        self.assertFalse(any(c['platform'] in ('macos', 'linux') for c in calls))

    def test_debug_rejects_output_conflict_and_unsupported_stage(self):
        result = self.build({}, '-debug')
        self.assertEqual(result.returncode, 2)
        self.assertIn('fixed at bin/debug', result.stderr)
        self.environment.pop('ACHBIT_OUTPUT_DIR')
        result = self.build({}, '-debug', '--stage', 'package-linux')
        self.assertEqual(result.returncode, 2)
        self.assertIn('not supported', result.stderr)
        self.assertFalse((self.root / 'calls.jsonl').exists())

    def test_shared_content_is_prepared_once_and_changes_reach_selected_targets(self):
        for content in ['first', 'changed']:
            (self.root / 'calls.jsonl').write_text('')
            result = self.build({'content': content}, '--stage', 'package-linux', '--stage', 'package-macos')
            self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
            self.assertEqual((self.root / 'output/linux.txt').read_text(), content)
            self.assertEqual((self.root / 'output/macos.txt').read_text(), content)
            self.assertFalse((self.root / 'output/windows.txt').exists())
            calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
            self.assertEqual(sum(call['action'] == '--shared' for call in calls), 1)
            self.assertFalse((self.root / '.build-cache/build.lock').exists())

    def test_absent_platforms_and_host_failures_remain_distinct(self):
        result = self.build({'check': {'macos': 3}}, '--stage', 'package')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.root / 'output/linux.txt').exists())
        self.assertFalse((self.root / 'output/macos.txt').exists())
        for config, arguments in [
            ({'check': {'linux': 1, 'windows': 1, 'macos': 3}}, ['--stage', 'package']),
            ({'check': {'windows': 1}}, ['--stage', 'package-windows']),
            ({'check': {'macos': 1}}, ['--stage', 'package']),
            ({'build': {'linux': 7}}, ['--stage', 'package-linux']),
        ]:
            with self.subTest(config=config):
                self.assertNotEqual(self.build(config, *arguments).returncode, 0)

    def test_explicit_full_package_prepares_shared_resources_once_for_all_platforms(self):
        result = self.build({'content': 'current'}, '--stage', 'package')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('packages=3 updated="linux windows macos"', result.stdout)
        for platform in ('linux', 'windows', 'macos'):
            self.assertEqual((self.root / f'output/{platform}.txt').read_text(), 'current')
        calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
        self.assertEqual(sum(call['action'] == '--shared' for call in calls), 1)
        self.assertFalse(any(call['action'] in ('--compile-shared', '--native') for call in calls))

    def test_cancellation_releases_staging_only_after_host_acknowledges(self):
        result = self.build({'build': {'macos': 130}}, '--stage', 'package-macos')
        self.assertEqual(result.returncode, 130, result.stderr)
        self.assertFalse((self.root / '.build-cache/build.lock').exists())
        result = self.build({'build': {'macos': 130}, 'cancel': 1}, '--stage', 'package-macos')
        self.assertNotEqual(result.returncode, 0)
        lock = self.root / '.build-cache/build.lock'
        self.assertTrue(lock.is_dir())
        transaction = Path((lock / 'transaction').read_text().strip())
        self.assertTrue((transaction / 'shared/input.txt').is_file())


class LinuxPackageTests(unittest.TestCase):
    def test_entrypoints_remain_distinct_on_case_insensitive_filesystems(self):
        with tempfile.TemporaryDirectory(prefix='achbit-linux-package-') as directory:
            root = Path(directory)
            native, shared = root / 'native', root / 'shared'
            shared.mkdir()
            for name in ('achbit-host-web', 'achbit-cli', 'achbit-tui', 'Achbit'):
                write(native, name, name.encode())
            write(native, 'achbit-kernel-daemon', PROBE_DIGEST.encode())
            for name in ('node', 'LICENSE', 'bwrap'):
                write(root, name, name.encode())
            for platform in ('linux-arm64', 'linux-x64'):
                with self.subTest(platform=platform):
                    stage = root / platform
                    args = SimpleNamespace(root=ROOT, stage=stage, platform=platform,
                                           native=native, shared=shared, node=root / 'node',
                                           node_license=root / 'LICENSE')
                    with patch.object(package.subprocess, 'run'), \
                            patch.object(package.shutil, 'which', return_value=str(root / 'bwrap')), \
                            patch.object(preinstall, 'install', side_effect=install_probe_programs) as install, \
                            patch.dict(os.environ, {'ACHBIT_BUILD_KIND': 'normal', 'ACHBIT_BUILD_TIME': 'fixture'}):
                        package.assemble(args)
                    names = [entry.name for entry in stage.iterdir()]
                    self.assertEqual(len(names), len({name.casefold() for name in names}),
                                     'Linux package filenames must not collide on a host-mounted filesystem')
                    for name in ('Achbit', 'achbit-cli', 'achbit-tui'):
                        self.assertEqual((stage / name).read_bytes(), name.encode())
                    install.assert_called_once_with(stage / 'preinstalled', platform)
                    metadata = json.loads((stage / 'BUILDINFO.json').read_text())
                    self.assertEqual(metadata['platform'], platform)
                    self.assertEqual(metadata['preinstallSha256'], PROBE_DIGEST)
                    self.assertFalse((stage / 'achbit-first-party-provider').exists())
                    for slug, program in PRELOAD_PROGRAMS.items():
                        self.assertTrue(os.access(stage / 'preinstalled' / slug / program, os.X_OK))


class WindowsDebugPackageTests(unittest.TestCase):
    def test_debug_and_normal_packages_have_distinct_executable_and_control_launcher(self):
        with tempfile.TemporaryDirectory(prefix='achbit-win-debug-') as directory:
            root = Path(directory)
            native, shared = root / 'native', root / 'shared'
            shared.mkdir()
            for name in ('achbit-kernel-daemon', 'achbit-host-web',
                         'achbit-cli', 'achbit-tui', 'Achbit', 'Achbit-Computer-Use'):
                write(native, name + '.exe', name.encode())
            for name in ('node.exe', 'LICENSE', 'WebView2Loader.dll'):
                write(root, name, name.encode())
            write(root, 'git-build/bin/git.exe', b'workspace Git')
            write(root, 'git-build/source/verified-cwd.patch', b'corresponding source fixture')
            def strip(command, **kwargs):
                self.assertEqual(command[:3], ['x86_64-w64-mingw32-strip', '--strip-unneeded', '-o'])
                shutil.copy2(command[4], command[3])
            for kind in ('normal', 'debug'):
                stage = root / kind
                args = SimpleNamespace(root=ROOT, stage=stage, platform='win64', native=native, shared=shared,
                                       node=root / 'node.exe', node_license=root / 'LICENSE', webview_loader=root / 'WebView2Loader.dll',
                                       workspace_git=root / 'git-build', workspace_msys2=None)
                with patch.object(package.subprocess, 'run', side_effect=strip), patch.object(package, 'windows_tui_resources'), \
                        patch.dict(os.environ, {'ACHBIT_BUILD_KIND': kind, 'ACHBIT_BUILD_TIME': 'fixture'}):
                    package.assemble(args)
                debug = kind == 'debug'
                self.assertEqual((stage / 'libexec/workspace-git/bin/git.exe').read_bytes(), b'workspace Git')
                self.assertTrue((stage / 'licenses/windows-workspace-git/verified-cwd.patch').is_file())
                self.assertFalse((stage / 'libexec/workspace-msys2').exists())
                self.assertFalse((stage / 'licenses/windows-workspace-msys2').exists())
                self.assertFalse((stage / 'libexec/commands/git.exe').exists())
                self.assertEqual((stage / 'Achbit-Debug.exe').exists(), debug)
                self.assertEqual((stage / 'Achbit.exe').exists(), not debug)
                self.assertEqual((stage / 'achbit-debug.cmd').exists(), debug)
                self.assertEqual(json.loads((stage / 'BUILDINFO.json').read_text())['debugControl'], debug)
                if not debug:
                    # Resolve bare commands with Windows' default PATHEXT precedence.
                    commands = stage / 'libexec/commands'
                    candidates = {entry.name.casefold(): entry for entry in commands.iterdir()}
                    for name, shell in [('achbit', 'cli'), ('achbit-cli', 'cli'), ('achbit-tui', 'tui')]:
                        selected = next(candidates[name + ext] for ext in ('.com', '.exe', '.bat', '.cmd')
                                        if name + ext in candidates)
                        target = selected.read_text().splitlines()[-1].split('"')[1]
                        launcher = commands / target.removeprefix('%~dp0').replace('\\', '/')
                        self.assertEqual(launcher.resolve(), stage / f'achbit-{shell}.bat')
                        self.assertTrue(launcher.is_file())
                    self.assertIn('libexec', json.loads((stage / 'package-files.json').read_text()))
                if debug:
                    launcher = (stage / 'achbit-debug.cmd').read_text()
                    self.assertIn('"%~dp0achbit-cli.exe" debug %*', launcher)
                    self.assertIn('exit /b %errorlevel%', launcher)
                    self.assertIn('Achbit-Debug.exe', package.PROGRAM_ENTRIES)
                    self.assertIn('achbit-debug.cmd', package.PROGRAM_ENTRIES)

            args.workspace_msys2 = root / 'msys2'
            for name in ('usr/bin/bash.exe', 'usr/bin/msys-2.0.dll', 'etc/fstab', 'offline/git'):
                write(args.workspace_msys2, 'runtime/' + name, name.encode())
            write(args.workspace_msys2, 'source/README.md', b'private recipe')
            for kind, mxc in (('normal', '1'), ('debug', '0'), ('debug', '1')):
                args.stage = root / f'{kind}-msys2-{mxc}'
                with self.subTest(kind=kind, mxc=mxc), patch.object(package.subprocess, 'run', side_effect=strip), \
                        patch.object(package, 'windows_tui_resources'), patch.dict(os.environ, {
                            'ACHBIT_BUILD_KIND': kind, 'ACHBIT_BUILD_TIME': 'fixture', 'ACHBIT_DEBUG_WINDOWS_MXC': mxc}):
                    if kind == 'debug' and mxc == '1':
                        package.assemble(args)
                        self.assertTrue((args.stage / 'libexec/workspace-msys2/offline/git').is_file())
                        self.assertTrue((args.stage / 'licenses/windows-workspace-msys2/README.md').is_file())
                    else:
                        with self.assertRaisesRegex(ValueError, 'Windows MXC Debug'):
                            package.assemble(args)


class NativeMacArgumentsTests(unittest.TestCase):
    def test_normal_and_debug_cargo_arguments_under_system_bash(self):
        with tempfile.TemporaryDirectory(prefix='achbit-macos-arguments-') as directory:
            root = Path(directory).resolve()
            (root / 'scripts').mkdir()
            (root / 'commands').mkdir()
            (root / 'shared').mkdir()
            shutil.copy2(ROOT / 'scripts/package-macos.sh', root / 'scripts/package-macos.sh')
            for name in ('scripts/build-readers.sh', 'scripts/native_plugins.py',
                         'userspace/session-core/src/local-agent/pluginCapabilities.json'):
                write(root, name, (ROOT / name).read_bytes())
            shutil.copy2(ROOT / 'scripts/package-updates.py', root / 'scripts/package-updates.py')
            shutil.copy2(ROOT / 'scripts/version.py', root / 'scripts/version.py')
            write(root, 'Cargo.toml', b'[workspace.package]\nversion = "0.0.0"\n')
            write(root, 'package.json', b'{"version":"0.0.0"}')
            write(root, 'NODE-LICENSE', b'fixture license')
            stub = ('#!' + sys.executable + '\n' + r'''import json,os,sys
from pathlib import Path
root=Path(__file__).resolve().parents[1]
name=Path(__file__).name
with (root/'calls.jsonl').open('a') as log:
    log.write(json.dumps({'name':name,'argv':sys.argv[1:],'tauriConfig':os.environ.get('TAURI_CONFIG')})+'\n')
if name=='uname': print('Darwin' if sys.argv[1]=='-s' else 'arm64')
if name=='node' and sys.argv[1:]==['--version']: print(os.environ.get('STUB_NODE_VERSION','v22.12.0'))
if name=='dev-preinstall.py':
    target=Path(sys.argv[sys.argv.index('--output')+1])
    target.mkdir()
    (target/'preinstall.env').write_text('export ACHBIT_DEV_PREINSTALL=1 ACHBIT_PREINSTALL_DIR=/local ACHBIT_PREINSTALL_SHA256=probe\n')
if name=='preinstall.py': print('probe')
if name=='xcrun' and sys.argv[1]=='clang' and '-o' in sys.argv:
    output=Path(sys.argv[sys.argv.index('-o')+1]); output.write_text('#!/bin/sh\nexit 0\n'); output.chmod(0o755)
if name=='package-runtime.py' and sys.argv[1]=='assemble':
    stage=Path(sys.argv[sys.argv.index('--stage')+1])
    (stage/('Achbit-Debug.app' if os.environ.get('ACHBIT_BUILD_KIND')=='debug' else 'Achbit.app')).mkdir()
''')
            for name in ('cargo', 'node', 'uname', 'xcrun', 'codesign', 'strip', 'pkgbuild', 'productbuild'):
                write(root, 'commands/' + name, stub.encode())
                (root / 'commands' / name).chmod(0o755)
            (root / 'commands/python3').symlink_to(sys.executable)
            for name in ('macos_signing.py', 'package-runtime.py', 'package-installers.py', 'dev-preinstall.py', 'preinstall.py'):
                write(root, 'scripts/' + name, stub.encode())
            environment = {
                **os.environ,
                'PATH': str(root / 'commands') + os.pathsep + os.environ['PATH'],
                'ACHBIT_MACOS_CARGO': str(root / 'commands/cargo'),
                'ACHBIT_MACOS_NODE_BIN': str(root / 'commands/node'),
                'ACHBIT_MACOS_NODE_LICENSE': str(root / 'NODE-LICENSE'),
                'ACHBIT_MACOS_CARGO_TARGET_DIR': str(root / 'target'),
            }
            environment.pop('TAURI_CONFIG', None)
            environment.pop('ACHBIT_PREINSTALL_DIR', None)
            for version, supported in [('v20.18.9', False), ('v20.19.0', True), ('v21.7.0', False),
                                       ('v22.11.1', False), ('v22.12.0', True), ('v23.0.0', True), ('?', False)]:
                with self.subTest(version=version):
                    preflight = subprocess.run(
                        ['/bin/bash', str(root / 'scripts/package-macos.sh'), '--check'],
                        cwd=root, env={**environment, 'STUB_NODE_VERSION': version},
                        text=True, capture_output=True, timeout=20,
                    )
                    self.assertEqual(preflight.returncode == 0, supported, preflight.stderr)
                    if not supported:
                        self.assertIn('ACHBIT_MACOS_NODE_BIN', preflight.stderr)
            packages = ['-p', 'achbit-kernel-daemon',
                        '-p', 'achbit-host-web', '-p', 'achbit-cli', '-p', 'achbit-tui',
                        '-p', 'achbit-computer-use']
            for kind, options in (('normal', []), ('debug', []), ('normal', ['--runtime'])):
                with self.subTest(kind=kind, options=options):
                    (root / 'calls.jsonl').write_text('')
                    result = subprocess.run(
                        ['/bin/bash', str(root / 'scripts/package-macos.sh'), *options,
                         str(root / 'shared'), str(root / 'output')],
                        cwd=root, env={**environment, 'ACHBIT_BUILD_KIND': kind},
                        text=True, capture_output=True, timeout=20,
                    )
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    calls = [json.loads(line) for line in (root / 'calls.jsonl').read_text().splitlines()]
                    native_tests = [call for call in calls if call['name'] == 'xcrun' and 'plugins/computer-use/native/tests/sharing-stop.m' in call['argv']]
                    self.assertEqual(len(native_tests), 1 if kind == 'debug' else 0)
                    dev_inputs = [call['argv'] for call in calls if call['name'] == 'dev-preinstall.py']
                    self.assertEqual(len(dev_inputs), int(kind == 'debug' or bool(options)))
                    for argv in dev_inputs:
                        self.assertEqual(argv[argv.index('--target') + 1], 'macos-arm64')
                        self.assertEqual(argv[argv.index('--cargo') + 1], environment['ACHBIT_MACOS_CARGO'])
                        self.assertFalse(Path(argv[argv.index('--output') + 1]).exists())
                    cargo = [call for call in calls if call['name'] == 'cargo']
                    features = ['--features', 'achbit-kernel-daemon/debug-control,achbit-cli/debug-control'] if kind == 'debug' else []
                    gui_features = ['--features', 'debug-control'] if kind == 'debug' else []
                    image_tests = [['test', '--release', '-p', 'achbit-host-connection', '--lib',
                                    'computer_use::macos_image::tests']] if kind == 'debug' else []
                    self.assertEqual([call['argv'] for call in cargo], [
                        *image_tests,
                        ['build', '--release', *features, *packages],
                        ['build', '--release', *gui_features, '--manifest-path',
                         str(root / 'shells/achbit-gui/src-tauri/Cargo.toml')],
                    ])
                    config = {'version': '0.0.0'}
                    if kind == 'debug':
                        config.update(productName='Achbit-Debug', identifier='com.achbite.achbit.debug',
                            plugins={'updater': {'dangerousInsecureTransportProtocol': True}})
                    self.assertEqual([json.loads(call['tauriConfig']) if call['tauriConfig'] else None
                                      for call in cargo], [config] * (len(image_tests) + 2))
                    publication = [call for call in calls if call['name'] == 'package-runtime.py' and call['argv'][0] == 'publish']
                    self.assertEqual(len(publication), 1)
                    if options:
                        self.assertEqual(len(publication[0]['argv']), 3)
                        self.assertFalse(any(call['name'] == 'package-installers.py' for call in calls))
                    else:
                        self.assertGreaterEqual(len(publication[0]['argv']), 4)

            (root / 'calls.jsonl').write_text('')
            write(root, 'scripts/package-updates.py', b'import sys\nprint("config failed", file=sys.stderr)\nsys.exit(9)\n')
            failed = subprocess.run(
                ['/bin/bash', str(root / 'scripts/package-macos.sh'), str(root / 'shared'), str(root / 'output')],
                cwd=root, env=environment, text=True, capture_output=True, timeout=20,
            )
            self.assertEqual(failed.returncode, 9, failed.stderr)
            self.assertIn('config failed', failed.stderr)
            calls = [json.loads(line) for line in (root / 'calls.jsonl').read_text().splitlines()]
            self.assertFalse(any(call['name'] == 'cargo' for call in calls))


class BridgeCleanupTests(unittest.TestCase):
    def test_replaced_bridge_directory_retires_old_worker_without_claiming_new_requests(self):
        with tempfile.TemporaryDirectory(prefix='achbit-bridge-replacement-') as directory, ExitStack() as cleanup:
            root = Path(directory)
            script = root / 'scripts/macos-build-bridge.py'
            script.parent.mkdir()
            shutil.copyfile(bridge.__file__, script)
            channel = root / '.build-cache/macos-build-bridge'
            channel.mkdir(parents=True)
            docker = root / 'docker'
            docker.write_text('#!/bin/sh\necho "$$" > "$WATCHER_PID_FILE"\nexec sleep 120\n')
            docker.chmod(0o755)

            def wait_for(predicate, description):
                deadline = time.monotonic() + 5
                while not predicate():
                    if time.monotonic() >= deadline:
                        self.fail(f'Timed out waiting for {description}')
                    time.sleep(0.02)

            def reap(process):
                try:
                    os.killpg(process.pid, signal.SIGCONT)
                    os.killpg(process.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=3)

            def start_paused(name):
                watcher = root / (name + '.pid')
                env = dict(os.environ, PATH=str(root) + os.pathsep + os.environ['PATH'], WATCHER_PID_FILE=str(watcher))
                process = subprocess.Popen([sys.executable, str(script), 'serve', '--container', 'same-container'],
                                           env=env, start_new_session=True)
                cleanup.callback(reap, process)
                registry = channel / 'worker.json'
                wait_for(lambda: registry.is_file() and watcher.is_file() and watcher.read_text().strip(),
                         f'{name} registration and watcher')
                identity = json.loads(registry.read_text())
                self.assertEqual(identity['pid'], process.pid)
                process.send_signal(signal.SIGSTOP)
                _, status = os.waitpid(process.pid, os.WUNTRACED)
                self.assertTrue(os.WIFSTOPPED(status))
                return process, identity, int(watcher.read_text())

            def probe(recipient):
                request = Path(tempfile.mkdtemp(prefix='request-', dir=channel))
                bridge.write_json(request / 'request.json', {'workerId': recipient, 'operation': 'probe'})
                return request

            old, previous, watcher_pid = start_paused('previous')
            channel.rename(root / 'retired')
            channel.mkdir()
            replacement, current, _ = start_paused('replacement')
            fresh = probe(current['workerId'])
            old.send_signal(signal.SIGCONT)
            wait_for(lambda: old.poll() is not None or (fresh / 'result.json').exists(), 'old worker retirement')
            self.assertFalse((fresh / 'result.json').exists(), 'only the replacement can acknowledge its probe')
            self.assertEqual(old.wait(timeout=2), 0)
            with self.assertRaises(ProcessLookupError):
                os.kill(watcher_pid, 0)
            self.assertEqual(json.loads((channel / 'worker.json').read_text())['workerId'], current['workerId'])
            stale = probe(previous['workerId'])
            replacement.send_signal(signal.SIGCONT)
            for request, expected in [(fresh, 0), (stale, 1)]:
                wait_for(lambda: (request / 'result.json').exists(), 'probe result')
                self.assertEqual(json.loads((request / 'result.json').read_text())['exitCode'], expected)

    def test_runtime_request_transfers_current_resources_and_completes_its_transaction(self):
        with tempfile.TemporaryDirectory(prefix='achbit-runtime-request-') as directory:
            root = Path(directory).resolve()
            shared = root / 'transaction/shared'
            shared.mkdir(parents=True)
            channel = root / 'bridge'
            channel.mkdir()
            worker = channel / 'worker.json'
            worker.write_text(json.dumps({'workerId': 'owned-worker'}))
            captured = []
            write_json = bridge.write_json

            def accept_request(path, value):
                write_json(path, value)
                if path.name == 'request.json':
                    captured.append(value)
                    self.assertEqual((shared.parent / 'macos-request').read_text(), path.parent.name)
                    bridge.finish(path.parent, value, 0)

            with patch.object(bridge, 'ROOT', root), patch.object(bridge, 'BRIDGE', channel), \
                    patch.object(bridge, 'WORKER', worker), \
                    patch.object(bridge, 'write_json', side_effect=accept_request), \
                    patch.dict(os.environ, {'ACHBIT_BUILD_COMMIT': 'current-source', 'ACHBIT_BUILD_TIME': 'current-time',
                                            'ACHBIT_BUNDLED_ARXIV': '0', 'ACHBIT_BUNDLED_PDF': '1'}):
                self.assertEqual(bridge.request_host('runtime', shared, root / 'bin'), 0)
            request, = captured
            self.assertEqual(request['operation'], 'runtime')
            self.assertEqual(request['shared'], 'transaction/shared')
            self.assertEqual(request['output'], 'bin')
            self.assertEqual(request['commit'], 'current-source')
            self.assertEqual(request['builtAt'], 'current-time')
            self.assertEqual(request['omitReaders'], ['ACHBIT_BUNDLED_ARXIV'])
            self.assertFalse((shared.parent / 'macos-request').exists())
            with patch.object(bridge, 'ROOT', root), patch.object(bridge, 'BRIDGE', channel), \
                    patch.object(bridge, 'WORKER', worker), patch.object(bridge, 'write_json', side_effect=accept_request), \
                    patch.dict(os.environ, {'ACHBIT_BUILD_COMMIT': 'source', 'ACHBIT_BUILD_TIME': 'time',
                                            'ACHBIT_BUNDLED_PLUGINS': 'none', 'ACHBIT_BUNDLED_GITHUB': '0',
                                            'ACHBIT_BUNDLED_DOCUMENTS': '0', 'PRIVATE_KEY': 'private'}, clear=True):
                self.assertEqual(bridge.request_host('runtime', shared, root / 'bin'), 0)
            self.assertEqual(set(captured[-1]['omitReaders']), {'ACHBIT_BUNDLED_GITHUB', 'ACHBIT_BUNDLED_DOCUMENTS'})
            self.assertEqual(captured[-1]['bundledPlugins'], 'none')
            self.assertNotIn('private', json.dumps(captured[-1]))

    def test_request_forwards_explicit_signing_selection(self):
        with tempfile.TemporaryDirectory(prefix='achbit-signing-request-') as directory:
            root = Path(directory)
            worker = root / 'worker.json'
            worker.write_text(json.dumps({'workerId': 'owned-worker'}))
            captured = []
            write_json = bridge.write_json

            def record_request(path, value):
                captured.append(value)
                write_json(path, value)
                write_json(path.parent / 'result.json', {'exitCode': 0, 'message': ''})

            with patch.object(bridge, 'BRIDGE', root), patch.object(bridge, 'WORKER', worker), \
                    patch.object(bridge, 'write_json', side_effect=record_request), \
                    patch.dict(os.environ, {'ACHBIT_MACOS_SIGN_IDENTITY': 'selected-certificate'}):
                self.assertEqual(bridge.request_host('check'), 0)
            self.assertEqual(captured, [{'workerId': 'owned-worker', 'operation': 'check',
                                         'buildKind': 'normal',
                                         'signingIdentity': 'selected-certificate'}])

    def test_worker_publication_failure_releases_watcher(self):
        with tempfile.TemporaryDirectory(prefix='achbit-worker-') as directory:
            root = Path(directory)
            watcher = Mock()
            watcher.poll.return_value = None
            with patch.object(bridge, 'BRIDGE', root), \
                    patch.object(bridge, 'WORKER', root / 'worker.json'), \
                    patch.object(bridge.subprocess, 'Popen', return_value=watcher), \
                    patch.object(bridge.signal, 'signal'), \
                    patch.object(bridge, 'write_json', side_effect=OSError('worker publication failed')):
                with self.assertRaisesRegex(OSError, 'worker publication failed'):
                    bridge.serve('owned-container')
            watcher.terminate.assert_called_once()
            watcher.wait.assert_called_once()

    @unittest.skipUnless(sys.platform == 'linux', 'owned orphan reaping fixture requires Linux')
    def test_exited_leader_does_not_leave_descendant_holding_output(self):
        import ctypes
        libc = ctypes.CDLL(None, use_errno=True)
        previous = ctypes.c_int()
        self.assertEqual(libc.prctl(37, ctypes.byref(previous), 0, 0, 0), 0)
        self.assertEqual(libc.prctl(36, 1, 0, 0, 0), 0)
        process = None
        descendant = None
        try:
            process = subprocess.Popen([
                sys.executable, '-c',
                "import os,signal,time\n"
                "pid=os.fork()\n"
                "if pid:\n print(pid,flush=True);os._exit(7)\n"
                "signal.signal(signal.SIGINT,signal.SIG_IGN)\n"
                "print('ready',flush=True)\n"
                "time.sleep(30)\n",
            ], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, start_new_session=True)
            lines = [process.stdout.readline().strip() for _ in range(2)]
            self.assertIn('ready', lines)
            descendant = int(next(line for line in lines if line.isdigit()))
            self.assertEqual(process.wait(timeout=3), 7)
            bridge.stop_process(process)
            output, _ = process.communicate(timeout=3)
            self.assertEqual(output, '')
            self.assertEqual(process.returncode, 7)
            _, status = os.waitpid(descendant, 0)
            descendant = None
            self.assertEqual(os.waitstatus_to_exitcode(status), -signal.SIGKILL)
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            bridge.stop_process(process)  # Already gone is a valid completion race.
        finally:
            if process is not None:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                process.wait(timeout=3)
                process.stdout.close()
            if descendant is not None:
                os.waitpid(descendant, 0)
            self.assertEqual(libc.prctl(36, previous.value, 0, 0, 0), 0)

    def test_cleanup_failure_retains_transaction_and_original_failure(self):
        with tempfile.TemporaryDirectory(prefix='achbit-bridge-') as directory:
            root = Path(directory)
            transaction = root / 'transaction'
            transaction.mkdir()
            marker = transaction / 'macos-request'
            marker.write_text(root.name)
            child = Mock(pid=42)
            child.poll.return_value = 7
            log = Mock()
            with patch.object(bridge.os, 'killpg', side_effect=PermissionError('owned group permission denied')):
                with self.assertRaisesRegex(PermissionError, 'owned group permission denied'):
                    bridge.finish_process(root, {'transaction': str(transaction)}, child, log)
            self.assertTrue(marker.exists())
            result = json.loads((root / 'result.json').read_text())
            self.assertEqual(result['exitCode'], 7)
            self.assertIn('owned group permission denied', result['message'])
            log.close.assert_called_once()


class MacosSigningTests(unittest.TestCase):
    def test_running_gui_survives_app_swap_and_old_copy_is_retired_after_exit(self):
        with tempfile.TemporaryDirectory(prefix='achbit-live-app-') as directory:
            root = Path(directory)
            app = root / 'Example.app'
            unrelated = root / '.app-retired-abcdefgh' / 'Other.app'
            unrelated.mkdir(parents=True)
            executable = Path('Contents/MacOS/Example')
            (app / executable).parent.mkdir(parents=True)
            shutil.copy('/bin/sleep', app / executable)
            write(app, 'Contents/Info.plist', macos_signing.plistlib.dumps({'CFBundleExecutable': 'Example'}))
            original = (app / executable).stat().st_ino
            with ExitStack() as stack:
                if sys.platform == 'darwin':
                    # The system binary's platform signature is invalid at a temporary path.
                    subprocess.run(['/usr/bin/codesign', '--force', '--sign', '-', str(app / executable)], check=True)
                    original = (app / executable).stat().st_ino
                    process = subprocess.Popen([app / executable, '30'])
                    stack.callback(process.wait)
                    stack.callback(process.terminate)
                else:
                    active = stack.enter_context(patch.object(macos_signing, '_app_in_use', return_value=True, create=True))
                with macos_signing.staged_app_update(app) as staged:
                    write(staged, 'Contents/Resources/new', b'replacement')
                self.assertTrue((app / 'Contents/Resources/new').is_file())
                self.assertNotEqual((app / executable).stat().st_ino, original)
                copies = [p for p in root.rglob('MacOS/Example') if p.stat().st_ino == original]
                self.assertEqual(len(copies), 1, 'the running image must keep its original inode and bundle')
                if sys.platform == 'darwin':
                    import ctypes
                    self.assertIsNone(process.poll())
                    buf = ctypes.create_string_buffer(4096)
                    self.assertGreater(ctypes.CDLL('/usr/lib/libproc.dylib').proc_pidpath(process.pid, buf, len(buf)), 0)
                    self.assertTrue(copies[0].samefile(os.fsdecode(buf.value)))
                else:
                    self.assertTrue(active.called)
            with macos_signing.staged_app_update(app):
                pass
            self.assertFalse(copies[0].exists())
            self.assertTrue(unrelated.is_dir())
            self.assertTrue((app / executable).is_file())

    def test_command_launcher_reuses_its_terminal_and_preserves_arguments_and_exit(self):
        with tempfile.TemporaryDirectory(prefix='achbit-command-') as directory:
            root = Path(directory) / 'package with spaces'
            native, shared, stage = root / 'native', root / 'shared', root / 'stage'
            shared.mkdir(parents=True)
            stub = b"""#!/bin/sh
exec "$ACHBIT_TEST_PYTHON" -c 'import json,sys; print(json.dumps(sys.argv[1:])); sys.exit(23)' "$@"
"""
            for name in ['achbit-kernel-daemon', 'achbit-host-web',
                         'achbit-cli', 'achbit-tui', 'Achbit']:
                write(native, name, stub)
                (native / name).chmod(0o755)
            write(root, 'node', stub)
            (root / 'node').chmod(0o755)
            write(root, 'LICENSE', b'fixture')
            args = SimpleNamespace(root=ROOT, stage=stage, platform='macos-arm64', native=native,
                                   shared=shared, node=root / 'node', node_license=root / 'LICENSE')
            with patch.object(package, 'subprocess'), patch.object(package, 'signing_identity', return_value='fixture'), \
                    patch.object(package, 'sign_app'), patch.object(package, 'assemble_computer_use'), \
                    patch.object(package, 'macos_tui_resources'), patch.dict(os.environ, {'ACHBIT_BUILD_TIME': 'fixture'}):
                package.assemble(args)
            arguments = ['--session', 'session:test', 'argument with spaces', 'literal "$HOME"', '']
            for shell in ('CLI', 'TUI'):
                result = subprocess.run(['bash', str(stage / f'Achbit-{shell}.command'), *arguments],
                                        env={**os.environ, 'ACHBIT_TEST_PYTHON': sys.executable},
                                        capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, 23, result.stderr)
                expected = ([str(stage / 'Achbit.app/Contents/Resources/tui/window.mjs'), '--command-window']
                            if shell == 'TUI' else []) + arguments
                self.assertEqual(json.loads(result.stdout), expected)

    def test_macos_tui_resources_only_ship_native_launcher_and_fonts(self):
        with tempfile.TemporaryDirectory(prefix='achbit-native-tui-') as directory:
            resources = Path(directory)
            package.macos_tui_resources(ROOT, resources)
            tui = resources / 'tui'
            launcher = ROOT / 'shells/tui/macos'
            files = ('window.mjs', 'font-preferences.mjs', 'font-bridge.js')
            self.assertEqual({entry.name for entry in tui.iterdir()}, {*files, 'fonts'})
            for name in files:
                self.assertEqual((tui / name).read_bytes(), (launcher / name).read_bytes())

    def test_macos_tui_resources_include_four_native_fonts_and_licenses(self):
        with tempfile.TemporaryDirectory(prefix='achbit-tui-resources-') as directory:
            resources = Path(directory)
            package.macos_tui_resources(ROOT, resources)
            for family in ('Reading', 'ReadingSans', 'MonoKai', 'Mono'):
                font = resources / 'tui/fonts' / f'AchbitQuietTerminal{family}SC-Regular.ttf'
                self.assertGreater(font.stat().st_size, 1_000_000)
                data = font.read_bytes()
                self.assertEqual(data[:4], b'\x00\x01\x00\x00')
                tables = {tag: offset for tag, _, offset, _ in struct.iter_unpack(
                    '>4sIII', data[12:12 + struct.unpack_from('>H', data, 4)[0] * 16])}
                self.assertEqual(struct.unpack_from('>I', data, tables[b'post'] + 12)[0], 1)
                self.assertEqual(struct.unpack_from('>h', data, tables[b'OS/2'] + 2)[0], 500)
                self.assertEqual(struct.unpack_from('>H', data, tables[b'head'] + 18)[0], 1000)
            for name in ('window.mjs', 'font-preferences.mjs', 'font-bridge.js'):
                self.assertTrue((resources / 'tui' / name).is_file())
            self.assertTrue((resources / 'tui/fonts/WenKai-OFL.txt').is_file())

    def test_windows_tui_fonts_fit_console_family_names_and_keep_all_four_faces(self):
        with tempfile.TemporaryDirectory(prefix='achbit-windows-tui-') as directory:
            resources = Path(directory)
            package.windows_tui_resources(ROOT, resources)
            self.assertTrue((resources / 'tui/font-config.mjs').is_file())
            self.assertTrue((resources / 'tui/macos/font-preferences.mjs').is_file())
            self.assertTrue((resources / 'tui/fonts/WenKai-OFL.txt').is_file())
            families = set()
            for font in (resources / 'tui/fonts').glob('*.ttf'):
                data = font.read_bytes()
                tables = {tag: (offset, length) for tag, _, offset, length in struct.iter_unpack(
                    '>4sIII', data[12:12 + struct.unpack_from('>H', data, 4)[0] * 16])}
                offset, length = tables[b'name']
                names = data[offset:offset + length]
                _, count, strings = struct.unpack_from('>HHH', names)
                for platform, _, _, name_id, size, position in struct.iter_unpack('>HHHHHH', names[6:6 + count * 12]):
                    if platform == 3 and name_id == 1:
                        family = names[strings + position:strings + position + size].decode('utf-16-be')
                        self.assertLess(len(family.encode('utf-16-le')), 64)
                        families.add(family)
            self.assertEqual(families, {'Achbit TUI Reading SC', 'Achbit TUI Reading Sans SC',
                                       'Achbit TUI Mono Kai SC', 'Achbit TUI Mono SC'})

    def test_signing_preflight_exercises_private_key_and_removes_its_probe(self):
        paths = []
        def copy_probe(source, destination):
            self.assertEqual(source, '/usr/bin/true')
            paths.append(destination)
            destination.write_bytes(b'probe')
        def execute(command, check):
            self.assertTrue(check)
            self.assertEqual(Path(command[-1]).read_bytes(), b'probe')
        with patch.object(macos_signing.shutil, 'copyfile', side_effect=copy_probe), \
                patch.object(macos_signing.subprocess, 'run', side_effect=execute) as command:
            macos_signing.check_private_key_access('existing-certificate')
        self.assertEqual([call.args[0] for call in command.call_args_list], [
            ['codesign', '--force', '--sign', 'existing-certificate', str(paths[0])],
            ['codesign', '--verify', '--strict', str(paths[0])],
        ])
        self.assertFalse(paths[0].parent.exists())

    def test_signing_preflight_preserves_the_first_failure_without_retry_or_fallback(self):
        paths = []
        def copy_probe(source, destination):
            paths.append(destination)
            destination.write_bytes(b'probe')
        failure = subprocess.CalledProcessError(1, ['codesign'], stderr='errSecInternalComponent')
        with patch.object(macos_signing.shutil, 'copyfile', side_effect=copy_probe), \
                patch.object(macos_signing.subprocess, 'run', side_effect=failure) as command:
            with self.assertRaises(subprocess.CalledProcessError) as raised:
                macos_signing.check_private_key_access('existing-certificate')
        self.assertIs(raised.exception, failure)
        self.assertEqual(command.call_count, 1)
        self.assertEqual(command.call_args.args[0][3], 'existing-certificate')
        self.assertFalse(paths[0].parent.exists())

    def test_identity_is_explicit_and_never_falls_back_to_ad_hoc(self):
        fingerprint = 'A' * 40
        listing = f'  1) {fingerprint} "Achbit Local Development"\n  1 valid identities found\n'
        with patch.dict(os.environ, {}, clear=True), \
                patch.object(macos_signing.subprocess, 'run', return_value=Mock(stdout=listing)) as command:
            self.assertEqual(macos_signing.signing_identity(), fingerprint)
            command.return_value.stdout = '0 valid identities found\n'
            with self.assertRaisesRegex(ValueError, 'found 0'):
                macos_signing.signing_identity()
            command.return_value.stdout = listing + f'  2) {"B" * 40} "Achbit Local Development"\n'
            with self.assertRaisesRegex(ValueError, 'found 2'):
                macos_signing.signing_identity()
        with patch.dict(os.environ, {'ACHBIT_MACOS_SIGN_IDENTITY': '-'}), \
                patch.object(macos_signing.subprocess, 'run') as command:
            with self.assertRaisesRegex(ValueError, 'ad-hoc'):
                macos_signing.signing_identity()
            command.assert_not_called()

    def test_native_components_have_stable_identifiers_and_vendor_node_is_preserved(self):
        import plistlib
        with tempfile.TemporaryDirectory(prefix='achbit-native-sign-') as directory:
            app = Path(directory) / 'Achbit.app'
            write(app, 'Contents/Info.plist', plistlib.dumps({
                'CFBundleIdentifier': 'com.achbite.achbit.gui', 'CFBundleExecutable': 'Achbit'}))
            for name in ('Achbit', 'achbit-kernel', 'achbit-host-web'):
                write(app, 'Contents/MacOS/' + name, b'owned native binary')
            write(app, 'Contents/Resources/node/bin/node', b'vendor signed node')
            with patch.object(macos_signing.subprocess, 'run') as command:
                macos_signing.sign_app(app, 'certificate', native_components=True)
            commands = [call.args[0] for call in command.call_args_list]
            self.assertEqual([call[-1] for call in commands], [
                str(app / 'Contents/MacOS/achbit-host-web'),
                str(app / 'Contents/MacOS/achbit-kernel'), str(app), str(app)])
            self.assertIn('com.achbite.achbit.gui.achbit-host-web', commands[0])
            self.assertIn('com.achbite.achbit.gui.achbit-kernel', commands[1])
            self.assertTrue(all('--deep' not in call for call in commands[:-1]))
            self.assertIn('--verify', commands[-1])


class DedicatedMacosSigningTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix='achbit-dedicated-signing-')
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.profile_path = self.root / 'profile.json'
        self.password_file = self.root / 'password'
        self.password = 'fixture-only-password'
        self.password_file.write_text(self.password + '\n')
        self.password_file.chmod(0o600)
        self.fingerprint = 'A' * 40
        self.keychain = str(self.root / 'Development Signing.keychain-db')
        self.profile_path.write_text(json.dumps({
            'identity': self.fingerprint, 'keychain': self.keychain,
            'passwordFile': str(self.password_file),
        }))
        profile_patch = patch.object(macos_signing, 'SIGNING_PROFILE', self.profile_path)
        profile_patch.start()
        self.addCleanup(profile_patch.stop)
        environment = patch.dict(os.environ, {}, clear=True)
        environment.start()
        self.addCleanup(environment.stop)

    def test_dedicated_keychain_is_used_for_lookup_probe_and_every_owned_component(self):
        def execute(command, **kwargs):
            if command[:2] == ['security', '-i']:
                self.assertEqual(kwargs['input'],
                                 f'"unlock-keychain" "-p" "fixture-only-password" "{self.keychain}"\n')
                return Mock(returncode=0)
            return Mock(stdout=f'  1) {self.fingerprint} "Existing Development"\n')
        app = self.root / 'Achbit.app'
        write(app, 'Contents/Info.plist', macos_signing.plistlib.dumps({
            'CFBundleIdentifier': 'com.achbite.achbit.gui', 'CFBundleExecutable': 'Achbit'}))
        for name in ('Achbit', 'achbit-kernel', 'achbit-host-web'):
            write(app, 'Contents/MacOS/' + name, b'owned native binary')
        with patch.object(macos_signing.subprocess, 'run', side_effect=execute) as command:
            self.assertEqual(macos_signing.signing_identity(), self.fingerprint)
            macos_signing.check_private_key_access(self.fingerprint)
            macos_signing.sign_app(app, self.fingerprint, native_components=True)
        commands = [call.args[0] for call in command.call_args_list]
        self.assertIn(['security', 'find-identity', '-v', '-p', 'codesigning', self.keychain], commands)
        signed = [args for args in commands if '--sign' in args]
        self.assertEqual(len(signed), 4)  # probe, two helpers, enclosing app
        for args in signed:
            self.assertEqual(args[args.index('--keychain') + 1], self.keychain)
            self.assertEqual(args[args.index('--sign') + 1], self.fingerprint)
        self.assertTrue(all(self.password not in ' '.join(args) for args in commands))

    def test_interactive_arguments_preserve_quotes_and_backslashes_without_exposing_password(self):
        password = r'''fixture's \ path "quoted"'''
        keychain = str(self.root / r'''Signing's \ "quoted".keychain-db''')
        self.password_file.write_text(password + '\n')
        profile = {'identity': self.fingerprint, 'keychain': keychain,
                   'passwordFile': str(self.password_file)}
        expected = (r'''"unlock-keychain" "-p" "fixture's \\ path \"quoted\"" '''
                    + '"' + str(self.root) + r'''/Signing's \\ \"quoted\".keychain-db"''' + '\n')
        with patch.object(macos_signing.subprocess, 'run', return_value=Mock(returncode=0)) as command:
            self.assertEqual(macos_signing.prepare_signing_keychain(profile), keychain)
        command.assert_called_once()
        self.assertEqual(command.call_args.args[0], ['security', '-i'])
        self.assertEqual(command.call_args.kwargs['input'], expected)
        self.assertNotIn(password, ' '.join(command.call_args.args[0]))

    def test_interactive_arguments_reject_command_separators_before_system_commands(self):
        for separator in ('\0', '\r', '\n'):
            with self.subTest(separator=repr(separator)):
                profile = {'identity': self.fingerprint,
                           'keychain': self.keychain + separator + 'invalid',
                           'passwordFile': str(self.password_file)}
                with patch.object(macos_signing.subprocess, 'run') as command:
                    with self.assertRaises(ValueError):
                        macos_signing.prepare_signing_keychain(profile)
                command.assert_not_called()

    def test_explicit_identity_selector_overrides_profile_without_searching_other_keychains(self):
        other = 'B' * 40
        listing = f'  1) {self.fingerprint} "Original"\n  2) {other} "Explicit"\n'
        with patch.dict(os.environ, {'ACHBIT_MACOS_SIGN_IDENTITY': other}), \
                patch.object(macos_signing.subprocess, 'run', side_effect=[
                    Mock(returncode=0), Mock(stdout=listing)]) as command:
            self.assertEqual(macos_signing.signing_identity(), other)
        self.assertEqual(command.call_args.args[0][-1], self.keychain)

    def test_unlock_failure_stops_before_lookup_or_signing_and_redacts_password(self):
        failure = Mock(returncode=51, stderr=f'errSecAuthFailed {self.password}')
        with patch.object(macos_signing.subprocess, 'run', return_value=failure) as command:
            with self.assertRaisesRegex(ValueError, 'exit 51.*errSecAuthFailed') as raised:
                macos_signing.signing_identity()
        self.assertNotIn(self.password, str(raised.exception))
        self.assertEqual(command.call_count, 1)
        self.assertEqual(command.call_args.args[0], ['security', '-i'])

    def test_missing_password_file_does_not_fall_back_to_login(self):
        self.password_file.unlink()
        with patch.object(macos_signing.subprocess, 'run') as command:
            with self.assertRaises(FileNotFoundError):
                macos_signing.signing_identity()
        command.assert_not_called()

    def test_invalid_profile_stops_before_any_keychain_command(self):
        for content in ('{', '{}', json.dumps({
                'identity': self.fingerprint, 'keychain': 'relative.keychain-db',
                'passwordFile': str(self.password_file)})):
            with self.subTest(content=content):
                self.profile_path.write_text(content)
                with patch.object(macos_signing.subprocess, 'run') as command:
                    with self.assertRaises(ValueError):
                        macos_signing.signing_identity()
                command.assert_not_called()

    def test_absent_profile_keeps_default_keychain_lookup(self):
        self.profile_path.unlink()
        listing = f'  1) {self.fingerprint} "Achbit Local Development"\n'
        with patch.object(macos_signing.subprocess, 'run', return_value=Mock(stdout=listing)) as command:
            self.assertEqual(macos_signing.signing_identity(), self.fingerprint)
        command.assert_called_once_with(['security', 'find-identity', '-v', '-p', 'codesigning'],
                                        check=True, stdout=subprocess.PIPE, text=True)

    def test_directory_and_dangling_profile_stop_before_system_commands(self):
        self.profile_path.unlink()
        for kind, expected_error in (('directory', IsADirectoryError), ('dangling', FileNotFoundError)):
            with self.subTest(kind=kind):
                if kind == 'directory':
                    self.profile_path.mkdir()
                else:
                    self.profile_path.symlink_to(self.root / 'missing-profile')
                try:
                    with patch.object(macos_signing.subprocess, 'run') as command:
                        with self.assertRaises(expected_error):
                            macos_signing.signing_identity()
                    command.assert_not_called()
                finally:
                    if kind == 'directory':
                        self.profile_path.rmdir()
                    else:
                        self.profile_path.unlink()

    def test_setup_rejects_directory_and_dangling_profile_without_initializing_login(self):
        fixture_home = self.root / 'home'
        profile_path = fixture_home / 'Library/Application Support/Achbit-build/macos-signing.json'
        profile_path.parent.mkdir(parents=True)
        write(fixture_home, 'Library/Keychains/login.keychain-db', b'untouched login fixture')
        scripts = self.root / 'scripts'
        scripts.mkdir()
        for name in ('setup-macos-signing.sh', 'macos_signing.py'):
            shutil.copy2(ROOT / 'scripts' / name, scripts / name)
        commands = self.root / 'commands'
        commands.mkdir()
        write(commands, 'uname', b'#!/bin/sh\nprintf "Darwin\\n"\n')
        (commands / 'uname').chmod(0o755)
        (commands / 'python3').symlink_to(sys.executable)
        stub = '#!' + sys.executable + '\n' + r'''import sys
from pathlib import Path
with (Path(__file__).resolve().parents[1] / 'side-effects.log').open('a') as log:
    log.write(Path(__file__).name + '\n')
sys.exit(71)
'''
        for name in ('security', 'codesign', 'openssl'):
            write(commands, name, stub.encode())
            (commands / name).chmod(0o755)
        environment = {**os.environ, 'HOME': str(fixture_home),
                       'PATH': str(commands) + os.pathsep + os.defpath}
        for kind in ('directory', 'dangling'):
            with self.subTest(kind=kind):
                if kind == 'directory':
                    profile_path.mkdir()
                else:
                    profile_path.symlink_to(fixture_home / 'missing-profile')
                try:
                    result = subprocess.run(['/bin/bash', str(scripts / 'setup-macos-signing.sh')],
                                            env=environment, text=True, capture_output=True, timeout=10)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn('macOS signing preflight failed', result.stderr)
                    self.assertNotIn('Existing local signing profile is ready', result.stdout)
                    self.assertFalse((self.root / 'side-effects.log').exists())
                    self.assertEqual((fixture_home / 'Library/Keychains/login.keychain-db').read_bytes(),
                                     b'untouched login fixture')
                finally:
                    if kind == 'directory':
                        profile_path.rmdir()
                    else:
                        profile_path.unlink()

    def test_password_file_cannot_be_readable_by_other_users(self):
        self.password_file.chmod(0o644)
        with patch.object(macos_signing.subprocess, 'run') as command:
            with self.assertRaisesRegex(ValueError, 'mode 0600'):
                macos_signing.signing_identity()
        command.assert_not_called()



class PublicationTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix='achbit-publish-')
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.stage, self.destination = self.root / 'stage', self.root / 'portable'
        self.archive = self.root / 'runtime.tar.gz'
        write(self.stage, 'web-achbit-gui/index.html', b'current UI')
        write(self.stage, 'achbit-cli', b'current CLI')
        write(self.destination, 'web-achbit-gui/assets/obsolete.js', b'old chunk')
        write(self.destination, 'web/index.html', b'retired editor')
        write(self.destination, 'achbit-cli', b'previous CLI')
        write(self.stage, 'preinstalled/pdf/achbit-plugin-pdf', b'current plugin')
        write(self.destination, 'preinstalled/pdf/achbit-plugin-pdf', b'old plugin')
        write(self.destination, 'preinstalled/pdf/obsolete', b'old plugin file')
        write(self.destination, 'achbit-first-party-provider', b'legacy')
        write(self.destination, 'achbit-first-party-provider.exe', b'legacy')
        write(self.destination, 'config/settings.json', b'user settings')
        write(self.destination, 'runtime/session.sqlite3', b'user history')

    def test_runtime_update_preserves_user_data_and_existing_distribution_archive(self):
        expected = files(self.stage)
        self.archive.write_bytes(b'last distribution')
        package.publish(self.stage, self.destination)
        for name, data in expected.items():
            self.assertEqual((self.destination / name).read_bytes(), data)
        self.assertFalse((self.destination / 'preinstalled/pdf/obsolete').exists())
        self.assertFalse((self.destination / 'achbit-first-party-provider').exists())
        self.assertFalse((self.destination / 'achbit-first-party-provider.exe').exists())
        self.assertFalse((self.destination / 'web').exists())
        self.assertFalse((self.destination / 'web-achbit-gui/assets/obsolete.js').exists())
        self.assertEqual((self.destination / 'config/settings.json').read_bytes(), b'user settings')
        self.assertEqual((self.destination / 'runtime/session.sqlite3').read_bytes(), b'user history')
        self.assertEqual(self.archive.read_bytes(), b'last distribution')
        self.assertEqual({path.name for path in self.root.iterdir()}, {'stage', 'portable', 'runtime.tar.gz'})

    def test_failed_runtime_update_restores_previous_complete_runtime(self):
        before = files(self.destination)
        rename = Path.rename
        def fail_install(path, target):
            if path == self.stage / 'achbit-cli':
                raise OSError('destination busy')
            return rename(path, target)
        with patch.object(Path, 'rename', fail_install):
            with self.assertRaisesRegex(OSError, 'destination busy'):
                package.publish(self.stage, self.destination)
        self.assertEqual(files(self.destination), before)
        self.assertFalse(self.archive.exists())

    def test_daily_app_update_rejects_a_different_signer_before_replacement(self):
        write(self.stage, 'Achbit.app/Contents/MacOS/Achbit', b'current GUI')
        write(self.destination, 'Achbit.app/Contents/MacOS/Achbit', b'existing GUI')
        before = files(self.destination)
        with patch.object(package, 'signing_identity', return_value='selected-identity'), \
                patch.object(package, 'require_same_identity', side_effect=ValueError('different signing identity')) as same:
            with self.assertRaisesRegex(ValueError, 'different signing identity'):
                package.publish(self.stage, self.destination)
        same.assert_called_once_with(self.destination / 'Achbit.app', 'selected-identity')
        self.assertEqual(files(self.destination), before)

    def test_complete_publication_removes_obsolete_programs_and_archives_only_programs(self):
        expected = files(self.stage)
        package.publish(self.stage, self.destination, self.archive)
        for name, data in expected.items():
            self.assertEqual((self.destination / name).read_bytes(), data)
        self.assertFalse((self.destination / 'preinstalled/pdf/obsolete').exists())
        self.assertFalse((self.destination / 'achbit-first-party-provider').exists())
        self.assertFalse((self.destination / 'achbit-first-party-provider.exe').exists())
        self.assertFalse((self.destination / 'web').exists())
        self.assertFalse((self.destination / 'web-achbit-gui/assets/obsolete.js').exists())
        self.assertEqual((self.destination / 'config/settings.json').read_bytes(), b'user settings')
        self.assertEqual((self.destination / 'runtime/session.sqlite3').read_bytes(), b'user history')
        with tarfile.open(self.archive) as archive:
            actual = {str(Path(entry.name).relative_to(self.destination.name)): archive.extractfile(entry).read()
                      for entry in archive.getmembers() if entry.isfile()}
        self.assertEqual(actual, expected)

    def test_failed_publication_restores_previous_programs_and_archive(self):
        before = files(self.destination)
        self.archive.write_bytes(b'previous archive')
        rename = Path.rename
        def fail_install(path, target):
            if path.parent == self.stage:
                raise OSError('destination busy')
            return rename(path, target)
        with patch.object(Path, 'rename', fail_install):
            with self.assertRaisesRegex(OSError, 'destination busy'):
                package.publish(self.stage, self.destination, self.archive)
        self.assertEqual(files(self.destination), before)
        self.assertEqual(self.archive.read_bytes(), b'previous archive')

    def test_installer_publication_failure_restores_program_archive_and_installer(self):
        before = files(self.destination)
        self.archive.write_bytes(b'previous archive')
        output = self.root / 'Achbit-setup.exe'
        output.write_bytes(b'previous installer')
        source = self.root / 'transaction/Achbit-setup.exe'
        write(self.root, 'transaction/Achbit-setup.exe', b'current installer')
        replace = Path.replace
        def fail_installer(path, target):
            if path == source:
                raise OSError('installer destination busy')
            return replace(path, target)
        with patch.object(Path, 'replace', fail_installer):
            with self.assertRaisesRegex(OSError, 'installer destination busy'):
                package.publish(self.stage, self.destination, self.archive, source)
        self.assertEqual(files(self.destination), before)
        self.assertEqual(self.archive.read_bytes(), b'previous archive')
        self.assertEqual(output.read_bytes(), b'previous installer')
        package.publish(self.stage, self.destination, self.archive, source)
        self.assertEqual(output.read_bytes(), b'current installer')
        self.assertEqual((self.destination / 'runtime/session.sqlite3').read_bytes(), b'user history')

    def test_windows_publish_probes_only_images_it_will_replace(self):
        destination = self.root / 'win64'
        other = destination / 'user-tool.exe'
        added = destination / 'new-helper.dll'
        for image in (other, added):
            write(destination, image.name, b'original')
        write(self.stage, added.name, b'new')
        original_open = Path.open
        def locked(path, mode='r', *args, **kwargs):
            if mode == 'r+b' and path in (other, added):
                raise PermissionError(13, 'fixture access denied', str(path))
            return original_open(path, mode, *args, **kwargs)
        with patch.object(Path, 'open', locked):
            package.check_windows_publish(destination)  # Before assembly: only known program images.
            with self.assertRaises(package.WindowsPublishBlocked) as failed:
                package.publish(self.stage, destination, self.archive)
            self.assertEqual(failed.exception.filename, str(added))
            self.assertEqual(failed.exception.errno, 13)
            self.assertFalse(self.archive.exists())
            self.assertEqual(added.read_bytes(), b'original')
            (self.stage / added.name).unlink()  # Now neither mapped image belongs to the package.
            package.publish(self.stage, destination)
        self.assertEqual(other.read_bytes(), b'original')
        self.assertEqual(added.read_bytes(), b'original')

    @unittest.skipUnless(sys.platform == 'linux', 'mapped image fixture requires Linux')
    def test_mapped_windows_images_are_rejected_before_program_replacement(self):
        destination = self.root / 'win64'
        for name in ['node/bin/node.exe', 'achbit-kernel.exe']:
            binary = destination / name
            binary.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(shutil.which('sleep'), binary)
            process = subprocess.Popen([str(binary), '30'])
            try:
                deadline = time.monotonic() + 5
                while Path(f'/proc/{process.pid}/exe').resolve() != binary:
                    if time.monotonic() >= deadline:
                        self.fail('owned process did not start')
                    time.sleep(0.01)
                before = files(destination)
                with self.assertRaises(package.WindowsPublishBlocked) as failed:
                    package.publish(self.stage, destination, self.archive)
                self.assertEqual(failed.exception.filename, str(binary))
                for kind in ('normal', 'debug'):
                    result = subprocess.run([sys.executable, package.__file__, 'check-windows-publish', str(destination)],
                                            env={**os.environ, 'ACHBIT_BUILD_KIND': kind, 'ACHBIT_DEV_LANGUAGE': 'en-US'},
                                            capture_output=True, text=True, timeout=10)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(str(binary), result.stderr)
                    self.assertNotIn('Traceback', result.stderr)
                    self.assertIn('ACHBIT_OUTPUT_DIR' if kind == 'normal' else 'bin/debug', result.stderr)
                    if kind == 'debug':
                        self.assertNotIn('ACHBIT_OUTPUT_DIR', result.stderr)
                self.assertEqual(files(destination), before)
                self.assertFalse(self.archive.exists())
            finally:
                process.terminate()
                process.wait(timeout=5)


class InstallerTests(unittest.TestCase):

    def test_stale_windows_uninstall_only_affects_its_program_directory(self):
        # This is an NSIS ownership boundary. Track the actual nesting of the uninstall instructions.
        script = (ROOT / 'scripts/installers/windows.nsi').read_text()
        section = script.split('Section "Uninstall"', 1)[1].split('SectionEnd', 1)[0]
        guards, shared, local = [], [], []
        for instruction in map(str.strip, section.splitlines()):
            if instruction.startswith('${If}'):
                guards.append(instruction)
            elif instruction == '${EndIf}':
                guards.pop()
            elif instruction.startswith(('ExecWait ', 'System::Call ', 'DeleteRegKey ', 'DeleteRegValue ', 'Delete ', 'RMDir ', '!include ')):
                group = shared if '${If} $R7 == $INSTDIR' in guards else local
                group.append(instruction)
        self.assertEqual(local, ['!include "${UNINSTALL_FILES}"', 'Delete "$INSTDIR\\Uninstall.exe"', 'RMDir "$INSTDIR"'])
        self.assertTrue(any('--workspace-sandbox-reset' in instruction for instruction in shared))
        self.assertTrue(any('windows-environment.ps1' in instruction for instruction in shared))
        # A portable package can still own a PATH entry under Software\Achbit\PortableCommandPath.
        self.assertEqual([line for line in shared if line.startswith('DeleteReg') and r'"Software\Achbit' in line], [
            r'DeleteRegValue HKCU "Software\Achbit" "InstallDir"',
            r'DeleteRegValue HKCU "Software\Achbit" "CommandPath"',
            r'DeleteRegKey /ifempty HKCU "Software\Achbit"',
        ])

    def test_macos_payload_installs_cli_against_the_same_app_resources(self):
        with tempfile.TemporaryDirectory(prefix='achbit-pkg-') as directory:
            root = Path(directory) / 'fixture with spaces'
            root.mkdir()
            stage = root / 'stage'
            stub = b"""#!/bin/sh
exec "$ACHBIT_TEST_PYTHON" -c 'import json,os,sys; print(json.dumps({"argv":sys.argv[1:],"runtime":os.environ.get("ACHBIT_RUNTIME_DIR"),"kernel":os.environ.get("ACHBIT_KERNEL_BIN"),"user":os.environ.get("ACHBIT_USER_ROOT")})); sys.exit(23)' "$@"
"""
            write(stage, 'Achbit.app/Contents/MacOS/achbit-cli', stub)
            (stage / 'Achbit.app/Contents/MacOS/achbit-cli').chmod(0o755)
            write(stage, 'Achbit.app/Contents/Resources/node/bin/node', stub)
            (stage / 'Achbit.app/Contents/Resources/node/bin/node').chmod(0o755)
            write(stage, 'Achbit.app/Contents/Resources/session-core/dist/index.js', b'Session')
            write(stage, 'Achbit.app/Contents/Helpers/Achbit Computer Use.app/Contents/MacOS/Achbit-Computer-Use', b'Computer Use')
            def inspect(command, **kwargs):
                if command[0] == 'productbuild':
                    import xml.etree.ElementTree as ET
                    distribution = ET.parse(command[command.index('--distribution') + 1]).getroot()
                    close = distribution.findall("./pkg-ref[@id='com.achbite.achbit']/must-close/app")
                    self.assertEqual([app.get('id') for app in close], ['com.achbite.achbit.gui'])
                    self.assertEqual(distribution.find('domains').attrib, {
                        'enable_anywhere': 'false', 'enable_currentUserHome': 'true', 'enable_localSystem': 'false'})
                    return subprocess.CompletedProcess(command, 0)
                self.assertEqual(command[0], 'pkgbuild')
                payload = Path(command[command.index('--root') + 1])
                app = payload / 'Applications/Achbit.app'
                self.assertEqual((app / 'Contents/MacOS/achbit-cli').read_bytes(), stub)
                self.assertEqual((app / 'Contents/Helpers/Achbit Computer Use.app/Contents/MacOS/Achbit-Computer-Use').read_bytes(), b'Computer Use')
                arguments = ['--session', 'session:launcher', 'argument with spaces', 'literal "$HOME"', '']
                for name in ('achbit', 'achbit-tui'):
                    launcher = (payload / '.local/bin' / name).read_text()
                    # Relocate only the installation root; execute the remaining launcher unchanged.
                    install_root = '$HOME/Applications/Achbit.app'
                    self.assertIn(install_root, launcher, 'Cannot safely relocate the installer fixture')
                    relocated = root / name
                    relocated.write_text(launcher.replace(install_root, str(app)))
                    expected_args = ([str(app / 'Contents/Resources/tui/window.mjs')]
                                     if name == 'achbit-tui' else []) + arguments
                    for user_root in (None, str(root / 'independent user data')):
                        environment = {**os.environ, 'ACHBIT_TEST_PYTHON': sys.executable,
                                       'ACHBIT_RUNTIME_DIR': 'stale-runtime', 'ACHBIT_KERNEL_BIN': 'stale-kernel'}
                        environment.pop('ACHBIT_USER_ROOT', None)
                        if user_root is not None:
                            environment['ACHBIT_USER_ROOT'] = user_root
                        launched = subprocess.run(['sh', str(relocated), *arguments], env=environment,
                                                  capture_output=True, text=True, timeout=10)
                        self.assertEqual(launched.returncode, 23, launched.stdout + launched.stderr)
                        observed = json.loads(launched.stdout)
                        self.assertEqual(observed['argv'], expected_args)
                        self.assertEqual(observed['runtime'], str(app / 'Contents/Resources'))
                        self.assertEqual(observed['kernel'], str(app / 'Contents/MacOS/achbit-kernel'))
                        self.assertEqual(observed['user'], user_root)
                self.assertFalse((payload / 'Users').exists())
                return subprocess.CompletedProcess(command, 0)
            # Patch only the packager's module reference, so the launcher uses real subprocess.run.
            with patch.object(installers, 'subprocess') as packager:
                packager.run.side_effect = inspect
                installers.macos(stage, root / 'Achbit.pkg', '0.6.2')
                self.assertEqual(packager.run.call_count, 2)

    def test_macos_helper_update_commits_only_a_verified_parent_app(self):
        import computer_use_package
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / 'package/Achbit.app'
            helper = Path('Contents/Helpers') / computer_use_package.APP_NAME
            write(app / helper, 'payload', b'old helper')
            write(app, 'Contents/_CodeSignature/CodeResources', b'old seal')
            write(app, 'Contents/MacOS/Achbit', b'old signed executable')
            before = files(app)
            def assemble(root, native, destination, identity):
                result = destination / computer_use_package.APP_NAME
                write(result, 'payload', b'new helper')
                return result
            def fail_parent(parent, identity):
                write(parent, 'Contents/_CodeSignature/CodeResources', b'partially changed seal')
                write(parent, 'Contents/MacOS/Achbit', b'partially changed signature')
                raise OSError('parent signing failed')
            with patch.object(computer_use_package, 'assemble', side_effect=assemble), \
                    patch.object(computer_use_package, 'require_same_identity'), \
                    patch.object(computer_use_package, 'signing_identity', return_value='fixture'):
                with patch.object(computer_use_package, 'sign_app', side_effect=fail_parent):
                    with self.assertRaisesRegex(OSError, 'parent signing failed'):
                        computer_use_package.update(root, root, app.parent)
                self.assertEqual(files(app), before)
                with patch.object(computer_use_package, 'sign_app'):
                    computer_use_package.update(root, root, app.parent)
                self.assertEqual((app / helper / 'payload').read_bytes(), b'new helper')
                self.assertEqual(list(app.parent.iterdir()), [app])

    def test_windows_computer_use_update_renames_the_running_image_aside(self):
        import computer_use_package
        with tempfile.TemporaryDirectory(prefix='achbit-cu-update-') as directory:
            root = Path(directory)
            native = root / 'native.exe'
            native.write_bytes(b'new executor')
            destination = root / 'win64'
            write(destination, computer_use_package.WINDOWS_EXECUTABLE, b'old executor')
            stale = destination / (computer_use_package.WINDOWS_RETIRED + '1')
            stale.write_bytes(b'no longer mapped')
            computer_use_package.update_windows(native, destination, strip=None)
            self.assertEqual((destination / computer_use_package.WINDOWS_EXECUTABLE).read_bytes(), b'new executor')
            retired = list(destination.glob(computer_use_package.WINDOWS_RETIRED + '*'))
            self.assertEqual([path.read_bytes() for path in retired], [b'old executor'])
            self.assertFalse(stale.exists())
            self.assertFalse(any(path.name.endswith('.new') for path in destination.iterdir()))

    def test_windows_setup_compiles_from_current_runtime(self):
        with tempfile.TemporaryDirectory(prefix='achbit-nsis-') as directory:
            root = Path(directory)
            stage = root / 'stage'
            write(stage, 'Achbit.exe', b'disposable native compiler output')
            write(stage, 'libexec/windows-environment.ps1', b'exit 0')
            output = root / 'Achbit-setup.exe'
            profile = root / 'test identity'
            windows_signing.initialize(profile)
            with patch.dict(os.environ, {windows_signing.PROFILE_ENV: str(profile), 'ACHBIT_WINDOWS_TIMESTAMP_URL': ''}):
                installers.windows(stage, output, '0.6.2')
            self.assertEqual(output.read_bytes()[:2], b'MZ')
            subprocess.run(['osslsigncode', 'verify', '-CAfile', profile / 'publisher.crt', '-in', output],
                           check=True, capture_output=True)

            previous = output.read_bytes()
            (profile / 'password').write_text('wrong-passphrase')
            with patch.dict(os.environ, {windows_signing.PROFILE_ENV: str(profile), 'ACHBIT_WINDOWS_TIMESTAMP_URL': ''}):
                with self.assertRaises(subprocess.CalledProcessError):
                    installers.windows(stage, output, '0.6.2')
            self.assertEqual(output.read_bytes(), previous)


class WindowsSigningTests(unittest.TestCase):
    def test_portable_identity_signs_owned_executables_before_zip(self):
        with tempfile.TemporaryDirectory(prefix='achbit-windows-signing-') as temporary:
            root = Path(temporary)
            profile, restored = root / 'first host', root / 'second host'
            windows_signing.initialize(profile)
            certificate = (profile / 'publisher.crt').read_bytes()
            windows_signing.initialize(profile)
            self.assertEqual((profile / 'publisher.crt').read_bytes(), certificate)
            shutil.copytree(profile, restored)
            stage, native, shared = root / 'stage', root / 'native', root / 'shared'
            native.mkdir()
            shared.mkdir()
            pe = root / 'upstream.exe'
            subprocess.run(['x86_64-w64-mingw32-gcc', '-x', 'c', '-', '-o', pe],
                           input=b'int main(void) { return 0; }', check=True)
            sources = ('Achbit', 'achbit-cli', 'achbit-tui', 'achbit-kernel-daemon', 'achbit-host-web',
                       'Achbit-Computer-Use')
            for source in sources:
                shutil.copy2(pe, native / (source + '.exe'))
            write(root, 'license', b'Third-party license')
            write(root, 'git-build/bin/git.exe', pe.read_bytes())
            write(root, 'git-build/source/Git-COPYING', b'Source fixture')
            args = SimpleNamespace(root=ROOT, stage=stage, platform='win64', native=native, shared=shared,
                                   node=pe, node_license=root / 'license', webview_loader=pe, workspace_git=root / 'git-build',
                                   workspace_msys2=None)
            with patch.dict(os.environ, {windows_signing.PROFILE_ENV: str(restored), 'ACHBIT_BUILD_KIND': 'normal',
                                         'ACHBIT_BUILD_TIME': 'fixture', 'ACHBIT_WINDOWS_TIMESTAMP_URL': ''}):
                package.assemble(args, windows_signing.build_identity(required=True))
            expected = {(name if name != 'achbit-kernel-daemon' else 'achbit-kernel') + '.exe' for name in sources}
            self.assertEqual({p.name for p in stage.glob('*.exe')}, expected)
            expected.add('libexec/workspace-git/bin/git.exe')
            for name in expected:
                subprocess.run(['osslsigncode', 'verify', '-CAfile', profile / 'publisher.crt', '-in', stage / name],
                               check=True, capture_output=True)
            for name in ('node/bin/node.exe', 'WebView2Loader.dll'):
                self.assertEqual((stage / name).read_bytes(), pe.read_bytes())
            archive = root / 'windows.zip'
            package.publish(stage, root / 'win64', archive)
            with zipfile.ZipFile(archive) as packaged:
                for name in expected:
                    self.assertEqual(packaged.read('win64/' + name), (root / 'win64' / name).read_bytes())
                profile_names = {p.name for p in profile.iterdir()}
                self.assertFalse({Path(name).name for name in packaged.namelist()} & profile_names)

    def test_explicit_missing_identity_and_checkout_destination_fail(self):
        with tempfile.TemporaryDirectory() as temporary:
            missing = Path(temporary) / 'missing'
            with patch.dict(os.environ, {windows_signing.PROFILE_ENV: str(missing)}):
                with self.assertRaisesRegex(ValueError, 'Missing Windows signing file'):
                    windows_signing.build_identity()
                self.assertFalse(missing.exists())
            with self.assertRaisesRegex(ValueError, 'outside the checkout'):
                windows_signing.initialize(ROOT / 'bin' / 'forbidden-windows-signing-test')


if __name__ == '__main__':
    unittest.main()
