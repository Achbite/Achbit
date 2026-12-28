"""Package a supported native plugin without executing the candidate binary. Requires Python 3.8+ and OpenSSL 3."""
import argparse
import base64
import hashlib
import json
import re
import subprocess
import tempfile
import time
import zipfile
from pathlib import Path
from urllib.parse import urlsplit
from native_plugins import contracts, mac_development_crypto

MAX_PROGRAM = 64 * 1024 * 1024

# The release invocation selects a reviewed contract. No manifest field, argument
# or tool effect is supplied by the candidate program.
PLUGINS = contracts()


def compact(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(',', ':'))


def sign(manifest, key):
    # OpenSSL's one-shot Ed25519 signer needs a seekable source.
    with tempfile.TemporaryDirectory() as directory:
        message = Path(directory) / 'manifest'
        message.write_text(compact(manifest), encoding='utf-8')
        signature = mac_development_crypto('sign', key, message)
        if signature is None:
            signature = subprocess.check_output([
                'openssl', 'pkeyutl', '-sign', '-rawin', '-inkey', str(key), '-in', str(message)
            ])
    if len(signature) != 64:
        raise ValueError('Expected an Ed25519 key')
    return compact({'payload': manifest, 'signature': base64.b64encode(signature).decode('ascii')})


def program_target(data):
    # The release job may run on a different platform than the artifact.
    if data.startswith(b'\x7fELF\x02\x01'):
        system, arch = 'linux', {183: 'arm64', 62: 'x64'}.get(int.from_bytes(data[18:20], 'little'))
    elif data.startswith(b'\xcf\xfa\xed\xfe'):
        system = 'macos'
        arch = {0x0100000C: 'arm64', 0x01000007: 'x64'}.get(int.from_bytes(data[4:8], 'little'))
    elif data.startswith(b'MZ'):
        offset = int.from_bytes(data[60:64], 'little')
        if data[offset:offset + 4] != b'PE\0\0':
            raise ValueError('Invalid PE executable')
        system = 'windows'
        arch = {0xAA64: 'arm64', 0x8664: 'x64'}.get(int.from_bytes(data[offset+4:offset+6], 'little'))
    else:
        raise ValueError('Expected a supported 64-bit native executable')
    if not arch:
        raise ValueError('Unsupported architecture')
    return f'{system}-{arch}'


def glibc_floor(binary):
    symbols = subprocess.check_output(['readelf', '--version-info', str(binary)])
    versions = re.findall(rb'\bGLIBC_(\d+)\.(\d+)(?:\.\d+)?\b', symbols)
    if not versions:
        raise ValueError('Only glibc Linux builds are supported')
    return list(max((int(a), int(b)) for a, b in versions))


def add_entry(archive, name, mode, content):
    entry = zipfile.ZipInfo(name)
    entry.create_system = 3
    entry.external_attr = (0o100000 | mode) << 16
    archive.writestr(entry, content, compress_type=zipfile.ZIP_DEFLATED, compresslevel=6)


def package(binary, key, version, commit, base_url, expires_at, out, plugin='pdf'):
    contract = PLUGINS[plugin]
    name, program, plugin_id = contract['name'], contract['entry'], contract['id']
    if out.resolve() in key.resolve().parents:
        raise ValueError('Keep publisher private keys outside public output')
    if not re.fullmatch(r'(?:0|[1-9]\d{0,8})(?:\.(?:0|[1-9]\d{0,8})){2}', version, re.ASCII):
        raise ValueError('Expected a stable major.minor.patch version')
    if not re.fullmatch(r'[a-f0-9]{40}(?:[a-f0-9]{24})?', commit):
        raise ValueError('Supply the full reviewed source commit')
    url = urlsplit(base_url)
    if (url.username is not None or '?' in base_url or '#' in base_url or url.password is not None or url.port == 0 or
            not (url.scheme == 'http' and url.hostname == '127.0.0.1' and url.path in ('', '/') or
                 url.scheme == 'https' and url.hostname == 'github.com' and not url.port and
                 re.fullmatch(r'/Achbite/(?:Achbit|achbit-plugins)/releases/download/[\w.-]+/?', url.path, re.ASCII)
                 and url.path.rstrip('/').split('/')[-1] not in ('.', '..', 'latest', 'HEAD', 'main', 'master'))):
        raise ValueError('Expected a pinned Achbite release or the isolated loopback server')
    if expires_at <= int(time.time()):
        raise ValueError('A new package must be unexpired')
    if not binary.is_file() or not 0 < binary.stat().st_size <= MAX_PROGRAM:
        raise ValueError(f'Missing {name} program or program exceeds 64 MiB')
    data = binary.read_bytes()
    target = program_target(data)
    # Check the compiled --version literal without executing a candidate binary
    # next to the publisher's private key, including during cross-packaging.
    if f'{program} {version}\n'.encode('ascii') not in data:
        raise ValueError(f'Binary is missing the matching {name} version')
    entry = program + ('.exe' if target.startswith('windows-') else '')
    identity = dict(version=version, target=target, executableSize=len(data),
                    executableSha256=hashlib.sha256(data).hexdigest())
    manifest = dict(identity, schemaVersion=1, publisherId='achbite', id=plugin_id, manifestId=plugin,
                    uri=contract['uri'], runtime=contract['runtime'],
                    hostApi=2, entry=entry, effect=contract['effect'], sourceCommit=commit,
                    license='MIT', expiresAt=expires_at,
                    minGlibc=glibc_floor(binary) if target.startswith('linux-') else None)
    signed = sign(manifest, key)
    out.mkdir(parents=True, exist_ok=True)
    stem = f'{plugin_id}-{version}-{target}'
    archive_path = out / (stem + '.zip')
    descriptor_path = out / (stem + '.json')
    if archive_path.exists() or descriptor_path.exists():
        raise ValueError('Refusing to replace an existing version. Use a new version or empty output.')
    with zipfile.ZipFile(archive_path, mode='x') as archive:
        add_entry(archive, 'achbit-native.json', 0o444, signed.encode('utf-8'))
        add_entry(archive, entry, 0o555, data)
    release = dict(identity, manifest=signed, sha256=hashlib.sha256(archive_path.read_bytes()).hexdigest(),
                   size=archive_path.stat().st_size, downloadUrl=f"{base_url.rstrip('/')}/{archive_path.name}")
    with descriptor_path.open('x', encoding='utf-8') as stream:
        stream.write(compact(release) + '\n')
    return descriptor_path


def main(default_plugin=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--plugin', choices=PLUGINS, default=default_plugin, required=default_plugin is None)
    parser.add_argument('--key', type=Path, required=True, help='Ed25519 publisher private key outside output')
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--version', required=True)
    parser.add_argument('--source-commit', required=True)
    parser.add_argument('--base-url', required=True)
    parser.add_argument('--expires-at', type=int, default=int(time.time()) + 365 * 86400,
                        help='Last valid installation time, Unix seconds')
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    try:
        print(package(args.binary, args.key, args.version, args.source_commit, args.base_url, args.expires_at, args.out,
                      args.plugin))
    except (ValueError, OSError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))


if __name__ == '__main__':
    main()
