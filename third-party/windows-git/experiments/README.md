# MSYS2 runtime experiments for Windows Debug

## 3.6.12 with AppContainer support

Use [git-for-windows/msys2-runtime at a8ad84a6](https://github.com/git-for-windows/msys2-runtime/tree/a8ad84a61eae60ca6d792fab917b3ca946e39bed). It includes [AppContainer support](https://github.com/git-for-windows/msys2-runtime/pull/148) and [cygheap relocation on startup conflicts](https://github.com/git-for-windows/msys2-runtime/pull/155). Keep the stock DLL as a control. Apply only [the 3.6.12 patch](msys2-3.6.12-achbit.patch) to the second build. The old 3.6.5 patch below predates upstream support.

For controls, run the same `usr/bin/bash.exe` from [PortableGit 2.98.0-rc2 x64](https://github.com/git-for-windows/git/releases/tag/v2.98.0-rc2.windows.1) with each DLL in a new disposable workspace. Preserve `etc/fstab`, `etc/nsswitch.conf` and the runtime dependencies. Set `agent.windows.gitBashPath` explicitly for each control. A terminal session must actually read stdin and return the expected status.

| Input | SHA-256 |
| --- | --- |
| [Source tarball](https://codeload.github.com/git-for-windows/msys2-runtime/tar.gz/a8ad84a61eae60ca6d792fab917b3ca946e39bed) | `26736eb089e0d5d4e3aa0b4cf9b56f50ec516d729bc9d051c2cc5a9bc3ebc517` |
| `PortableGit-2.98.0-rc2-64-bit.7z.exe` | `c13f2614df47bf2e2630b5a4a16add35af77af422de9b4be1cffc382c43bfb5a` |

### Build the controls

Start in a fresh source tree extracted with `--strip-components=1` for each build. For the stock build leave `PATCH` unset. For the modified build supply the absolute path of `msys2-3.6.12-achbit.patch`. Generate configure files with GNU autotools in the development container.

```bash
set -eu
if test -n "${PATCH:-}"; then
  git apply --check --whitespace=error "$PATCH"
  git apply --whitespace=error "$PATCH"
fi
(cd winsup && autoreconf -fiv)
```

Transfer the generated tree as a tar archive to a new native MSYS2 x64 build directory named `src`. Use GCC 16.2 and the MSYS development toolchain listed below. From the parent of `src` in the isolated MSYS shell run the following commands.

```bash
set -eu
export PATH=/usr/bin:/bin LC_ALL=C.UTF-8 MSYSTEM=MSYS
export CFLAGS='-O2 -pipe -g0 -DCYGPORT_RELEASE_INFO=3.6.12' CXXFLAGS='-O2 -pipe -g0'
mkdir cygbld
cd cygbld
bash ../src/configure --prefix=/usr --build=x86_64-pc-cygwin --sysconfdir=/etc \
  --with-cross-bootstrap --disable-doc \
  --with-msys2-runtime-commit=a8ad84a61eae60ca6d792fab917b3ca946e39bed
make -j8 all-target-newlib configure-target-winsup
cd x86_64-pc-cygwin/winsup/cygwin
make -j6 child_info_magic.h shared_info_magic.h globals.h localtime.patched.c msys.def
make -j8 CXXFLAGS="$CXXFLAGS -std=gnu++17 -Wno-error=unused-but-set-variable" new-msys-2.0.dll
```

Keep the SDK's own DLL untouched.

### Opt in to the private Windows Debug package

From the repository root on Windows, use Python and 7-Zip with a fresh output directory. Use the newly built DLL, the pinned archives above and a staging path visible in the development container.

```powershell
python third-party/windows-git/experiments/stage-debug-msys2.py --portable $archive --source $source --dll $dll --out .task-artifacts/msys2-input
```

From an isolated checkout in the container, build with both variables set. The staging tree contains a per-file manifest, sources for the runtime, patch and licenses. This is a local experiment. Check corresponding source availability for all packaged tools before any redistribution.

```bash
ACHBIT_DEBUG_WINDOWS_MXC=1 ACHBIT_DEBUG_MSYS2_DIR=/workspace/.task-artifacts/msys2-input \
  bash ./build.sh -debug --stage package-windows
```

Select Windows MXC and Git Bash in the Debug settings and leave the custom Git Bash path empty. An explicit path overrides the private copy. LPAC remains the default. The offline shim uses the bundled Git's [verified prefix handling](../README.md) for `status`, `ls-files`, `rev-parse`, simple repository diffs and local config reads. It preserves native discovery for nested repositories and explicit Git directories.

The current patch retries MSYS directory bookkeeping using list and attribute access under the workspace root on older read-only PSEC builds. It refuses reparse traversal on the retry. Test child process cwd and relative file reads separately from direct Win32 `SetCurrentDirectoryW`, which can still return error 5 on [affected systems](https://github.com/microsoft/mxc/issues/1467). The console thread now consumes only queued terminal signals at the front of the input queue. Test interrupts and suspension after the foreground process is ready, including subsequent input and exit status.

### Earlier patch results on Windows 11 build 26100.9457, Achbit 0.8.4 Debug

| Same RC2 Bash in MXC | RC2 DLL | Stock a8ad84a6 | Patched a8ad84a6 |
| --- | --- | --- | --- |
| Fork, substitution, pipes, pipefail, wait and 20 iterations | Pass | Pass | Pass |
| ConPTY output, read and exit 0/37, pipe, two lines, timeout with reaping | 0/6 | 0/6 | 6/6 |
| `/tmp` resolves to the Shell's private `TMPDIR` | Fail | Fail | Pass |
| Native relative and absolute cwd, `cd -P` and two round trips | 0/5 | 0/5 | 0/5 |
| Complete 25-case run | 13/25 | 13/25 | 20/25 |

With Win32k disabled the optional keyboard layout probe tried to load User32. Skipping that probe alone exposed a second problem. The console signal thread consumed ordinary keys, then tried to put them back using `WriteConsoleInputW`. Access was denied and the thread kept the input mutex. The patch keeps the default left Alt binding on headless processes and leaves console reads to MSYS read/select in AppContainers. This affects any AppContainer using this experimental DLL. Asynchronous interrupts during foreground jobs and full interactive job control still need qualification. The `usertemp` mount uses the existing absolute `TMPDIR` for Achbit AppContainer shells. No extra UI capability, parent path or filesystem permission is requested.

Reading `child/marker` worked, but `SetCurrentDirectoryW` returned error 5 even from a native probe started directly by PS7. RC2 Git identified the root repository and failed `git -C child` with exit 128. Achbit's bundled Git returned `child/` for the prefix. On the default LPAC backend all 25 patched commands passed. The separate cleanup check detected changed DACL inheritance on four of six fixture paths with both RC2 and patched runtimes. Keep that result separate from command success.

## Historical 3.6.5 private object experiment

This patch is for a separate lab build of [git-for-windows/msys2-runtime at 22c95533](https://github.com/git-for-windows/msys2-runtime/tree/22c9553388114c3178f1f3e0e24db123c68d313a). Achbit's Git build and Windows packages do not apply it or ship the resulting DLL. Keep the executable and DLL in a disposable test tree. Never replace the installed copy.

The stock runtime asks for a global directory during [shared memory initialization](https://github.com/git-for-windows/msys2-runtime/blob/22c9553388114c3178f1f3e0e24db123c68d313a/winsup/cygwin/mm/shared.cc#L32-L98). In the AppContainer prototype, both directory handles are scoped to the calling container via [GetAppContainerNamedObjectPath](https://learn.microsoft.com/en-us/windows/win32/api/securityappcontainer/nf-securityappcontainer-getappcontainernamedobjectpath). Internal pipe pairs use the [LOCAL pipe namespace](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createnamedpipea) and the container token's default security descriptor. The process tracker retains a non-inheritable read end. A headless console keeps the default Alt key mask without loading User32 for keyboard layout detection. This experiment does not alter the MXC policy.

### Reproduction

Use a clean extract of the [source archive](https://codeload.github.com/git-for-windows/msys2-runtime/tar.gz/22c9553388114c3178f1f3e0e24db123c68d313a) with SHA-256 `f353799951c4de7aebbde66c01139632ce0c5fed8064a8796e9925f4dceec853`. Set `PATCH` to the absolute path to `msys2-private-objects.patch`. From the extracted source, apply the patch and generate the missing configure files with GNU autotools.

```bash
git apply --check --whitespace=error "$PATCH"
git apply "$PATCH"
(cd winsup && autoreconf -fiv)
```

The DLL requires the native MSYS compiler. The Achbit container's MinGW Git compiler targets a different ABI. Use an isolated x64 MSYS2 build environment with GCC, binutils, make, MSYS2 development headers, the w32api headers and runtime, Perl, patch, gawk, cocom, gperf and the normal Unix build utilities. The experiment used GCC 16.2, C++17 for code requiring relaxed constexpr and a targeted warning exception for unused-but-set variables in upstream code.

```bash
set -eu
export LC_ALL=C.UTF-8
export CFLAGS='-O2 -pipe -g0 -DCYGPORT_RELEASE_INFO=3.6.5'
export CXXFLAGS='-O2 -pipe -g0'
mkdir build
cd build
bash ../configure --prefix=/usr --build=x86_64-pc-cygwin --sysconfdir=/etc \
  --with-cross-bootstrap --disable-doc \
  --with-msys2-runtime-commit=22c9553388114c3178f1f3e0e24db123c68d313a
make -j8 all-target-newlib configure-target-winsup
cd x86_64-pc-cygwin/winsup/cygwin
make -j6 child_info_magic.h shared_info_magic.h globals.h localtime.patched.c msys.def
make -j8 CXXFLAGS="$CXXFLAGS -std=gnu++17 -Wno-error=unused-but-set-variable" new-msys-2.0.dll
```

In a disposable, already readable fixture tree, place the DLL as `Git/usr/bin/msys-2.0.dll` beside the test `bash.exe`. Use the existing `agent.windows.gitBashPath` in an isolated MXC Debug Host. A custom executable path alone does not grant access to adjacent DLLs.

### Limits observed on Windows 11 build 26100.9457

* Git for Windows Bash 5.2.037 imports User32 directly. With this DLL it ran as an explicit PS7 subprocess and accepted ConPTY input. Starting it as the headless Shell still returned `0xC0000142`.
* The separate MSYS2 `bash-5.3.20-3-x86_64` build imports only Kernel32 and the MSYS runtime. It started as the headless Shell and ran packaged Git 2.56.1.windows.2.achbit.4, including subdirectory prefix, listing and status checks. Unapproved writes and parent reads remained denied. The same Bash binary with the stock Git for Windows DLL failed in the global directory initialization.
* Native `cd`, forked pipelines and direct ConPTY shutdown remain unresolved. On the terminal path the test read the input and printed the marker but exited with `0xC0000008`. Pipe creation has not been qualified for nonblocking I/O. Revisit these cases and verify the runtime and Bash ABI together before considering any distribution.
