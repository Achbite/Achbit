#!/usr/bin/env python3
"""Assemble runtime resources and publish owned program files, preserving user data."""
import argparse
from contextlib import nullcontext
import errno
import hashlib
import re
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

if sys.flags.isolated and __name__ == '__main__':
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import windows_signing
import native_plugins

from gui_assets import copy_gui_assets
from version import build_version
from macos_signing import app_update_lock, require_same_identity, retain_live_app, sign_app, signing_identity
from computer_use_package import assemble as assemble_computer_use, APP_NAME as COMPUTER_USE_APP

# The GUI Host resolves this name next to Achbit.exe.
WINDOWS_COMPUTER_USE = 'Achbit-Computer-Use.exe'


def copy_js_package(source, target, debug=False):
    target.mkdir(parents=True)
    package = json.loads((source / 'package.json').read_text())
    runtime = {key: package[key] for key in ('name', 'version', 'license', 'type', 'main')}
    runtime['exports'] = {'.': './dist/index.js'}
    (target / 'package.json').write_text(json.dumps(runtime, indent=2) + '\n')
    for file in (source / 'dist').rglob('*'):
        if not file.is_file() or file.suffix not in ('.js', '.json'):
            continue
        if not debug and 'debug' in file.relative_to(source / 'dist').parts:
            continue
        destination = target / file.relative_to(source)
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(file, destination)


def copy_gui(root, destination, debug=False):
    """Both packages use identical business assets; only Debug attaches diagnostics."""
    diagnostics = root / '.build-cache/gui-diagnostics' if debug else None
    copy_gui_assets(root / 'userspace/gui/dist-achbit-gui', destination, diagnostics)


def copy_guides(root, destination, *, include_skills=True):
    shutil.copytree(root / 'docs/product', destination / 'docs/product')
    shutil.copytree(root / 'docs/plugins', destination / 'docs/plugins')
    # Only ship declared resources. Local references and review drafts stay in the checkout.
    skills = json.loads((root / 'userspace/protocol/src/bundledSkills.json').read_text(encoding='utf-8')) if include_skills else {}
    for name, spec in skills.items():
        for relative in ['SKILL.md', *spec.get('resources', [])]:
            target = destination / 'docs/plugins' / name / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(root / 'skills' / name / relative, target)
    shutil.copy2(root / 'docs/distribution.md', destination / 'docs/distribution.md')


def copy_session_runtime(root, destination, debug=False):
    copy_js_package(root / 'userspace/session-core', destination / 'session-core', debug)
    protocol = destination / 'node_modules/@achbit/protocol'
    copy_js_package(root / 'userspace/protocol', protocol)
    core = native_plugins.core_only()
    if core:
        (protocol / 'dist/bundledSkills.json').write_text('{}\n', encoding='utf-8')
    copy_guides(root, destination, include_skills=not core)
    shutil.copy2(root / 'LICENSE', destination / 'LICENSE')
    if core:
        return
    document_notices = root / 'skills/achbit-documents'
    shutil.copytree(document_notices / 'licenses', destination / 'licenses/documents/licenses')
    shutil.copy2(document_notices / 'THIRD_PARTY_NOTICES.md', destination / 'licenses/documents/THIRD_PARTY_NOTICES.md')


def shared(root, destination, dependency_list):
    debug = os.environ.get('ACHBIT_BUILD_KIND', 'normal') == 'debug'
    copy_session_runtime(root, destination, debug)
    copy_gui(root, destination / 'web-achbit-gui', debug)
    # The upstream package bundles its runtime dependencies. Keep its public
    # entrypoint and licenses intact; no host npm installation or downloads.
    chrome = (root / 'plugins/chrome-devtools/node_modules/chrome-devtools-mcp').resolve()
    shutil.copytree(chrome, destination / 'chrome-devtools')
    dependencies = {}

    def collect(items):
        for item in items.values():
            if 'path' in item and 'version' in item:
                path = Path(item['path']).resolve()
                if (path / 'package.json').is_file():
                    dependencies[path] = json.loads((path / 'package.json').read_text())
            collect(item.get('dependencies', {}))

    for project in json.loads(dependency_list.read_text()):
        collect(project.get('dependencies', {}))
    notices = []
    for path, package in sorted(dependencies.items()):
        label = package['name'].replace('/', '_') + '@' + package['version']
        licenses = [file for file in path.iterdir() if file.is_file() and file.name.lower().startswith(('license', 'licence', 'copying', 'notice'))]
        for file in licenses:
            target = destination / 'licenses' / label / file.name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(file, target)
        notices.append({key: package[key] for key in ('name', 'version', 'license', 'homepage') if key in package})
    (destination / 'THIRD-PARTY.json').write_text(json.dumps(notices, ensure_ascii=False, indent=2) + '\n')


HOST_PROGRAMS = {
    'achbit-kernel-daemon': 'achbit-kernel',
    'achbit-host-web': 'achbit-host-web',
    'achbit-cli': 'achbit-cli',
}


def install_preloads(resources, target, kernel):
    """Verify the immutable input again at the assembly boundary."""
    if not native_plugins.bundled():
        return {}
    import preinstall
    receipt = preinstall.install(resources / 'preinstalled', target)
    if receipt.encode('ascii') not in kernel.read_bytes():
        raise ValueError('Desktop Host was compiled for a different preinstall')
    return {'preinstallSha256': receipt}


CLI_GLIBC = (2, 28)


def check_cli_elf(binary, machine):
    info = subprocess.check_output(['readelf', '-h', '--version-info', binary], text=True,
                                   env={**os.environ, 'LC_ALL': 'C'})
    expected = {'x86_64': 'Advanced Micro Devices X86-64', 'aarch64': 'AArch64'}[machine]
    if not re.search(r'Machine:\s+' + re.escape(expected) + r'\s*$', info, re.MULTILINE):
        raise ValueError(f'{binary.name} is not a {machine} executable')
    versions = [tuple(map(int, v.split('.'))) for v in re.findall(r'GLIBC_([0-9.]+)', info)]
    if not versions or max(versions) > CLI_GLIBC:
        raise ValueError(f'{binary.name} requires incompatible glibc symbols, maximum supported is {CLI_GLIBC}')


def linux_cli(root, native, output, machine):
    """Build from the shared compiler outputs, never from a user's installation."""
    arch = {'x86_64': 'x64', 'aarch64': 'arm64'}[machine]
    version = build_version(root)
    name = f'Achbit-CLI-{version}-linux-{arch}-minimal'
    output.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=output) as scratch:
        stage = Path(scratch) / name
        copy_session_runtime(root, stage)
        metadata = dict(native_plugins.metadata(), version=version, platform=f'linux-{arch}',
                        sourceCommit=os.environ.get('ACHBIT_BUILD_COMMIT', 'unknown'))
        for entry in ('session-core/dist/sessionServiceBridge.js', 'node_modules/@achbit/protocol/dist/index.js'):
            if not (stage / entry).is_file():
                raise ValueError(f'Missing shared runtime entry: {entry}')
        binaries = []
        for source, target in HOST_PROGRAMS.items():
            binary = stage / ('achbit-cli.bin' if target == 'achbit-cli' else target)
            binaries.append(binary.name)
            if machine == os.uname().machine:
                subprocess.run(['strip', '--strip-unneeded', '-o', binary, native / source], check=True)
            else:
                subprocess.run(['zig', 'objcopy', '-O', 'elf', '--strip-all', native / source, binary], check=True)
            binary.chmod(0o755)
            check_cli_elf(binary, machine)
        metadata.update(install_preloads(stage, f'linux-{arch}', stage / 'achbit-kernel'))
        (stage / 'BUILDINFO.json').write_text(json.dumps(metadata, indent=2) + '\n')
        binaries.extend(f'preinstalled/{slug}/{row["entry"]}' for slug, row in native_plugins.bundled().items())
        glibc = '.'.join(map(str, CLI_GLIBC))
        for suffix, target in [('sh', 'achbit-cli'), ('md', 'README.md')]:
            template = (root / f'scripts/installers/linux-cli.{suffix}').read_text(encoding='utf-8')
            template = template.replace('@PROGRAMS@', ' '.join(binaries))
            (stage / target).write_text(template.replace('@MACHINE@', machine).replace('@GLIBC@', glibc), encoding='utf-8')
        (stage / 'achbit-cli').chmod(0o755)
        archive = Path(scratch) / (name + '.tar.xz')
        with tarfile.open(archive, 'w:xz') as bundle:
            bundle.add(stage, arcname=name)
        checksum = archive.with_suffix('.xz.sha256')
        checksum.write_text(f'{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n')
        archive.replace(output / archive.name)
        checksum.replace(output / checksum.name)
        print(f'{archive.name} requires glibc {glibc} or newer')


def macos_tui_resources(root, resources):
    """Ship the macOS terminal window adapter and native-loadable fonts."""
    target = resources / 'tui'
    shutil.copytree(root / 'shells/tui/macos', target)
    tui_fonts(root, target)


def windows_tui_resources(root, resources):
    target = resources / 'tui'
    (target / 'macos').mkdir(parents=True)
    shutil.copy2(root / 'shells/tui/font-config.mjs', target / 'font-config.mjs')
    shutil.copy2(root / 'shells/tui/macos/font-preferences.mjs', target / 'macos/font-preferences.mjs')
    tui_fonts(root, target)


def tui_fonts(root, target):
    fonts = root / 'userspace/gui/src/assets/fonts'
    with zipfile.ZipFile(fonts / 'Achbit-Quiet-Terminal-SC.zip') as archive:
        for name in ('AchbitQuietTerminalReadingSC-Regular.ttf', 'AchbitQuietTerminalReadingSansSC-Regular.ttf',
                     'AchbitQuietTerminalMonoKaiSC-Regular.ttf', 'AchbitQuietTerminalMonoSC-Regular.ttf',
                     'README.md', 'Maple-LICENSE.txt', 'Libertinus-OFL.txt',
                     'Libertinus-AUTHORS.txt', 'WenKai-OFL.txt'):
            destination = target / 'fonts' / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(archive.read(name))


def assemble(args, windows_identity=None):
    root, stage = args.root, args.stage
    debug = os.environ.get('ACHBIT_BUILD_KIND', 'normal') == 'debug'
    version = build_version(root)
    macos = args.platform == 'macos-arm64'
    windows = args.platform == 'win64'
    identity = signing_identity() if macos else None
    app_name = 'Achbit-Debug.app' if debug else 'Achbit.app'
    app = stage / app_name
    binaries = app / 'Contents/MacOS' if macos else stage
    resources = app / 'Contents/Resources' if macos else stage
    binaries.mkdir(parents=True, exist_ok=True)
    shutil.copytree(args.shared, resources, dirs_exist_ok=True)
    suffix = '.exe' if windows else ''
    names = {**HOST_PROGRAMS, 'achbit-tui': 'achbit-tui', 'Achbit': 'Achbit'}
    if windows:
        # macOS ships the executor as a separately signed App; Windows uses a sibling program.
        names['Achbit-Computer-Use'] = WINDOWS_COMPUTER_USE.removesuffix('.exe')
        if debug:
            names['Achbit'] = 'Achbit-Debug'
    for source, target in names.items():
        destination = binaries / (target + suffix)
        if windows:
            # Avoid strip's in-place copy-back on Windows-mounted staging directories.
            subprocess.run(['x86_64-w64-mingw32-strip', '--strip-unneeded', '-o', str(destination), str(args.native / (source + suffix))], check=True)
            if windows_identity:
                windows_signing.sign(destination, windows_identity)
        else:
            shutil.copy2(args.native / (source + suffix), destination)
            subprocess.run(['strip', '-x' if macos else '--strip-unneeded', str(destination)], check=True)
    node = resources / 'node/bin' / ('node.exe' if windows else 'node')
    node.parent.mkdir(parents=True)
    shutil.copy2(args.node, node)
    shutil.copy2(args.node_license, node.parent.parent / 'LICENSE')
    if args.platform.startswith('linux-'):
        shutil.copy2(shutil.which('bwrap'), binaries / 'bwrap')
    if windows:
        windows_tui_resources(root, resources)
        (stage / 'libexec').mkdir()
        git_binary = stage / 'libexec/workspace-git/bin/git.exe'
        git_binary.parent.mkdir(parents=True)
        shutil.copy2(args.workspace_git / 'bin/git.exe', git_binary)
        if windows_identity:
            windows_signing.sign(git_binary, windows_identity)
        shutil.copytree(args.workspace_git / 'source', stage / 'licenses/windows-workspace-git')
        if args.workspace_msys2:
            if not debug or os.environ.get('ACHBIT_DEBUG_WINDOWS_MXC') != '1':
                raise ValueError('Workspace MSYS2 requires a Windows MXC Debug build')
            runtime = args.workspace_msys2 / 'runtime'
            for name in ('usr/bin/bash.exe', 'usr/bin/msys-2.0.dll', 'etc/fstab', 'offline/git'):
                if not (runtime / name).is_file():
                    raise ValueError(f'Missing workspace MSYS2 component {name}')
            shutil.copytree(runtime, stage / 'libexec/workspace-msys2')
            shutil.copytree(args.workspace_msys2 / 'source', stage / 'licenses/windows-workspace-msys2')
        for script in ('windows-environment.ps1', 'windows-command-path.ps1', 'windows-register-path.ps1'):
            shutil.copy2(root / 'scripts/installers' / script, stage / 'libexec' / script)
        if not debug:
            # Keep the case-insensitive Windows command search away from the GUI's Achbit.exe.
            commands = stage / 'libexec/commands'
            commands.mkdir()
            for name, shell in [('achbit', 'cli'), ('achbit-cli', 'cli'), ('achbit-tui', 'tui')]:
                (commands / (name + '.cmd')).write_text(f'@echo off\n"%~dp0..\\..\\achbit-{shell}.bat" %*\n')
        (stage / 'achbit.cmd').write_text('@echo off\ncall "%~dp0achbit-cli.bat" %*\nexit /b %errorlevel%\n')
        shutil.copy2(args.webview_loader, binaries / 'WebView2Loader.dll')
        for shell in ('cli', 'tui'):
            launcher = stage / f'achbit-{shell}.bat'
            launcher.write_text('@echo off\nsetlocal\nset "ACHBIT_RUNTIME_DIR=%~dp0"\nset "ACHBIT_KERNEL_BIN=%~dp0achbit-kernel.exe"\n"%~dp0achbit-' + shell + '.exe" %*\nexit /b %errorlevel%\n')
        if debug:
            (stage / 'achbit-debug.cmd').write_text('@echo off\nsetlocal\nset "ACHBIT_RUNTIME_DIR=%~dp0"\nset "ACHBIT_KERNEL_BIN=%~dp0achbit-kernel.exe"\n"%~dp0achbit-cli.exe" debug %*\nexit /b %errorlevel%\n')
    if windows:
        for alias, original in [('achbit-cli.cmd', 'achbit-cli.bat'), ('achbit-tui.cmd', 'achbit-tui.bat')]:
            (stage / alias).write_text('@echo off\ncall "%~dp0' + original + '" %*\nexit /b %errorlevel%\n')
    # Linux uses Achbit, achbit-cli and achbit-tui. An achbit alias would
    # collide with the GUI on case-insensitive host-mounted directories.
    metadata = {'version': version, 'platform': args.platform, 'sourceCommit': os.environ.get('ACHBIT_BUILD_COMMIT', 'unknown'), 'builtAt': os.environ['ACHBIT_BUILD_TIME'], 'buildKind': 'debug' if debug else 'normal', 'debugControl': debug}
    metadata.update(native_plugins.metadata())
    if args.platform.startswith('linux-') or os.environ.get('ACHBIT_DEV_PREINSTALL') == '1':
        metadata.update(install_preloads(resources, 'windows-x64' if windows else args.platform,
                                         binaries / ('achbit-kernel' + suffix)))
    (resources / 'BUILDINFO.json').write_text(json.dumps(metadata, indent=2) + '\n')
    if macos:
        macos_tui_resources(root, resources)
        info = {'CFBundleDevelopmentRegion': 'en', 'CFBundleDisplayName': 'Achbit', 'CFBundleExecutable': 'Achbit', 'CFBundleIdentifier': 'com.achbite.achbit.gui', 'CFBundleInfoDictionaryVersion': '6.0', 'CFBundleName': 'Achbit', 'CFBundlePackageType': 'APPL', 'CFBundleShortVersionString': version, 'CFBundleVersion': version, 'LSMinimumSystemVersion': '12.0', 'NSHighResolutionCapable': True, 'NSPrincipalClass': 'NSApplication'}
        if debug:
            info.update(CFBundleDisplayName='Achbit Debug', CFBundleName='Achbit Debug', CFBundleIdentifier='com.achbite.achbit.debug')
        info['CFBundleLocalizations'] = ['zh-Hans', 'en']
        info['CFBundleDevelopmentRegion'] = 'zh-Hans'
        info['CFBundleIconFile'] = 'icon.icns'
        shutil.copy2(root / 'shells/achbit-gui/src-tauri/icons/icon.icns', resources / 'icon.icns')
        (app / 'Contents/Info.plist').write_bytes(plistlib.dumps(info))
        for shell in ('CLI', 'TUI'):
            launcher = stage / f'Achbit-{shell}.command'
            command = ('exec "$APP_DIR/Resources/node/bin/node" "$APP_DIR/Resources/tui/window.mjs" --command-window "$@"'
                       if shell == 'TUI' else 'exec "$APP_DIR/MacOS/achbit-cli" "$@"')
            launcher.write_text('''#!/usr/bin/env bash
set -euo pipefail
PACKAGE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
APP_DIR="$PACKAGE_DIR/''' + app_name + '''/Contents"
export ACHBIT_RUNTIME_DIR="$APP_DIR/Resources"
export ACHBIT_KERNEL_BIN="$APP_DIR/MacOS/achbit-kernel"
''' + command + '\n')
            launcher.chmod(0o755)
        if debug:
            launcher = stage / 'achbit-debug'
            launcher.write_text('#!/usr/bin/env bash\nset -euo pipefail\n'
                'PACKAGE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"\n'
                'APP_DIR="$PACKAGE_DIR/Achbit-Debug.app/Contents"\n'
                'export ACHBIT_RUNTIME_DIR="$APP_DIR/Resources"\n'
                'export ACHBIT_KERNEL_BIN="$APP_DIR/MacOS/achbit-kernel"\n'
                'exec "$APP_DIR/MacOS/achbit-cli" debug "$@"\n')
            launcher.chmod(0o755)
        assemble_computer_use(root, args.native, app / "Contents/Helpers", identity)
        sign_app(app, identity, native_components=True)
    if windows:
        (stage / 'package-files.json').write_text(json.dumps(sorted({entry.name for entry in stage.iterdir()} | {'package-files.json', 'README.md'})) + '\n')
    documentation = app_name + '/Contents/Resources/docs/' if macos else 'docs/'
    distribution_doc = 'debug-control.md' if debug else 'distribution.md'
    (stage / 'README.md').write_text((root / 'docs' / distribution_doc).read_text().replace('(product/', '(' + documentation + 'product/'))


# Only program entries belong to the publisher. config/runtime/logs/sessions and
# other user-created entries are never copied, removed or put into the archive.
PROGRAM_ENTRIES = {
    'Achbit-Debug.app', 'Achbit Debug Computer Use.app', 'achbit-debug', 'Achbit-Debug.exe', 'achbit-debug.cmd',
    COMPUTER_USE_APP, WINDOWS_COMPUTER_USE,
    'achbit', 'achbit-cli', 'achbit-tui', 'achbit.cmd', 'achbit-cli.cmd', 'achbit-tui.cmd',
    'Achbit.app', 'Achbit', 'Achbit.exe', 'Achbit-CLI.command', 'Achbit-TUI.command', 'libexec',
    'achbit-cli.bat', 'achbit-tui.bat',
    'achbit-kernel', 'achbit-kernel.exe', 'preinstalled',
    # Owned legacy filenames are removed on upgrade, never copied or launched.
    'achbit-first-party-provider', 'achbit-first-party-provider.exe',
    'achbit-host-web', 'achbit-host-web.exe', 'achbit-cli.exe', 'achbit-tui.exe',
    'node', 'node_modules', 'session-core', 'web', 'web-achbit-gui', 'bwrap', 'WebView2Loader.dll',
    'package-files.json', 'BUILDINFO.json', 'build-info.json', 'build-info.txt', 'README.md', 'README.txt', 'LICENSE', 'licenses', 'THIRD-PARTY.json', 'docs',
}


class WindowsPublishBlocked(OSError):
    """An existing program image cannot be opened for replacement."""


def check_windows_publish(destination, staged_names=()):
    # Check only images the publisher owns. Do not open unrelated user EXEs or DLLs.
    images = {name for name in PROGRAM_ENTRIES.union(staged_names) if name.lower().endswith(('.exe', '.dll'))}
    for name in sorted(images | {'node/bin/node.exe', 'libexec/workspace-git/bin/git.exe'}):
        image = destination / name
        if image.is_file():
            try:
                with image.open('r+b'):  # No truncation or writes. Windows denies this on mapped images.
                    pass
            except OSError as exc:
                if exc.errno not in (errno.EACCES, errno.EPERM, errno.EBUSY, errno.ETXTBSY, errno.EROFS):
                    raise
                raise WindowsPublishBlocked(exc.errno, exc.strerror, str(image)) from exc


def publish(stage, destination, archive=None, installer=None):
    destination.mkdir(parents=True, exist_ok=True)
    lock = app_update_lock(destination) if any(stage.glob('*.app')) else nullcontext()
    with lock:
        publish_entries(stage, destination, archive, installer)


def publish_entries(stage, destination, archive, installer):
    if archive is None:
        existing_apps = [destination / app.name for app in stage.glob('*.app')
                         if (destination / app.name).exists()]
        if existing_apps:
            identity = signing_identity()
            for app in existing_apps:
                require_same_identity(app, identity)
    # Recheck here: a program can start after the initial build preflight.
    if destination.name == 'win64':
        check_windows_publish(destination, (entry.name for entry in stage.iterdir()))
    temporary = Path(tempfile.mkdtemp(prefix='.publish-', dir=destination.parent))
    previous = temporary / 'previous'
    previous.mkdir()
    published = False
    try:
        artifacts = []
        if archive is not None:
            packaged = temporary / archive.name
            if archive.suffix == '.zip':
                with zipfile.ZipFile(packaged, 'w', zipfile.ZIP_DEFLATED, compresslevel=6) as output:
                    for file in sorted(stage.rglob('*')):
                        if file.is_file():
                            output.write(file, str(Path(destination.name) / file.relative_to(stage)))
            else:
                with tarfile.open(packaged, 'w:gz', compresslevel=9) as output:
                    output.add(stage, arcname=destination.name)
            artifacts.append((packaged, archive))
        if installer is not None:
            artifacts.append((installer, destination.parent / installer.name))
        previous_artifacts = temporary / 'artifacts'
        previous_artifacts.mkdir()
        moved_artifacts, installed_artifacts = [], []
        moved, installed = [], []
        try:
            for name in sorted(PROGRAM_ENTRIES | {entry.name for entry in stage.iterdir()}):
                target = destination / name
                if target.exists() or target.is_symlink():
                    target.rename(previous / name)
                    moved.append(name)
            for entry in stage.iterdir():
                entry.rename(destination / entry.name)
                installed.append(entry.name)
            for source, target in artifacts:
                if target.exists():
                    target.rename(previous_artifacts / target.name)
                    moved_artifacts.append(target)
                source.replace(target)
                installed_artifacts.append(target)
            published = True
        except BaseException:
            for target in reversed(installed_artifacts):
                target.unlink()
            for target in reversed(moved_artifacts):
                (previous_artifacts / target.name).rename(target)
            for name in reversed(installed):
                (destination / name).rename(stage / name)
            for name in reversed(moved):
                (previous / name).rename(destination / name)
            raise
    finally:
        if published:
            for app in previous.glob('*.app'):
                retain_live_app(app, destination)
        if published or not any(previous.iterdir()):
            shutil.rmtree(temporary)
        else:
            print(f'Original program files retained at {previous}', file=sys.stderr)
    print(f'Published {destination}')
    if archive is not None:
        print(f'Archive {archive} ({archive.stat().st_size:,} bytes)')
    if installer is not None:
        print(f'Installer {destination.parent / installer.name}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='action', required=True)
    for action in ('guides', 'shared'):
        resources = sub.add_parser(action)
        resources.add_argument('root', type=Path)
        resources.add_argument('destination', type=Path)
        if action == 'shared':
            resources.add_argument('dependency_list', type=Path)
    minimal = sub.add_parser('linux-cli')
    minimal.add_argument('machine', choices=('x86_64', 'aarch64'))
    for name in ('root', 'native', 'output'):
        minimal.add_argument(name, type=Path)
    assembly = sub.add_parser('assemble')
    for name in ('root', 'stage', 'shared', 'native', 'node', 'node-license'):
        assembly.add_argument('--' + name, type=Path, required=True)
    assembly.add_argument('--platform', required=True)
    assembly.add_argument('--webview-loader', type=Path)
    assembly.add_argument('--workspace-git', type=Path)
    assembly.add_argument('--workspace-msys2', type=Path)
    assembly.add_argument('--require-windows-signing', action='store_true')
    check = sub.add_parser('check-windows-publish')
    check.add_argument('destination', type=Path)
    publication = sub.add_parser('publish')
    for name in ('stage', 'destination'):
        publication.add_argument(name, type=Path)
    publication.add_argument('archive', type=Path, nargs='?')
    publication.add_argument('--installer', type=Path)
    args = parser.parse_args()
    if args.action == 'guides':
        copy_guides(args.root, args.destination)
    elif args.action == 'shared':
        shared(args.root, args.destination, args.dependency_list)
    elif args.action == 'linux-cli':
        linux_cli(args.root, args.native, args.output, args.machine)
    elif args.action == 'assemble':
        if args.platform != 'linux-arm64' and native_plugins.bundled() and os.environ.get('ACHBIT_DEV_PREINSTALL') != '1':
            parser.error('Signed desktop preinstalls currently require linux-arm64')
        if args.platform == 'win64' and not args.workspace_git:
            parser.error('Windows runtime assembly requires --workspace-git and its corresponding source.')
        identity = windows_signing.build_identity(args.require_windows_signing) if args.platform == 'win64' else None
        assemble(args, identity)
    elif args.action == 'check-windows-publish':
        check_windows_publish(args.destination)
    else:
        publish(args.stage, args.destination, args.archive, args.installer)


if __name__ == '__main__':
    try:
        main()
    except WindowsPublishBlocked as error:
        chinese = os.environ.get('ACHBIT_DEV_LANGUAGE') == 'zh-CN'
        debug = os.environ.get('ACHBIT_BUILD_KIND') == 'debug'
        message = ('无法发布 Windows 运行目录；请退出使用该目录的程序，或检查文件写权限。' if chinese else
                   'Cannot publish the Windows runtime. Close programs using this directory or check file write access.')
        if debug:
            hint = '调试输出固定在 bin/debug。' if chinese else 'Debug output is fixed at bin/debug.'
        else:
            hint = ('若要保留运行中的版本，可将 ACHBIT_OUTPUT_DIR 设为工作树内新的输出目录，再执行同一构建。' if chinese else
                    'To keep using the current runtime, set ACHBIT_OUTPUT_DIR to a fresh directory in this checkout and rerun the same build.')
        sys.exit(f'{message}\n{error}\n{hint}')
