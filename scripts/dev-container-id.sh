#!/usr/bin/env bash
# Resolve the name and ownership together. Subsequent operations must use this ID.
set -euo pipefail
source ./scripts/dev-language.sh
name=$1
root=$2
if ! identity=$(docker container inspect -f '{{.Id}} {{index .Config.Labels "com.achbit.project.root"}}' "$name" 2>/dev/null); then
  # Docker still enforces the unique name on a concurrent creation.
  [[ ${3:-} == --optional ]] && exit 0
  dev_printf '[make] Cannot inspect container %s.\n' '[make] 无法检查容器 %s。\n' "$name" >&2
  exit 1
fi
id=${identity%% *}
if [[ ! $id =~ ^[0-9a-f]{64}$ || $identity != "$id $root" ]]; then
  dev_printf '[make] Cannot verify ownership of %s. Choose a different CONTAINER_NAME and ACHBIT_HOST_PORT.\n' \
    '[make] 无法确认容器 %s 属于当前项目。请另选 CONTAINER_NAME 和 ACHBIT_HOST_PORT。\n' "$name" >&2
  exit 1
fi
printf '%s\n' "$id"
