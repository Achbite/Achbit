"""Opt-in macOS boundary for an isolated Debug preview trial, inherited by Shell children."""
from pathlib import Path
import subprocess


def preview_sandbox(app: Path, state: Path) -> list[str]:
    """Prefix the staged kernel and CLI commands. Put state and examples outside the real home."""
    bundle = app.resolve(strict=True)
    temporary = Path('/private/tmp')
    if not bundle.is_relative_to(temporary) or bundle.name != 'Achbit-Debug.app':
        raise ValueError('Select an isolated Achbit-Debug.app copy in /private/tmp.')
    state = state.resolve()
    if not state.is_relative_to(bundle.parent) or state == bundle.parent:
        raise ValueError('Place the private test state alongside the staged bundle.')
    contents = bundle / 'Contents'
    runtime = [contents / 'MacOS' / name for name in ('achbit-kernel', 'achbit-cli')]
    runtime.append(contents / 'Resources/node/bin/node')
    if not all(path.is_file() and path.resolve().is_relative_to(contents) for path in runtime):
        raise ValueError('The staged Debug runtime is incomplete.')
    # The kernel creates a hard link to itself here for managed Shell commands.
    runtime.append(state / 'data/agent-runtime/shell-owner.image')
    # Check the inherited execution boundary before opening a session. Never probe a real browser.
    profile = """
(version 1)
(allow default)
(deny file-read* file-write* (subpath (param "HOME_DIR")) (subpath "/Applications"))
(deny process-exec
  (require-not (require-any (subpath "/bin") (subpath "/usr/bin") (subpath "/usr/sbin") (subpath "/sbin")
    (literal (param "KERNEL")) (literal (param "CLI")) (literal (param "NODE")) (literal (param "OWNER")))))
(deny process-exec (literal "/usr/bin/open") (literal "/usr/bin/osascript") (literal "/usr/bin/security")
  (literal "/usr/bin/automator") (literal "/usr/bin/shortcuts") (literal "/bin/launchctl"))
(deny mach-lookup (global-name "com.apple.coreservices.launchservicesd") (global-name "com.apple.lsd.mapdb"))
"""
    prefix = ['/usr/bin/sandbox-exec', '-D', f'HOME_DIR={Path.home().resolve()}']
    for name, path in zip(('KERNEL', 'CLI', 'NODE', 'OWNER'), runtime):
        prefix.extend(['-D', f'{name}={path.resolve()}'])
    prefix.extend(['-p', profile])
    probe = '/usr/libexec/path_helper'
    subprocess.run([probe, '-s'], capture_output=True, check=True)
    check = subprocess.run(prefix + ['/bin/sh', '-c', '/bin/echo allowed && "$1" -s', 'probe', probe],
                           cwd=temporary, env={'LC_ALL': 'C'}, capture_output=True, text=True)
    if check.returncode != 126 or check.stdout.strip() != 'allowed' or 'Operation not permitted' not in check.stderr:
        raise RuntimeError(f'Cannot enforce preview sandbox ({check.returncode}): {check.stderr[:240]}')
    return prefix
