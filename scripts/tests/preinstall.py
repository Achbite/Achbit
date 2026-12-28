"""Check desktop staging with ephemeral signing keys and inert ARM64 fixtures."""
import base64
import json
import os
from pathlib import Path
import runpy
import shlex
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import preinstall
import native_plugins

DEV = runpy.run_path(str(SCRIPTS / 'dev-preinstall.py'))


class DesktopPreinstall(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.output = root / 'dev inputs'
        self.bundle = self.output / 'bundle'
        self.destination = root / 'resources' / 'preinstalled'
        self.destination.parent.mkdir()
        env = patch.dict(os.environ, dict(PATH=os.environ['PATH']), clear=True)
        env.start()
        self.addCleanup(env.stop)
        self.rows = native_plugins.contracts()
        self.programs = {}
        versions = {key: version for key, (_, version) in DEV['plugin_crates']().items()}
        for slug, row in self.rows.items():
            entry = row['entry']
            data = b'\x7fELF\x02\x01' + bytes(12) + b'\xb7\x00' + f'{entry} {versions[entry]}\n'.encode()
            if slug == 'documents':
                source = SCRIPTS.parent / 'skills/achbit-documents'
                data += b'\x00'.join(path.read_bytes() for path in source.rglob('*') if path.is_file())
            (root / entry).write_bytes(data)
            self.programs[slug] = data
        package = DEV['PACK']['package']
        with patch.dict(package.__globals__, glibc_floor=lambda _: [2, 28]), \
                patch.object(os, 'confstr', return_value='glibc 2.36'):
            DEV['prepare'](root, self.output)
        for line in (self.output / 'preinstall.env').read_text().splitlines():
            command, assignment = shlex.split(line)
            self.assertEqual(command, 'export')
            key, value = assignment.split('=', 1)
            os.environ[key] = value
        self.inventory = json.loads((self.bundle / 'preinstall.json').read_bytes())

    def test_disabling_every_individual_plugin_leaves_no_host_pin(self):
        flags = {native_plugins.flag(name): '0' for name in self.rows}
        with patch.dict(os.environ, flags):
            self.assertTrue(os.environ['ACHBIT_PREINSTALL_SHA256'])
            subprocess.run([sys.executable, SCRIPTS / 'native_plugins.py', sys.executable, '-c',
                            "import os; assert 'ACHBIT_PREINSTALL_SHA256' not in os.environ"], check=True)

    def test_omission_removes_executable_and_related_guide_from_output(self):
        with patch.dict(os.environ, ACHBIT_BUNDLED_DOCUMENTS='0'):
            digest = preinstall.digest()
            self.assertNotEqual(digest, os.environ['ACHBIT_PREINSTALL_SHA256'])
            os.environ['ACHBIT_PREINSTALL_SHA256'] = digest
            preinstall.install(self.destination)
        info = json.loads((self.destination / 'preinstall.json').read_bytes())
        self.assertEqual(set(info['plugins']), {'pdf', 'arxiv', 'github'})
        self.assertEqual(info['guide'], {})
        self.assertFalse((self.destination / 'documents').exists())

    def test_stages_only_verified_programs_and_declared_guides(self):
        self.assertFalse(list(self.output.rglob('*.pem')))
        self.assertEqual(Path(os.environ['ACHBIT_PREINSTALL_DIR']), self.bundle)
        with self.assertRaisesRegex(ValueError, 'already configured'):
            DEV['prepare'](self.output.parent, self.output.parent / 'another')
        receipt = preinstall.install(self.destination)
        data = (self.destination / 'preinstall.json').read_bytes()
        self.assertEqual(receipt, preinstall.sha(data))
        self.assertEqual(receipt, os.environ['ACHBIT_PREINSTALL_SHA256'])
        metadata = json.loads(data)
        self.assertEqual(metadata['indexSha256'], preinstall.sha((self.destination / 'plugins.json').read_bytes()))
        self.assertEqual(set(metadata['plugins']), {'pdf', 'arxiv', 'documents', 'github'})
        releases = json.loads((self.bundle / 'plugins.json').read_bytes())['payload']['plugins']
        for slug, row in self.rows.items():
            path = self.destination / slug / row['entry']
            self.assertEqual(path.read_bytes(), self.programs[slug])
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o555)
            expected = next(plugin for plugin in releases if plugin['id'] == row['id'])
            self.assertEqual(metadata['plugins'][slug], expected['versions'][0])
        self.assertEqual(len(metadata['guide']), 12)
        for name, digest in metadata['guide'].items():
            guide = (self.destination / 'documents/guide' / name).read_bytes()
            self.assertEqual(guide, (SCRIPTS.parent / 'skills/achbit-documents' / name).read_bytes())
            self.assertEqual(digest, preinstall.sha(guide))
        self.assertEqual(len([p for p in self.destination.rglob('*') if p.is_file()]), 2 + 4 + 12)
        with self.assertRaises(FileExistsError):
            preinstall.install(self.destination)

    def test_local_export_cannot_feed_production_or_replace_concurrent_output(self):
        with patch.dict(os.environ, ACHBIT_DEV_PREINSTALL=''), self.assertRaisesRegex(ValueError, 'production'):
            preinstall.digest()
        publish = preinstall.publish_directory

        def concurrent(stage, target):
            target.mkdir()
            publish(stage, target)

        with patch.object(preinstall, 'publish_directory', concurrent), self.assertRaises(FileExistsError):
            preinstall.install(self.destination)
        self.assertEqual(list(self.destination.iterdir()), [])
        self.assertEqual(list(self.destination.parent.iterdir()), [self.destination])

    def test_staging_rejects_changed_pin_and_corrupt_zip_atomically(self):
        with patch.dict(os.environ, ACHBIT_PREINSTALL_SHA256='0'*64), self.assertRaisesRegex(ValueError, 'Host build'):
            preinstall.install(self.destination)
        archive = self.bundle / self.inventory['plugins'][-1]['file']
        archive.write_bytes(archive.read_bytes()[::-1])
        with self.assertRaisesRegex(ValueError, 'ZIP differs'):
            preinstall.install(self.destination)
        self.assertEqual(list(self.destination.parent.iterdir()), [])

    def test_forged_catalog_and_missing_members(self):
        inventory = self.bundle / 'preinstall.json'
        inventory.write_text(json.dumps(dict(self.inventory, plugins=self.inventory['plugins'][:-1])))
        with self.assertRaisesRegex(ValueError, 'exactly once'):
            preinstall.digest()
        index = self.bundle / 'plugins.json'
        envelope = json.loads(index.read_bytes())
        envelope['payload']['revision'] += 1
        data = preinstall.encode(envelope)
        index.write_bytes(data)
        self.inventory.update(indexSha256=preinstall.sha(data))
        inventory.write_text(json.dumps(self.inventory))
        with self.assertRaisesRegex(ValueError, 'signature'):
            preinstall.digest()

    def test_second_revision_requires_signed_history_and_retains_withdrawals(self):
        root = self.output.parent
        key = root / 'test-signing-key'
        public = DEV['public_key'](key)
        previous = json.loads((self.bundle / 'plugins.json').read_bytes())['payload']
        current = dict(previous, revision=2)
        sign = DEV['PACK']['sign']
        old_data = sign(dict(previous, revoked=[self.inventory['plugins'][0]['sha256']]), key).encode()
        new_data = sign(current, key).encode()
        with patch.dict(os.environ, ACHBIT_MARKET_PUBLIC_KEY=public):
            self.inventory.update(previousSha256=preinstall.sha(old_data), indexSha256=preinstall.sha(new_data),
                                  revision=2, pluginKeyFingerprints=native_plugins.fingerprints())
            (self.bundle / 'preinstall.json').write_text(json.dumps(self.inventory))
            (self.bundle / 'plugins.json').write_bytes(new_data)
            with self.assertRaises(FileNotFoundError):
                preinstall.digest()
            (self.bundle / 'previous.json').write_bytes(old_data)
            with self.assertRaisesRegex(ValueError, 'history'):
                preinstall.digest()
            current['revoked'] = [self.inventory['plugins'][0]['sha256']]
            new_data = sign(current, key).encode()
            self.inventory.update(indexSha256=preinstall.sha(new_data))
            (self.bundle / 'preinstall.json').write_text(json.dumps(self.inventory))
            (self.bundle / 'plugins.json').write_bytes(new_data)
            with self.assertRaisesRegex(ValueError, 'withdrawn'):
                preinstall.digest()

    def test_inventory_cannot_pin_an_older_release_in_the_same_index(self):
        plugin = 'achbit-pdf'
        rows = {}
        for version in ('1.1.0', '1.10.0', '2.0.0'):
            rows[(plugin, 'linux-arm64', version)] = dict(
                version=version, sha256=version, manifest=json.dumps(dict(payload=dict(expiresAt=100, minGlibc=[2, 28]))))
        with self.assertRaisesRegex(ValueError, 'reviewed selection'):
            preinstall.select_release(plugin, rows, set(), dict(version='1.1.0'), [2, 28], 10)
        selected = preinstall.select_release(plugin, rows, {'2.0.0'}, dict(version='1.10.0'), [2, 28], 10)
        self.assertEqual(selected['version'], '1.10.0')

    def test_guide_must_match_embedded_bytes(self):
        frame = b'\0Achbit.Documents.v1/SKILL.md\0'
        self.assertEqual(preinstall.guide_bytes(frame + b'Guide for another release\0', 'SKILL.md'),
                         b'Guide for another release')
        for body in (b'\0', b'No trailer', b'\xff\0', b'repeated' + frame):
            with self.subTest(body=body), self.assertRaises(ValueError):
                preinstall.guide_bytes(frame + body, 'SKILL.md')
        with self.assertRaisesRegex(ValueError, 'exact source resource'):
            preinstall.guides(b'unrelated content', None)


class LocalDesktopBuild(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.env = dict(PATH=str(self.root) + os.pathsep + os.environ['PATH'], CARGO_TARGET_DIR=str(self.root))
        for name, body in [('cargo', 'echo "$@" >> "$CARGO_TARGET_DIR/commands"'),
                           ('readelf', 'echo GLIBC_2.28')]:
            command = self.root / name
            command.write_text('#!/bin/sh\n' + body + '\n')
            command.chmod(0o755)

    def build(self, target, **settings):
        return subprocess.run(['bash', '-euc', '''
            source scripts/build-readers.sh
            achbit_development_preinstall "$1" "$CARGO_TARGET_DIR" cargo "$CARGO_TARGET_DIR"
            achbit_build_host python3 -c 'import os; print(os.environ.get("ACHBIT_PREINSTALL_SHA256", "none"))'
            if [[ -n "${ACHBIT_PREINSTALL_SHA256:-}" ]]; then
                python3 -ISB scripts/preinstall.py --target "$1" --out "$CARGO_TARGET_DIR/preinstalled"
            fi
        ''', 'test', target], env=dict(self.env, **settings), cwd=SCRIPTS.parent, text=True, capture_output=True)

    def test_mac_development_backend_verifies_openssl_and_rejects_changed_metadata(self):
        key = self.root / 'private.pem'
        payload = dict(id='development')
        with patch.dict(os.environ, self.env, ACHBIT_DEV_PREINSTALL='1', clear=True):
            with patch.object(sys, 'platform', 'darwin'):
                public = base64.b64decode(DEV['public_key'](key))
                envelope = DEV['PACK']['sign'](payload, key)
            self.assertEqual(preinstall.signed(envelope.encode(), public), payload)
            signed = DEV['PACK']['sign'](payload, key)
            with patch.object(sys, 'platform', 'darwin'):
                self.assertEqual(preinstall.signed(signed.encode(), public), payload)
                with self.assertRaisesRegex(ValueError, 'Invalid signature'):
                    preinstall.signed(signed.replace('development', 'forged').encode(), public)

    def test_local_baseline_binds_requested_target_and_cannot_supply_distribution(self):
        headers = {'linux-arm64': b'\x7fELF\x02\x01' + bytes(12) + b'\xb7\x00',
                   'macos-arm64': b'\xcf\xfa\xed\xfe\x0c\x00\x00\x01',
                   'windows-x64': b'MZ' + bytes(58) + b'\x40\0\0\0PE\0\0\x64\x86'}
        for target, header in headers.items():
            with self.subTest(target=target):
                work = self.root / target
                work.mkdir()
                suffix = '.exe' if target == 'windows-x64' else ''
                for row in native_plugins.contracts().values():
                    entry = row['entry']
                    _, version = DEV['plugin_crates']()[entry]
                    data = header + f"{entry} {version}\n".encode()
                    if row['slug'] == 'documents':
                        source = SCRIPTS.parent / 'skills/achbit-documents'
                        data += b'\0'.join(path.read_bytes() for path in source.rglob('*') if path.is_file())
                    (work / (entry + suffix)).write_bytes(data)
                result = self.build(target, CARGO_TARGET_DIR=str(work))
                self.assertEqual(result.returncode, 0, result.stderr)
                files = work / 'preinstalled'
                metadata = (files / 'preinstall.json').read_bytes()
                self.assertEqual(result.stdout.splitlines()[-2:], [preinstall.sha(metadata)] * 2)
                receipt = json.loads(metadata)
                expected = {'pdf', 'arxiv', 'documents'}
                if target == 'linux-arm64':
                    expected.add('github')
                self.assertEqual(set(receipt['plugins']), expected)
                self.assertEqual(receipt['target'], target)
                self.assertTrue((files / 'pdf' / ('achbit-plugin-pdf' + suffix)).is_file())
                self.assertEqual(len(receipt['guide']), 12)
                commands = (work / 'commands').read_text().splitlines()
                self.assertEqual(len(commands), len(expected))
                for build in commands:
                    self.assertIn('--locked', build)
                    self.assertIn('--release', build)
                    self.assertEqual('--target x86_64-pc-windows-gnu' in build, target == 'windows-x64')
                self.assertFalse(list(work.rglob('*.pem')))
                settings = {}
                for line in (work / 'desktop/preinstall.env').read_text().splitlines():
                    key, value = shlex.split(line)[1].split('=', 1)
                    settings[key] = value
                with patch.dict(os.environ, self.env, **settings, clear=True):
                    del os.environ['ACHBIT_DEV_PREINSTALL']
                    with self.assertRaisesRegex(ValueError, 'production|distribution'):
                        preinstall.digest(target)

    def test_no_silent_fallback_for_incomplete_signed_input_or_wrong_binary(self):
        for key in (*native_plugins.KEY_NAMES, 'ACHBIT_PREINSTALL_SHA256', 'ACHBIT_PREINSTALL_DIR'):
            with self.subTest(key=key):
                result = self.build('linux-arm64', **{key: 'broken'})
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse((self.root / 'commands').exists())
        minimal = self.build('linux-arm64', ACHBIT_BUNDLED_PLUGINS='none')
        self.assertEqual(minimal.returncode, 0, minimal.stderr)
        self.assertEqual(minimal.stdout.strip(), 'none')
        flags = {native_plugins.flag(slug): '0' for slug in native_plugins.contracts()}
        empty = self.build('linux-arm64', **flags)
        self.assertEqual(empty.returncode, 0, empty.stderr)
        self.assertEqual(empty.stdout.strip(), 'none')
        self.assertFalse((self.root / 'commands').exists())
        self.assertNotEqual(self.build('linux-arm64').returncode, 0)
        entry = native_plugins.contracts()['pdf']['entry']
        _, version = DEV['plugin_crates']()[entry]
        (self.root / entry).write_bytes(b'\xcf\xfa\xed\xfe\x0c\0\0\x01' + f'{entry} {version}\n'.encode())
        self.assertIn('requires linux-arm64, got macos-arm64', self.build('linux-arm64').stderr)
        self.assertIn('unsupported', self.build('macos-arm64', ACHBIT_BUNDLED_GITHUB='1').stderr)
        self.assertFalse((self.root / 'preinstalled').exists())


if __name__ == '__main__':
    unittest.main()
