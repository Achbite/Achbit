"""Build policy for the trusted native contracts compiled into the Host."""
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

CONTRACT = Path(__file__).resolve().parents[1] / 'userspace/session-core/src/local-agent/pluginCapabilities.json'
KEY_NAMES = ('ACHBIT_MARKET_PUBLIC_KEY', 'ACHBIT_NATIVE_PUBLIC_KEY', 'ACHBIT_PDF_PUBLIC_KEY')


def mac_development_crypto(operation, *files):
    # System LibreSSL lacks the Ed25519 commands. Only the local Mac build
    # uses Node's built-in crypto. Locked distribution inputs use OpenSSL 3.
    if sys.platform == 'darwin' and os.environ.get('ACHBIT_DEV_PREINSTALL') == '1':
        node = os.environ.get('ACHBIT_MACOS_NODE_BIN') or 'node'
        return subprocess.check_output([node, Path(__file__).with_name('dev-ed25519.cjs'), operation, *files])
    return None


def contracts():
    rows = json.loads(CONTRACT.read_text(encoding='utf-8'))
    plugins = {}
    for row in rows:
        slug = row['slug']
        if not re.fullmatch('[a-z]+', slug) or slug in plugins or row['id'] != 'achbit-' + slug:
            raise ValueError('Invalid or duplicate native plugin identity')
        plugins[slug] = row
    if not plugins:
        raise ValueError('Missing native plugin contracts')
    return plugins


def flag(slug):
    return 'ACHBIT_BUNDLED_' + slug.upper()


def core_only():
    profile = os.environ.get('ACHBIT_BUNDLED_PLUGINS', '')
    if profile not in ('', 'none'):
        raise ValueError('Set ACHBIT_BUNDLED_PLUGINS=none for the core package or leave it unset')
    return profile == 'none'


def bundled():
    selected = {}
    for slug, row in contracts().items():
        name = flag(slug)
        value = os.environ.get(name, '1')
        if value not in ('0', '1'):
            raise ValueError(f'{name} must be 0 or 1, or leave it unset')
        if value == '1':
            selected[slug] = row
    return {} if core_only() else selected


def fingerprints():
    # Match the production Host. A compatibility package may ship without a market.
    keys = {}
    for name in KEY_NAMES:
        if name in os.environ:
            value = os.environ[name].strip()
            raw = base64.b64decode(value, validate=True)
            if len(raw) != 32 or base64.b64encode(raw).decode() != value:
                raise ValueError(f'{name} must encode 32 bytes in base64')
            keys[name] = raw
    if not keys:
        return {}
    market = keys.get('ACHBIT_MARKET_PUBLIC_KEY')
    publisher = keys.get('ACHBIT_NATIVE_PUBLIC_KEY', keys.get('ACHBIT_PDF_PUBLIC_KEY'))
    if not market or not publisher or market == publisher:
        raise ValueError('Configure separate market and native publisher public keys')
    if keys.get('ACHBIT_PDF_PUBLIC_KEY', publisher) != publisher:
        raise ValueError('The legacy PDF publisher key conflicts with the native publisher key')
    return {label: hashlib.sha256(key).hexdigest() for label, key in [('market', market), ('publisher', publisher)]}


def metadata(*, public=False):
    selected = bundled()
    pins = fingerprints()
    if public and (os.environ.get('ACHBIT_DEV_PREINSTALL') or os.environ.get('ACHBIT_PREINSTALL_ALLOW_LOOPBACK')):
        raise ValueError('Development and loopback inputs cannot be released')
    if public and selected.keys() != contracts().keys() and not pins:
        raise ValueError('A public build omitting any native plugin needs both trusted plugin public keys')
    return {'bundledNativePlugins': [row['uri'] for row in selected.values()],
            'bundledSkills': not core_only(), 'pluginKeyFingerprints': pins}


if __name__ == '__main__':
    try:
        fingerprints()
        # Bundle flags govern discovery, never Cargo feature selection.
        selected = bundled()
        os.environ.update({flag(slug): '1' if slug in selected else '0' for slug in contracts()})
        if not selected:
            os.environ.pop('ACHBIT_PREINSTALL_SHA256', None)
        os.execvp(sys.argv[1], sys.argv[1:])
    except (ValueError, OSError, KeyError) as exc:
        sys.exit(str(exc))
