#!/usr/bin/env bash
# Cross-build the local-only Git used by offline Windows workspace shells. This script
# and BOTH input archives also accompany the resulting executable in the product.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd -P)
: "${2:?usage: build.sh SOURCE_CACHE NEW_OUTPUT_DIRECTORY}"
mkdir -p "$1"; cache=$(cd "$1" && pwd -P)
[[ ! -e "$2" ]] || { echo 'Git build output must be a new directory.' >&2; exit 1; }
mkdir -p "$2"; out=$(cd "$2" && pwd -P)
work=$(mktemp -d); trap 'rm -rf -- "$work"' EXIT
commit=730154c22e58a84361cf27e1c3a7fdfaee756f69
git_tar=git-for-windows-$commit.tar.gz
zlib_tar=zlib-1.4.tar.gz
source_archive() {
  local name=$1 hash=$2 url=$3
  if [[ ! -f "$cache/$name" ]]; then
    curl --fail --location --silent --show-error --proto '=https' --proto-redir '=https' --retry 2 \
      "$url" -o "$work/$name"
    printf '%s  %s\n' "$hash" "$work/$name" | sha256sum -c - >&2
    cp "$work/$name" "$cache/.$name.$$"; mv -f "$cache/.$name.$$" "$cache/$name"
  fi
  # Copy first, then verify the exact bytes extracted and included as source.
  cp "$cache/$name" "$out/source/$name"
  printf '%s  %s\n' "$hash" "$out/source/$name" | sha256sum -c - >&2
}
mkdir -p "$out/bin" "$out/source" "$work/git" "$work/zlib"
source_archive "$git_tar" a421dd6e19eda8a0918547bb4bff7c1aab1a9c26572a75c2a2769dd8f5dc018c "https://codeload.github.com/git-for-windows/git/tar.gz/$commit"
source_archive "$zlib_tar" 02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584 'https://github.com/madler/zlib/releases/download/v1.4/zlib-1.4.tar.gz'
tar xf "$out/source/$zlib_tar" -C "$work/zlib" --strip-components=1
tar xf "$out/source/$git_tar" -C "$work/git" --strip-components=1
cp "$here"/{build.sh,verified-cwd.patch,README.md} "$out/source/"
cp "$work/git/COPYING" "$out/source/Git-COPYING"; cp "$work/zlib/LICENSE" "$out/source/zlib-LICENSE"
export LC_ALL=C SOURCE_DATE_EPOCH=0
cross=x86_64-w64-mingw32-
jobs=$(getconf _NPROCESSORS_ONLN); (( jobs <= 12 )) || jobs=12
make -s -C "$work/zlib" -j"$jobs" -f win32/Makefile.gcc PREFIX="$cross" libz.a
cd "$work/git"
# Extracted sources have no Git metadata. Never derive identity from another checkout.
git apply --check --whitespace=error "$out/source/verified-cwd.patch"; git apply "$out/source/verified-cwd.patch"
printf '%s\n' '2.56.1.windows.2.achbit.5' > version
make -s -j"$jobs" uname_S=MINGW uname_M=x86_64 uname_R=3 MSYSTEM= MINGW_PREFIX=/mingw64 prefix=/mingw64 \
  CC="${cross}gcc" AR="${cross}ar" RC="${cross}windres -O coff" \
  CFLAGS="-O2 -I$work/zlib -ffile-prefix-map=$work=source" LDFLAGS="-L$work/zlib -static -static-libgcc -Wl,--no-insert-timestamp" \
  NO_RUST=1 NO_ICONV=1 NO_GETTEXT=1 NO_OPENSSL=1 NO_CURL=1 NO_EXPAT=1 NO_TCLTK=1 NO_PERL=1 NO_PYTHON=1 \
  USE_LIBPCRE= USE_LIBPCRE2= HAVE_LIBCHARSET_H= git.exe
"${cross}strip" --strip-unneeded -o "$out/bin/git.exe" git.exe
(cd "$out/source"; sha256sum "$git_tar" "$zlib_tar" verified-cwd.patch build.sh > SHA256SUMS)
