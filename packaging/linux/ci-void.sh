#!/bin/sh
set -eu

version=${PACKAGE_VERSION:?Set PACKAGE_VERSION from package metadata}
stage=/output/linux-stage
out=/output/linux
repo=https://repo-de.voidlinux.org/current
sh /source/packaging/linux/void/package.sh "$stage" "$version" "$out"
xbps-install --ignore-conf-repos --repository="$out" --repository="$repo" -Sy mqtt-explorer-rust
cmp "$stage/usr/bin/mqtt-explorer-rust" /usr/bin/mqtt-explorer-rust
sh /source/packaging/linux/verify-icon.sh /usr/share
mqtt-explorer-rust --version
