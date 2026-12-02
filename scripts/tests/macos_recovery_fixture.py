"""macOS package and ownership adapter for the native process-recovery scenario."""
import json
import os
from pathlib import Path
import subprocess
from types import SimpleNamespace


class MacRecoveryControl:
    def __init__(self, args, qa):
        self.pkg = Path(args.artifact).resolve(strict=True)
        contents = self.pkg / 'Achbit-Debug.app/Contents'
        self.runtime, binaries = contents / 'Resources', contents / 'MacOS'
        build = json.loads((self.runtime / 'BUILDINFO.json').read_text())
        if (build['buildKind'], build['platform'], build['debugControl'], build['sourceCommit']) != (
                'debug', 'macos-arm64', True, args.commit):
            raise ValueError('Select the intended macOS Debug package.')
        if not args.work_root:
            raise ValueError('Supply a new --work-root directory for the isolated instance.')
        self.root = Path(args.work_root).resolve()
        self.root.mkdir(mode=0o700)
        self.ws, self.state, self.evidence = self.root/'project', self.root/'state', self.root/'evidence'
        self.ws.mkdir()
        self.evidence.mkdir()
        self.seq, self.sessions, self.ident = 0, set(), None
        self.cli, self.kernel = binaries/'achbit-cli', binaries/'achbit-kernel'
        self.env = {k: v for k, v in os.environ.items() if not k.startswith('ACHBIT_')
                    and k.lower() not in ('http_proxy', 'https_proxy', 'all_proxy', 'node_options')}
        paths = dict(ACHBIT_E2E_CLI=str(self.cli), ACHBIT_E2E_TUI=str(binaries/'achbit-tui'),
                     ACHBIT_E2E_DAEMON=str(self.kernel),
                     ACHBIT_E2E_SESSION_BRIDGE=str(self.runtime/'session-core/dist/debug/sessionServiceBridge.js'))
        os.environ.update(paths)
        import support
        self.f = support
        self.env.update(paths, ACHBIT_RUNTIME_DIR=str(self.runtime), ACHBIT_USER_ROOT=str(self.state),
                        ACHBIT_LLM_API_KEY='localhost-fixture-only', NO_PROXY='127.0.0.1,localhost')
        self.report = {'build': build}
        # These are the same structured debug operations and journal schema on both platforms.
        for name in ('debug', 'proj', 'action', 'actions', 'click', 'db'):
            setattr(self, name, getattr(qa.Control, name).__get__(self))

    def run(self, argv, timeout=50):
        return subprocess.run(argv, cwd=self.ws, env=self.env, capture_output=True,
                              text=True, encoding='utf8', timeout=timeout)

    def launch(self):
        launched = self.debug('launch', '--artifact', self.pkg, '--workspace', self.ws, timeout=100)
        if not (launched['ownsHost'] and Path(launched['stateRoot']).resolve() == self.state):
            raise RuntimeError('Unexpected Debug instance ownership')
        self.ident = launched['instanceId']
        connection = json.loads((self.state/'data/agent-runtime/host-connection.json').read_text())
        if connection['identity']['instanceId'] != self.ident:
            raise RuntimeError('Unexpected Host connection')
        self.endpoint = SimpleNamespace(base_url=connection['identity']['address'], token=connection['shellToken'])
        self.action('window.focus')

    def shutdown(self):
        receipt = self.state/'data/agent-runtime/debug-controller.json'
        if not receipt.exists() or not (receipt.parent/'host-connection.json').is_file():
            return
        owner = json.loads(receipt.read_text())
        if not owner.get('ownsHost'):
            return
        if (Path(owner['artifact']).resolve()!=self.pkg or Path(owner['workspace']).resolve()!=self.ws
                or self.ident and owner['instanceId']!=self.ident):
            raise RuntimeError('Debug ownership changed')
        stop = self.debug('stop', timeout=100)
        if not stop['cleanupComplete']:
            raise RuntimeError('Debug instance still owns resources')
        self.report['shutdown'] = stop
        self.ident = None
