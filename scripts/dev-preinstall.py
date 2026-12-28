"""Create isolated, development-only desktop inputs from locally built plugins.

Run before compiling the development Host. No marketplace checkout, production
keys or execution of the supplied programs is needed.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import runpy
import shlex
import subprocess
import sys
import tempfile
import time

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
import native_plugins
import preinstall

PACK = runpy.run_path(str(SCRIPTS / 'package-native.py'))


def public_key(path):
    public = native_plugins.mac_development_crypto('keypair', path)
    if public is None:
        subprocess.run(['openssl', 'genpkey', '-algorithm', 'ED25519', '-out', str(path)], check=True)
        public = subprocess.check_output(['openssl', 'pkey', '-in', str(path), '-pubout', '-outform', 'DER'])
    return base64.b64encode(public[-32:]).decode('ascii')


def plugin_crates():
    # Use the same crate identities as Cargo without running metadata hooks.
    crates = {}
    for path in (SCRIPTS.parent / 'plugins').glob('*/Cargo.toml'):
        package = re.search(r'^\[package\]\s*(.*?)(?=^\[|\Z)', path.read_text(encoding='utf-8'), re.M | re.S)
        if package:
            values = dict(re.findall(r'^(name|version)\s*=\s*"([^"]+)"', package[1], re.M))
            if 'name' in values and 'version' in values:
                if values['name'] in crates:
                    raise ValueError('Duplicate plugin crate name')
                crates[values['name']] = (path, values['version'])
    return crates


def prepare(bin_dir, output, target=preinstall.TARGET, cargo=None):
    if any(name in os.environ for name in (*native_plugins.KEY_NAMES, 'ACHBIT_PREINSTALL_DIR',
            'ACHBIT_PREINSTALL_SHA256', 'ACHBIT_DEV_PREINSTALL', 'ACHBIT_PREINSTALL_ALLOW_LOOPBACK')):
        raise ValueError('A signed preinstall or public key is already configured')
    if os.path.lexists(output):
        raise FileExistsError(f'Use a new development output directory: {output}')
    crates = plugin_crates()
    os.environ['ACHBIT_DEV_PREINSTALL'] = '1'
    contracts = preinstall.desktop_contracts(target)
    settings = {}
    for slug in native_plugins.bundled().keys() - contracts.keys():
        name = native_plugins.flag(slug)
        if name in os.environ:
            raise ValueError(f'{name}=1 is unsupported on {target}')
        print(f'[build] Omitting {slug} on {target}: required isolation is unavailable.', file=sys.stderr)
        settings[name] = '0'
    os.environ.update(settings)
    if cargo:
        cross = ['--target', 'x86_64-pc-windows-gnu'] if target == 'windows-x64' else []
        for row in contracts.values():
            manifest, _ = crates[Path(row['entry']).stem]
            subprocess.run([cargo, 'build', '--release', '--locked', '--manifest-path', manifest,
                            '--target-dir', os.environ['CARGO_TARGET_DIR'], *cross], check=True)
    now = int(time.time())
    glibc = None
    if target.startswith('linux-'):
        glibc = [int(n) for n in os.confstr('CS_GNU_LIBC_VERSION').split()[1].split('.')]
    with tempfile.TemporaryDirectory() as private, tempfile.TemporaryDirectory(dir=output.parent) as stage:
        market, publisher = Path(private) / 'market.pem', Path(private) / 'publisher.pem'
        root = Path(stage) / 'dev'
        bundle = root / 'bundle'
        keys = dict(ACHBIT_MARKET_PUBLIC_KEY=public_key(market), ACHBIT_NATIVE_PUBLIC_KEY=public_key(publisher))
        os.environ.update(keys, ACHBIT_PREINSTALL_DIR=str(bundle))
        index = dict(schemaVersion=2, revision=1, issuedAt=now, expiresAt=now+7*86400, revoked=[], plugins=[])
        inventory = dict(target=target, revision=1, expiresAt=index['expiresAt'], glibc=glibc,
                         previousSha256=None, pluginKeyFingerprints=native_plugins.fingerprints(), plugins=[])
        for slug, contract in contracts.items():
            entry = contract['entry']
            program = bin_dir / entry
            if program.is_symlink() or not program.is_file():
                raise ValueError(f'Expected a local Release executable at {program}')
            # The all-zero commit and reserved URL identify local builds. They
            # never describe a reviewed or publicly available release.
            _, version = crates[program.stem]
            descriptor = PACK['package'](program, publisher, version, '0'*40, preinstall.DEV_URL, index['expiresAt'], bundle, slug)
            release = json.loads(descriptor.read_bytes())
            descriptor.unlink()
            if release['target'] != target:
                raise ValueError(f'Local desktop preinstall requires {target}, got {release["target"]}')
            index['plugins'].append(dict(id=contract['id'], name=contract['name'], kind='cli', publisherId='achbite',
                                         description=contract['name'], versions=[release]))
            inventory['plugins'].append(dict(id=contract['id'], version=version, target=target,
                                             sha256=release['sha256'], bytes=release['size'], sourceCommit='0'*40,
                                             expiresAt=index['expiresAt'], file=descriptor.with_suffix('.zip').name))
        data = PACK['sign'](index, market).encode() + b'\n'
        (bundle / 'plugins.json').write_bytes(data)
        inventory['indexSha256'] = preinstall.sha(data)
        (bundle / 'preinstall.json').write_bytes(preinstall.encode(inventory) + b'\n')
        env = dict(keys, **settings, ACHBIT_DEV_PREINSTALL='1', ACHBIT_PREINSTALL_DIR=str(output.resolve() / 'bundle'),
                   ACHBIT_PREINSTALL_SHA256=preinstall.digest(target))
        (root / 'preinstall.env').write_text(''.join(f'export {key}={shlex.quote(value)}\n'
                                                     for key, value in env.items()), encoding='utf-8')
        preinstall.publish_directory(root, output)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    target_dir = Path(os.environ.get('CARGO_TARGET_DIR', SCRIPTS.parent / 'target'))
    parser.add_argument('--bin-dir', type=Path, default=target_dir / 'release')
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--target', choices=preinstall.DEVELOPMENT_TARGETS, default=preinstall.TARGET)
    parser.add_argument('--cargo', help='Build the independent crates first using this Cargo executable')
    args = parser.parse_args()
    try:
        prepare(args.bin_dir, args.output, args.target, args.cargo)
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
