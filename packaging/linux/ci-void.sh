#!/bin/sh
set -eu

version=${PACKAGE_VERSION:?Set PACKAGE_VERSION from package metadata}
stage=/output/linux-stage
out=/output/linux
repo=https://repo-de.voidlinux.org/current
sh /source/packaging/linux/void/package.sh "$stage" "$version" "$out"
xbps-install --ignore-conf-repos --repository="$out" --repository="$repo" -Sy mqtt-explorer-next
cmp "$stage/usr/bin/mqtt-explorer-next" /usr/bin/mqtt-explorer-next
mqtt-explorer-next --version
