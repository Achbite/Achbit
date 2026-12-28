"""Verify a built native plugin against its publisher contract, independently of the market."""
import argparse
import base64
import hashlib
import json
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

PACK = Path(__file__).resolve().parents[1] / 'package-pdf-reader.py'


def verify(binary, version, plugin='pdf'):
    name, entry, runtime, effect, uri = {
        'pdf': ('PDF Reader', 'achbit-plugin-pdf', 'achbit.pdf-reader.process.v1', 'workspaceRead', 'plugin://pdf@first-party'),
        'arxiv': ('arXiv', 'achbit-arxiv', 'achbit.arxiv.process.v1', 'networkRead', 'plugin://arxiv@first-party'),
        'documents': ('Documents', 'achbit-documents', 'achbit.documents.process.v1', 'workspaceWrite', 'plugin://documents@builtin'),
        'github': ('GitHub', 'achbit-github', 'achbit.github.process.v1', 'external', 'plugin://github@first-party'),
    }[plugin]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        key = root / 'private.pem'
        subprocess.run(['openssl', 'genpkey', '-algorithm', 'ED25519', '-out', str(key)], check=True)
        public = root / 'public.pem'
        subprocess.run(['openssl', 'pkey', '-in', str(key), '-pubout', '-out', str(public)], check=True)
        expires = int(time.time()) + 600

        def package(folder, *args, rejection=None):
            command = [str(PACK)] if plugin == 'pdf' else [str(PACK.with_name('package-native.py')), '--plugin', plugin]
            invocation = [sys.executable, *command, '--key', str(key), '--binary', str(binary),
                          '--version', version, '--out', str(root / folder), '--source-commit', '0' * 40,
                          '--base-url', 'http://127.0.0.1:8909', '--expires-at', str(expires), *args]
            result = subprocess.run(invocation, capture_output=True, text=True)
            if rejection:
                assert result.returncode != 0 and rejection in result.stderr, result
                print('Rejected', rejection)
                return None
            assert result.returncode == 0, result.stderr
            return json.loads(Path(result.stdout.strip()).read_text(encoding='utf-8'))

        descriptor = package('first')
        assert package('repeat') == descriptor, 'Same signed content and inputs must yield identical bytes'
        archive = next((root / 'first').glob('*.zip'))
        assert hashlib.sha256(archive.read_bytes()).hexdigest() == descriptor['sha256']
        assert archive.stat().st_size == descriptor['size']
        with zipfile.ZipFile(archive) as files:
            body = files.read('achbit-native.json').decode('utf-8')
            assert body == descriptor['manifest']
            manifest = json.loads(body)
            identity = manifest['payload']
            assert files.namelist() == ['achbit-native.json', identity['entry']]
            assert files.read(identity['entry']) == binary.read_bytes()
            assert hashlib.sha256(binary.read_bytes()).hexdigest() == descriptor['executableSha256']
            assert identity['version'] == version
            assert identity['effect'] == effect
            assert identity['id'] == 'achbit-' + plugin
            assert identity['uri'] == uri
            assert identity['manifestId'] == plugin and identity['runtime'] == runtime
            assert identity['entry'] == entry + ('.exe' if identity['target'].startswith('windows-') else '')
        message = root / 'signed-payload'
        message.write_text(json.dumps(identity, sort_keys=True, separators=(',', ':')), encoding='utf-8')
        signature = root / 'signature'
        signature.write_bytes(base64.b64decode(manifest['signature'], validate=True))
        subprocess.run(['openssl', 'pkeyutl', '-verify', '-pubin', '-rawin', '-inkey', str(public),
                        '-sigfile', str(signature), '-in', str(message)], check=True)
        package('first', rejection='existing version')
        package('wrong-version', '--version', '888.888.888', rejection=f'matching {name} version')
        other, other_name = ('arxiv', 'arXiv') if plugin == 'pdf' else ('pdf', 'PDF Reader')
        package('wrong-contract', '--plugin', other, rejection=f'matching {other_name} version')
        package('credentials', '--base-url', 'https://user@github.com/Achbite/Achbit/releases/download/v1',
                rejection='pinned Achbite release')
        package('bad-source', '--source-commit', 'main', rejection='source commit')
        package('expired', '--expires-at', '0', rejection='unexpired')
        package('.', rejection='outside public output')
        print('Verified', name, 'release', descriptor['version'], descriptor['target'], descriptor['size'], 'bytes')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--version', required=True)
    parser.add_argument('--plugin', choices=['pdf', 'arxiv', 'documents', 'github'], default='pdf')
    options = parser.parse_args()
    verify(options.binary, options.version, options.plugin)
