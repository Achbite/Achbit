"""Measure full WebView captures on a fresh, idle macOS Debug workbench."""
import argparse
import json
import os
from pathlib import Path
from statistics import median
import struct
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', type=Path, required=True)
    parser.add_argument('--work-root', type=Path, required=True)
    args = parser.parse_args()
    package = args.artifact.resolve()
    contents = package / 'Achbit-Debug.app/Contents'
    build = json.loads((contents / 'Resources/BUILDINFO.json').read_text())
    if sys.platform != 'darwin' or build['buildKind'] != 'debug' or not build['debugControl']:
        parser.error('Select a native macOS Debug package.')
    root = args.work_root.resolve()
    root.mkdir()
    state, workspace = root / 'state', root / 'workspace'
    workspace.mkdir()
    settings = state / 'config/user/local/settings'
    settings.mkdir(parents=True)
    (settings / 'user-settings.json').write_text(json.dumps({'gui.autoUpdate': False}))
    env = {k: v for k, v in os.environ.items() if not k.startswith('ACHBIT_')}
    env['ACHBIT_USER_ROOT'] = str(state)

    def debug(*words, **params):
        command = [contents / 'MacOS/achbit-cli', 'debug', *words, '--state-root', state]
        if params:
            command += ['--params', json.dumps(params)]
        result = subprocess.run(command, cwd=package, env=env, text=True, capture_output=True, timeout=90)
        if result.returncode:
            raise RuntimeError(f'{words}: {result.stderr} {result.stdout[-500:]}')
        return json.loads(result.stdout)

    def action(name, observation='state', **args):
        return debug('action', '--target', 'main', '--name', name, '--observation', observation, args=args)

    controller = state / 'data/agent-runtime/debug-controller.json'
    try:
        debug('launch', '--artifact', package, '--workspace', workspace)
        debug('gui', 'ready')
        action('window.show')
        action('window.focus')
        action('ui.overlay', enabled=False)
        pid = json.loads(controller.read_text())['guiPid']
        sizes, files, samples = set(), set(), []
        for i in range(28):
            receipt = action('wait', 'full', waitFor={'selector': 'body', 'visible': True, 'timeoutMs': 5000})
            shot = receipt['screenshot']
            path = Path(shot['contentRef']).resolve()
            if shot['range'] != 'webview-viewport' or path.parent != state / 'data/debug/ui/captures' or path in files:
                raise ValueError(f'Expected a fresh WebView capture: {shot}')
            files.add(path)
            with path.open('rb') as png:
                if png.read(16) != b'\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR':
                    raise ValueError(f'Invalid PNG header: {path}')
                width, height = struct.unpack('>II', png.read(8))
            sizes.add((width, height))
            if len(sizes) != 1 or not width * height or (width, height) != (shot['width'], shot['height']):
                raise ValueError(f'Unexpected capture dimensions: {shot}')
            rss = int(subprocess.check_output(['ps', '-p', str(pid), '-o', 'rss='])) * 1024
            print(f'capture={i+1} pixels={width}x{height} rss={rss}', flush=True)
            if i >= 4:
                samples.append(rss)
        # Compare the first and last four steady-state samples, twenty captures apart.
        growth = (median(samples[-4:]) - median(samples[:4])) / 20
        frame_bytes = width * height * 4
        print(f'bytes per capture={growth:.0f} uncompressed frame={frame_bytes}')
        if growth >= frame_bytes / 2:
            raise AssertionError('Sustained GUI memory growth during repeated WebView captures')
    finally:
        if controller.exists() and json.loads(controller.read_text()).get('ownsHost'):
            if not debug('stop').get('cleanupComplete'):
                raise RuntimeError('Owned Debug Host cleanup was not confirmed')


if __name__ == '__main__':
    main()
