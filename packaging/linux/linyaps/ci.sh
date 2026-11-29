#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
  echo 'Usage: ci.sh VERSION {x86_64|arm64|loong64} (inside the disposable Arch builder)' >&2
  exit 2
fi

pacman -Syu --noconfirm --needed linyaps jq
ll-builder --version

export HOME=/work/home TMPDIR=/work/tmp XDG_RUNTIME_DIR=/work/run
unset XDG_CACHE_HOME XDG_CONFIG_HOME XDG_DATA_HOME
mkdir -p "$HOME" "$TMPDIR"
mkdir -m700 "$XDG_RUNTIME_DIR"
cd /work
bash /source/packaging/linux/linyaps/package.sh /stage "$1" /output "$2"
