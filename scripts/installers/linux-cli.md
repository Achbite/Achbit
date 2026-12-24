# Achbit CLI and SSH Host for Linux @MACHINE@

Run `sha256sum -c` followed by the name of the matching `.sha256` file. After it reports `OK`, extract the entire archive
into a private installation directory such as `/opt/achbit`. Keep the files together.
Use glibc @GLIBC@ or newer (including libm and ldd), libgcc_s.so.1, libdbus-1.so.3, /bin/sh, coreutils
and Node.js 20+ with JSON import attributes (20.10+ on the 20.x line, 22 recommended). No Node.js or desktop runtime is bundled.

Run `./achbit-cli --check-env` as the account used by SSH. If necessary, set
`ACHBIT_NODE=/absolute/path/to/node` in that account's non-interactive shell environment.
Check from the client with `ssh devbox /opt/achbit/achbit-cli --check-env`.
For workspace sandbox shell commands, install Bubblewrap and enable user namespaces.
Other tasks such as previewing a file do not require Bubblewrap.

Allow SSH local TCP forwarding to the server's loopback interface. On a computer
with the full Achbit desktop package, run
`achbit-cli ssh connect --host devbox --remote-cli /opt/achbit/achbit-cli --wait`.
To upgrade, stop the Host and replace the whole program directory. Keep user data separate.

## 中文

请核对 SHA-256，整包解压，使用上面列出的系统库。为 SSH 非交互环境准备支持 JSON 导入属性的 Node.js 20+（20.x 最低 20.10，推荐 22）
或设置绝对路径 `ACHBIT_NODE`，先运行 `./achbit-cli --check-env`。
SSH 需允许转发至远端回环地址，工作区沙箱执行 Shell 还需 Bubblewrap 和用户命名空间。
从桌面端连接，升级时先停止 Host，再整体替换程序目录。用户数据另存。
