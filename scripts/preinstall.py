"""Build the read-only desktop baseline from a locked, signed market export.

No network access or candidate code execution. Both the Host build and the
final staging pass recompute the same receipt from authenticated input bytes.
"""
import argparse
import base64
import ctypes
import hashlib
import io
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit
import zipfile

if sys.flags.isolated and __name__ == '__main__':
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import native_plugins

ROOT = Path(__file__).resolve().parents[1]
MAX_INDEX = 2 * 1024 * 1024
TARGET = 'linux-arm64'
DEVELOPMENT_TARGETS = (TARGET, 'linux-x64', 'macos-arm64', 'windows-x64')
DEV_URL = 'https://github.com/Achbite/Achbit/releases/download/achbit-dev-local'


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encode(obj):
    return json.dumps(obj, sort_keys=True, ensure_ascii=False, separators=(',', ':')).encode()


def read_file(path, limit):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as stream:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError(f'Expected regular file {path}')
        data = stream.read(limit + 1)
        if not 0 < len(data) <= limit:
            raise ValueError(f'Invalid size for {path}')
        return data


def signed(data, public):
    envelope = json.loads(data)
    if set(envelope) != {'payload', 'signature'} or encode(envelope) != data.strip():
        raise ValueError('Non-canonical signed plugin metadata')
    signature = base64.b64decode(envelope['signature'], validate=True)
    if len(signature) != 64:
        raise ValueError('Invalid Ed25519 signature length')
    with tempfile.TemporaryDirectory() as directory:
        key, sig, msg = (Path(directory) / f for f in ('key.der', 'sig', 'message'))
        key.write_bytes(bytes.fromhex('302a300506032b6570032100') + public)
        sig.write_bytes(signature)
        msg.write_bytes(encode(envelope['payload']))
        verified = native_plugins.mac_development_crypto('verify', key, msg, sig)
        if verified is None:
            result = subprocess.run(['openssl', 'pkeyutl', '-verify', '-rawin', '-pubin', '-keyform', 'DER',
                                     '-inkey', str(key), '-in', str(msg), '-sigfile', str(sig)],
                                    stdout=subprocess.DEVNULL)
            valid = result.returncode == 0
        else:
            valid = verified == b'valid'
        if not valid:
            raise ValueError('Invalid signature on desktop plugin metadata')
    return envelope['payload']


def catalog(data, key):
    index = signed(data, key)
    if index['schemaVersion'] != 2 or type(index['revision']) is not int or index['revision'] < 1:
        raise ValueError('Expected a signed v2 index')
    releases = {}
    revoked = set(index['revoked'])
    for plugin in index['plugins']:
        revoked.update(plugin.get('revoked', []))
        for release in plugin.get('versions', []):
            identity = (plugin['id'], release['target'], release['version'])
            if identity in releases:
                raise ValueError('Duplicate release in desktop index')
            releases[identity] = release
    return index, releases, revoked


def market_snapshot(bundle, inventory, key, now):
    data = read_file(bundle / 'plugins.json', MAX_INDEX)
    if sha(data) != inventory['indexSha256']:
        raise ValueError('Desktop index differs from the locked snapshot')
    index, releases, revoked = catalog(data, key)
    if (index['revision'] != inventory['revision'] or index['expiresAt'] != inventory['expiresAt']
            or index['expiresAt'] <= now or index['issuedAt'] > now + 300
            or not 0 < index['expiresAt'] - index['issuedAt'] <= 31 * 86400):
        raise ValueError('Desktop index is not current')
    if index['revision'] > 1:
        previous = read_file(bundle / 'previous.json', MAX_INDEX)
        if sha(previous) != inventory['previousSha256']:
            raise ValueError('Expected the reviewed previous signed index')
        old, seen, withdrawn = catalog(previous, key)
        if (old['revision'] >= index['revision'] or not withdrawn.issubset(revoked)
                or any(releases.get(identity) != release for identity, release in seen.items())):
            raise ValueError('Invalid desktop release history')
    return data, releases, revoked


def compatible_glibc(minimum, host):
    return minimum is None if host is None else is_glibc(minimum) and minimum <= host


def select_release(plugin, releases, revoked, selected, glibc, now, requested=TARGET):
    # The inventory is untrusted. Repeat the market's newest-compatible
    # selection so a changed inventory cannot force a downgrade.
    eligible = []
    for (identity, target, version), release in releases.items():
        if identity != plugin or target != requested or release['sha256'] in revoked:
            continue
        manifest = json.loads(release['manifest'])['payload']
        if manifest['expiresAt'] > now and compatible_glibc(manifest['minGlibc'], glibc):
            eligible.append((tuple(map(int, version.split('.'))), release))
    if not eligible:
        raise ValueError('Missing, expired, incompatible or withdrawn desktop release for ' + plugin)
    _, latest = max(eligible, key=lambda candidate: candidate[0])
    if selected['version'] != latest['version']:
        raise ValueError('Desktop export does not match the reviewed selection for ' + plugin)
    return latest


def verify_release(contract, selected, release, publisher, glibc, now, target=TARGET):
    name = f"{contract['id']}-{release['version']}-{target}.zip"
    url = urlsplit(release['downloadUrl'])
    if (release['downloadUrl'].startswith(DEV_URL + '/') or selected['sourceCommit'] == '0' * 40):
        if os.environ.get('ACHBIT_DEV_PREINSTALL') != '1':
            raise ValueError('A local development release cannot supply a production desktop')
    if not (url.scheme == 'https' and url.netloc == 'github.com' and re.fullmatch(
            r'/Achbite/(?:Achbit|achbit-plugins)/releases/download/[\w.-]+/' + re.escape(name), url.path)
            and url.path.split('/')[-2] not in ('.', '..', 'HEAD', 'main', 'master', 'latest')):
        if (os.environ.get('ACHBIT_PREINSTALL_ALLOW_LOOPBACK') != '1' or url.scheme != 'http'
                or url.hostname != '127.0.0.1' or url.path != '/' + name or url.port == 0):
            raise ValueError('Expected a pinned release URL for ' + name)
    if url.username is not None or url.query or url.fragment or not re.fullmatch(
            r'(?:0|[1-9]\d{0,8})(?:\.(?:0|[1-9]\d{0,8})){2}', release['version'], re.ASCII):
        raise ValueError('Invalid desktop plugin URL or version')
    if not (0 < release['size'] <= 65 * 1024 * 1024 and 0 < release['executableSize'] <= 64 * 1024 * 1024
            and len(release['manifest'].encode()) <= 16 * 1024):
        raise ValueError('Desktop release exceeds the Host limits')
    manifest = signed(release['manifest'].encode(), publisher)
    expected = {k: contract[k] for k in ('id', 'runtime', 'uri', 'effect', 'entry')}
    expected.update(schemaVersion=1, hostApi=2, publisherId='achbite', manifestId=contract['slug'], license='MIT')
    expected.update({k: release[k] for k in ('version', 'target', 'executableSha256', 'executableSize')})
    expected.update(minGlibc=manifest['minGlibc'], sourceCommit=selected['sourceCommit'], expiresAt=selected['expiresAt'])
    if (encode(expected) != encode(manifest) or manifest['expiresAt'] <= now
            or not re.fullmatch(r'[0-9a-f]{40}(?:[0-9a-f]{24})?', manifest['sourceCommit'])
            or not compatible_glibc(manifest['minGlibc'], glibc)
            or selected['file'] != name or selected['bytes'] != release['size']
            or selected['target'] != target or selected['sha256'] != release['sha256']):
        raise ValueError('Invalid, expired or incompatible desktop release ' + name)
    return name


def is_glibc(value):
    return isinstance(value, list) and len(value) == 2 and all(type(n) is int and 0 <= n < 2**32 for n in value)


def unpack(data, release, entry):
    if len(data) != release['size'] or sha(data) != release['sha256']:
        raise ValueError('Desktop ZIP differs from its market release')
    if data[-22:-10] != b'PK\x05\x06\0\0\0\0\x02\0\x02\0' or data[-2:] != b'\0\0':
        raise ValueError('Invalid desktop ZIP layout')
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        if (sorted(archive.namelist()) != sorted(['achbit-native.json', entry])
                or min(i.header_offset for i in archive.infolist()) != 0):
            raise ValueError('Unexpected desktop ZIP members')
        for info in archive.infolist():
            if (info.flag_bits & 1 or stat.S_IFMT(info.external_attr >> 16) not in (0, stat.S_IFREG)
                    or info.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)):
                raise ValueError('Unexpected desktop ZIP member type')
        metadata = release['manifest'].encode()
        if (archive.getinfo('achbit-native.json').file_size != len(metadata)
                or archive.read('achbit-native.json') != metadata
                or archive.getinfo(entry).file_size != release['executableSize']):
            raise ValueError('Incorrect embedded metadata or executable size')
        program = archive.read(entry)
        if len(program) != release['executableSize'] or sha(program) != release['executableSha256']:
            raise ValueError('Incorrect executable digest')
        return program


def write(root, path, data, mode=0o444):
    if root is not None:
        target = root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open('xb') as output:
            output.write(data)
        target.chmod(mode)


def guide_bytes(program, path):
    # Current Documents releases frame their static resources for read-only
    # access. Older ones embedded unframed text, so require byte-for-byte
    # evidence of the corresponding file before using a checkout copy.
    limit = 512 * 1024
    key = b'\0Achbit.Documents.v1/' + path.encode() + b'\0'
    start = program.find(key)
    if start < 0:
        data = read_file(ROOT / 'skills/achbit-documents' / path, limit)
        if data not in program:
            raise ValueError(f'Documents release lacks the exact source resource {path}')
        return data
    start += len(key)
    end = program.find(b'\0', start, start + limit + 1)
    if end <= start or program.find(key, start) >= 0:
        raise ValueError(f'Invalid embedded Documents resource {path}')
    data = program[start:end]
    data.decode('utf-8')
    return data


def guides(program, stage):
    spec = (ROOT / 'plugins/native-support/document_guide.rs').read_text(encoding='utf-8')
    paths = re.findall(r'^\s*"([^"]+)",$', spec, re.M)
    if 'SKILL.md' not in paths or 'THIRD_PARTY_NOTICES.md' not in paths or not any(p.startswith('licenses/') for p in paths):
        raise ValueError('Missing document resource declarations')
    results = {}
    for path in paths:
        if Path(path).is_absolute() or '..' in Path(path).parts or path in results:
            raise ValueError('Invalid document resource path')
        data = guide_bytes(program, path)
        write(stage, 'documents/guide/' + path, data)
        results[path] = sha(data)
    return results


def desktop_contracts(target):
    contracts = native_plugins.contracts()
    if target != TARGET:
        if target not in DEVELOPMENT_TARGETS or os.environ.get('ACHBIT_DEV_PREINSTALL') != '1':
            raise ValueError('Signed desktop distribution currently requires linux-arm64')
        # GitHub requires a sandbox available only on the supported Linux ARM64 Host.
        del contracts['github']
    if target == 'windows-x64':
        for row in contracts.values():
            row['entry'] += '.exe'
    return contracts


def receipt(stage, target):
    contracts = desktop_contracts(target)
    if not os.environ.get('ACHBIT_PREINSTALL_DIR'):
        raise ValueError('Set ACHBIT_PREINSTALL_DIR to a locked linux-arm64 desktop export')
    bundle = Path(os.environ['ACHBIT_PREINSTALL_DIR'])
    inventory = json.loads(read_file(bundle / 'preinstall.json', MAX_INDEX))
    pins = native_plugins.fingerprints()
    glibc = inventory['glibc']
    valid_abi = is_glibc(glibc) if target.startswith('linux-') else glibc is None
    if not pins or inventory['pluginKeyFingerprints'] != pins or inventory['target'] != target or not valid_abi:
        raise ValueError('Desktop export must match the configured keys and target')
    market = base64.b64decode(os.environ['ACHBIT_MARKET_PUBLIC_KEY'].strip(), validate=True)
    publisher = os.environ.get('ACHBIT_NATIVE_PUBLIC_KEY') or os.environ['ACHBIT_PDF_PUBLIC_KEY']
    publisher = base64.b64decode(publisher.strip(), validate=True)
    now = int(time.time())
    index, releases, revoked = market_snapshot(bundle, inventory, market, now)
    selection = {item['id']: item for item in inventory['plugins']}
    if len(selection) != len(inventory['plugins']) or selection.keys() != {row['id'] for row in contracts.values()}:
        raise ValueError('Desktop export must contain each native plugin exactly once')
    plugins, guide = {}, {}
    for slug in native_plugins.bundled():
        contract = contracts[slug]
        plugin = contract['id']
        selected = selection[plugin]
        release = select_release(plugin, releases, revoked, selected, glibc, now, target)
        name = verify_release(contract, selected, release, publisher, glibc, now, target)
        program = unpack(read_file(bundle / name, release['size']), release, contract['entry'])
        write(stage, slug + '/' + contract['entry'], program, 0o555)
        plugins[slug] = release
        if slug == 'documents':
            guide = guides(program, stage)
    metadata = encode(dict(schemaVersion=1, target=target, revision=inventory['revision'],
                           indexSha256=sha(index), plugins=plugins, guide=guide)) + b'\n'
    write(stage, 'plugins.json', index)
    write(stage, 'preinstall.json', metadata)
    return sha(metadata)


def digest(target=TARGET):
    return receipt(None, target)


def publish_directory(stage, destination):
    # A concurrent empty output directory still belongs to the other builder.
    libc = ctypes.CDLL(None, use_errno=True)
    source, target = os.fsencode(stage), os.fsencode(destination)
    if sys.platform == 'darwin':
        result = libc.renamex_np(source, target, 4)  # RENAME_EXCL
    else:
        at_fdcwd, no_replace = -100, 1
        result = libc.renameat2(at_fdcwd, source, at_fdcwd, target, no_replace)
    if result:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error), str(destination))


def install(destination, target=TARGET):
    destination = Path(destination)
    if os.path.lexists(destination):
        raise FileExistsError(destination)
    with tempfile.TemporaryDirectory(dir=destination.parent, prefix='.preinstall-') as scratch:
        stage = Path(scratch) / 'baseline'
        actual = receipt(stage, target)
        if actual != os.environ.get('ACHBIT_PREINSTALL_SHA256'):
            raise ValueError('Desktop baseline changed after the Host build')
        publish_directory(stage, destination)
    return actual


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument('--digest', action='store_true', help='Print the reviewed Host receipt digest')
    action.add_argument('--out', type=Path, help='Stage the desktop baseline into this new directory')
    parser.add_argument('--target', default=TARGET)
    args = parser.parse_args()
    try:
        print(digest(args.target) if args.digest else install(args.out, args.target))
    except (ValueError, OSError, KeyError, TypeError, subprocess.CalledProcessError, zipfile.BadZipFile) as error:
        parser.error(str(error))
