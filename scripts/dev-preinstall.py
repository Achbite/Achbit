"""Create isolated, development-only desktop inputs from locally built plugins.

Run before compiling the development Host. No marketplace checkout, production
keys, network access or execution of the supplied programs is needed.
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
    subprocess.run(['openssl', 'genpkey', '-algorithm', 'ED25519', '-out', str(path)], check=True)
    public = subprocess.check_output(['openssl', 'pkey', '-in', str(path), '-pubout', '-outform', 'DER'])
    return base64.b64encode(public[-32:]).decode('ascii')


def plugin_versions():
    # Use the same crate identities as Cargo without running metadata hooks.
    versions = {}
    for path in (SCRIPTS.parent / 'plugins').glob('*/Cargo.toml'):
        package = re.search(r'^\[package\]\s*(.*?)(?=^\[|\Z)', path.read_text(encoding='utf-8'), re.M | re.S)
        if package:
            values = dict(re.findall(r'^(name|version)\s*=\s*"([^"]+)"', package[1], re.M))
            if 'name' in values and 'version' in values:
                if values['name'] in versions:
                    raise ValueError('Duplicate plugin crate name')
                versions[values['name']] = values['version']
    return versions


def prepare(bin_dir, output):
    if any(os.environ.get(name) for name in (
            'ACHBIT_MARKET_PUBLIC_KEY', 'ACHBIT_NATIVE_PUBLIC_KEY', 'ACHBIT_PDF_PUBLIC_KEY',
            'ACHBIT_PREINSTALL_DIR', 'ACHBIT_PREINSTALL_SHA256')):
        raise ValueError('A signed preinstall or public key is already configured')
    if os.path.lexists(output):
        raise FileExistsError(f'Use a new development output directory: {output}')
    versions = plugin_versions()
    now = int(time.time())
    glibc = [int(n) for n in os.confstr('CS_GNU_LIBC_VERSION').split()[1].split('.')]
    with tempfile.TemporaryDirectory() as private, tempfile.TemporaryDirectory(dir=output.parent) as stage:
        market, publisher = Path(private) / 'market.pem', Path(private) / 'publisher.pem'
        root = Path(stage) / 'dev'
        bundle = root / 'bundle'
        keys = dict(ACHBIT_MARKET_PUBLIC_KEY=public_key(market), ACHBIT_NATIVE_PUBLIC_KEY=public_key(publisher))
        os.environ.update(keys, ACHBIT_DEV_PREINSTALL='1', ACHBIT_PREINSTALL_DIR=str(bundle))
        index = dict(schemaVersion=2, revision=1, issuedAt=now, expiresAt=now+7*86400, revoked=[], plugins=[])
        inventory = dict(target=preinstall.TARGET, revision=1, expiresAt=index['expiresAt'], glibc=glibc,
                         previousSha256=None, pluginKeyFingerprints=native_plugins.fingerprints(), plugins=[])
        for slug, contract in native_plugins.contracts().items():
            entry = contract['entry']
            program = bin_dir / entry
            if program.is_symlink() or not program.is_file():
                raise ValueError(f'Expected a local Release executable at {program}')
            # The all-zero commit and reserved URL identify local builds. They
            # never describe a reviewed or publicly available release.
            version = versions[entry]
            descriptor = PACK['package'](program, publisher, version, '0'*40, preinstall.DEV_URL, index['expiresAt'], bundle, slug)
            release = json.loads(descriptor.read_bytes())
            descriptor.unlink()
            if release['target'] != preinstall.TARGET:
                raise ValueError('Local desktop preinstall currently requires Linux ARM64')
            index['plugins'].append(dict(id=contract['id'], name=contract['name'], kind='cli', publisherId='achbite',
                                         description=contract['name'], versions=[release]))
            inventory['plugins'].append(dict(id=contract['id'], version=version, target=preinstall.TARGET,
                                             sha256=release['sha256'], bytes=release['size'], sourceCommit='0'*40,
                                             expiresAt=index['expiresAt'], file=descriptor.with_suffix('.zip').name))
        data = PACK['sign'](index, market).encode() + b'\n'
        (bundle / 'plugins.json').write_bytes(data)
        inventory['indexSha256'] = preinstall.sha(data)
        (bundle / 'preinstall.json').write_bytes(preinstall.encode(inventory) + b'\n')
        env = dict(keys, ACHBIT_DEV_PREINSTALL='1', ACHBIT_PREINSTALL_DIR=str(output.resolve() / 'bundle'),
                   ACHBIT_PREINSTALL_SHA256=preinstall.digest())
        (root / 'preinstall.env').write_text(''.join(f'export {key}={shlex.quote(value)}\n'
                                                     for key, value in env.items()), encoding='utf-8')
        preinstall.publish_directory(root, output)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    target_dir = Path(os.environ.get('CARGO_TARGET_DIR', SCRIPTS.parent / 'target'))
    parser.add_argument('--bin-dir', type=Path, default=target_dir / 'release')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    try:
        prepare(args.bin_dir, args.output)
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
