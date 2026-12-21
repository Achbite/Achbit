"""Assemble the optional MSYS2 input on Windows. Never modify the SDK or installed Git."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile


PORTABLE = 'c13f2614df47bf2e2630b5a4a16add35af77af422de9b4be1cffc382c43bfb5a'
SOURCE = '26736eb089e0d5d4e3aa0b4cf9b56f50ec516d729bc9d051c2cc5a9bc3ebc517'
TOOLS = """bash sh awk basename cat chmod cmp comm cp cut cygpath date diff dirname du
echo env expr false find gawk grep head id kill ln ls mkdir mktemp mv paste
printf ps pwd readlink realpath rm rmdir sed seq sha256sum sleep sort stat
stty tail tar tee test touch tr true uname uniq wc whoami xargs""".split()


def verify(path, expected):
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise ValueError(f'Unexpected input digest for {path.name}')


def stage(args):
    verify(args.portable, PORTABLE)
    verify(args.source, SOURCE)
    recipe = Path(__file__).resolve().parent
    if args.out.exists():
        raise ValueError('Choose a new staging directory')
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.out.parent) as tmp:
        base = Path(tmp)
        git = base / 'portable'
        subprocess.run(['7z', 'x', str(args.portable.resolve()), '-o' + str(git), '-y',
                        'usr/bin/*', 'etc/fstab', 'etc/nsswitch.conf', 'LICENSE.txt'], check=True)
        output = base / 'bundle'
        root = output / 'runtime'
        tools = root / 'usr/bin'
        tools.mkdir(parents=True)
        pending = [name + '.exe' for name in TOOLS]
        while pending:
            name = pending.pop()
            if (tools / name).exists():
                continue
            image = args.dll if name == 'msys-2.0.dll' else git / 'usr/bin' / name
            data = image.read_bytes()
            if not data.startswith(b'MZ'):
                raise ValueError(f'Invalid Windows binary {name}')
            (tools / name).write_bytes(data)
            # Collect the MSYS import names from the pinned RC2 images.
            pending.extend(x.decode('ascii').lower() for x in
                           re.findall(rb'\bmsys-[\w.+-]+\.dll(?=\x00)', data, re.I))
        if not (tools / 'msys-2.0.dll').is_file():
            raise ValueError('MSYS runtime missing')
        shutil.copytree(git / 'etc', root / 'etc')
        (root / 'offline').mkdir()
        shutil.copyfile(recipe / 'workspace-git.sh', root / 'offline/git')
        source = output / 'source'
        source.mkdir()
        shutil.copyfile(args.source, source / 'runtime.tar.gz')
        with tarfile.open(args.source) as tar:
            for member in tar:
                if member.name.split('/')[1:] in (['winsup', name] for name in
                                                  ('COPYING', 'COPYING.LIB', 'CYGWIN_LICENSE')):
                    (source / Path(member.name).name).write_bytes(tar.extractfile(member).read())
        shutil.copyfile(git / 'LICENSE.txt', source / 'PortableGit-LICENSE.txt')
        for name in ('msys2-3.6.12-achbit.patch', 'README.md', 'stage-debug-msys2.py', 'workspace-git.sh'):
            shutil.copyfile(recipe / name, source / name)
        entries = sorted(p for p in root.rglob('*') if p.is_file())
        (source / 'SHA256SUMS').write_text(''.join(
            f'{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.relative_to(root).as_posix()}\n' for p in entries
        ), encoding='ascii')
        output.rename(args.out)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ('portable', 'source', 'dll', 'out'):
        parser.add_argument('--' + flag, type=Path, required=True)
    stage(parser.parse_args())
