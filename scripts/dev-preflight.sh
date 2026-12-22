#!/usr/bin/env bash
# Run before the image build so a host setup error is cheap to correct.
set -euo pipefail
source ./scripts/dev-language.sh
host=$1
container=$2
port=$3
container_port=$4
root=$5

fail() {
  dev_printf "[make] $1\n" "[make] $2\n" "${@:3}" >&2
  exit 1
}

command -v docker >/dev/null || fail \
  'Install Docker with Buildx and add docker to PATH.' \
  '请安装带 Buildx 的 Docker，并将 docker 加入 PATH。'
if [[ "$host" == Darwin ]] && ! command -v python3 >/dev/null; then
  fail 'Install Python 3 for the macOS build bridge.' 'macOS 构建通道需要 Python 3。'
fi
docker buildx version >/dev/null || fail \
  'Enable Docker Buildx and check docker buildx version.' \
  '请启用 Docker Buildx，并运行 docker buildx version 检查。'
os=$(docker info --format '{{.OSType}}') || fail \
  'Check that Docker is running and the selected endpoint is accessible with docker info.' \
  '请确认 Docker 已启动，运行 docker info 检查当前连接和访问权限。'
[[ "$os" == linux ]] || fail \
  'Switch Docker to Linux containers.' '请将 Docker 切换为 Linux 容器模式。'

# An existing container can legitimately own this port. Avoid replacing a
# different checkout or an unrelated container that happens to use our name.
if owner=$(docker container inspect -f '{{index .Config.Labels "com.achbit.project.root"}}' "$container" 2>/dev/null); then
  [[ "$owner" == "$root" ]] || fail \
    'Container %s belongs to another project. Choose a different CONTAINER_NAME and ACHBIT_HOST_PORT.' \
    '容器 %s 已被其他项目使用。请另选 CONTAINER_NAME 和 ACHBIT_HOST_PORT。' "$container"
  if docker container port "$container" "$container_port/tcp" 2>/dev/null | grep -Fxq "127.0.0.1:$port"; then
    exit 0
  fi
fi

# Python is optional on Linux and WSL. Docker still checks the binding at run time.
if command -v python3 >/dev/null; then
  if python3 - "$port" <<'PY'
import socket, sys
with socket.socket() as probe:
    probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        probe.bind(('127.0.0.1', int(sys.argv[1])))
    except OSError as error:
        sys.exit(str(error))
PY
  then exit 0; fi
elif ! command -v nc >/dev/null || ! nc -z -w 1 127.0.0.1 "$port" 2>/dev/null; then
  exit 0
fi
fail 'Cannot bind 127.0.0.1:%s. Set ACHBIT_HOST_PORT to an available port.' \
     '无法绑定 127.0.0.1:%s，请将 ACHBIT_HOST_PORT 设为可用端口。' "$port"
