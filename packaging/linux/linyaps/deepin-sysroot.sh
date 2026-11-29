#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
    echo 'Usage: deepin-sysroot.sh NEW_SYSROOT SCRATCH_DIRECTORY' >&2
    exit 2
fi
sysroot=$1
scratch=$2
[[ ! -e $sysroot && -d $scratch ]] || { echo 'Expected a new sysroot and existing scratch directory.' >&2; exit 1; }

url='https://community-packages.deepin.com/deepin/beige'
keyring="$scratch/deepin-keyring.deb"
curl -fLsS --retry 3 "$url/pool/main/d/deepin-keyring/deepin-keyring_2025.08.12_all.deb" -o "$keyring"
printf '%s  %s\n' '37add0cee96201453d8b8019b84bf802fd11d61ea9c991e81e1c92f93ae1b3ef' "$keyring" | sha256sum --check
dpkg-deb -x "$keyring" "$scratch/keyring"
key="$scratch/keyring/usr/share/keyrings/deepin-archive-crimson-keyring.gpg"
sources="$scratch/deepin.sources.list"
printf 'deb [arch=loong64 signed-by=%s] %s/ crimson main\n' "$key" "$url" > "$sources"
mkdir -p "$scratch/apt-lists/partial"
options=(-o "Dir::Etc::sourcelist=$sources" -o Dir::Etc::sourceparts=- -o "Dir::State::lists=$scratch/apt-lists" -o APT::Get::List-Cleanup=0)
apt-get "${options[@]}" update
mkdir "$scratch/deepin-debs" "$sysroot"
(
    cd "$scratch/deepin-debs"
    apt-get "${options[@]}" download \
        libc6:loong64 libc6-dev:loong64 linux-libc-dev:loong64 libgcc-s1:loong64 \
        libxcb1:loong64 libxcb1-dev:loong64 libxcb-xkb1:loong64 libxcb-xkb-dev:loong64 \
        libxcb-shape0:loong64 libxcb-shape0-dev:loong64 libxcb-xfixes0:loong64 libxcb-xfixes0-dev:loong64 \
        libxkbcommon0:loong64 libxkbcommon-dev:loong64 libxkbcommon-x11-0:loong64 libxkbcommon-x11-dev:loong64 \
        libx11-6:loong64 libx11-dev:loong64 libx11-xcb1:loong64 libx11-xcb-dev:loong64 \
        libxau6:loong64 libxau-dev:loong64 libxdmcp6:loong64 libxdmcp-dev:loong64 \
        libdbus-1-3:loong64 libdbus-1-dev:loong64 libsystemd0:loong64 libsystemd-dev:loong64 \
        libfontconfig1:loong64 libfontconfig-dev:loong64 libfreetype6:loong64 libfreetype-dev:loong64 \
        libwayland-client0:loong64 libwayland-cursor0:loong64 libwayland-egl1:loong64 libwayland-dev:loong64 \
        libvulkan1:loong64 libvulkan-dev:loong64 libasound2:loong64 libasound2-dev:loong64 \
        libssl3:loong64 libssl-dev:loong64 libexpat1:loong64 libexpat1-dev:loong64 \
        libbz2-1.0:loong64 libbz2-dev:loong64 libpng16-16:loong64 libpng-dev:loong64 \
        libbrotli1:loong64 libbrotli-dev:loong64 zlib1g:loong64 zlib1g-dev:loong64 \
        libzstd1:loong64 liblzma5:loong64 liblz4-1:loong64 libcap2:loong64 libgcrypt20:loong64 \
        libgpg-error0:loong64 libffi8:loong64 libxxhash0:loong64
    sha256sum ./*.deb
    for package in ./*.deb; do dpkg-deb -x "$package" "$sysroot"; done
)
ln -s usr/lib "$sysroot/lib"
ln -s usr/lib64 "$sysroot/lib64"
