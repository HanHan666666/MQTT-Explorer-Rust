#!/bin/sh
set -eu

if [ "$#" -lt 1 ]; then
    echo 'Usage: verify-startup.sh COMMAND [ARGUMENTS...]' >&2
    exit 2
fi

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export XDG_RUNTIME_DIR="$scratch/runtime"
mkdir -m700 "$XDG_RUNTIME_DIR"
dbus-run-session -- xvfb-run -a timeout 60 "$@" --smoke-test --data-dir "$scratch/data"
