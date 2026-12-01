#!/bin/sh
set -eu
umask 022
export LC_ALL=C TERM=dumb

die() { printf 'Slackware CI: %s\n' "$*" >&2; exit 1; }

[ "$#" -eq 3 ] || die 'usage: ci.sh STAGE VERSION OUTPUT_DIRECTORY'
[ "$(id -u)" -eq 0 ] && [ -f /.dockerenv ] && [ -f /etc/slackware-version ] && [ "$(uname -m)" = x86_64 ] ||
    die 'run as root inside a disposable x86-64 Slackware Docker container'
stage=$(realpath -e -- "$1")
version=$2
output=$(realpath -e -- "$3")
[ -d "$output" ] || die 'OUTPUT_DIRECTORY must be an existing directory'
printf '%s\n' "$version" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ||
    die 'VERSION must be MAJOR.MINOR.PATCH'
recipe=$(cd -- "$(dirname -- "$0")" && pwd -P)

app=mqtt-explorer-rust
archive=$app-$version-x86_64-1.txz
binary=usr/bin/$app
desktop=usr/share/applications/io.github.hanhan666666.MQTTExplorerRust.desktop
icon=usr/share/icons/hicolor/256x256/apps/io.github.hanhan666666.MQTTExplorerRust.png
doc=usr/share/doc/$app
documents='LICENSE THIRD-PARTY-NOTICES USER-GUIDE.md EVALUATION.md ICON-NOTICE.txt'
[ -x "$stage/$binary" ] && [ -s "$stage/$desktop" ] || die 'STAGE must contain the Linux executable and desktop entry'
for file in $documents; do
    [ -s "$stage/$doc/$file" ] || die "missing staged document: $file"
done
for path in "/$binary" "/$desktop" "/$icon" "/$doc" "$output/$archive"; do
    [ ! -e "$path" ] && [ ! -L "$path" ] || die "refusing to overwrite: $path"
done

work=$(mktemp -d /tmp/mqtt-slackware-ci.XXXXXXXX)
pending=
cleanup() {
    rm -rf -- "$work"
    if [ -n "$pending" ]; then rm -f -- "$pending/$archive"; rmdir -- "$pending"; fi
}
trap cleanup 0
mkdir -m700 "$work/keyring"
mkdir "$work/certs" "$work/deps" "$work/package" "$work/home"

bootstrap=http://slackware.osuosl.org/slackware64-current
key_fingerprint=EC5649DA401E22ABFA6736EF6A4463C040102233
wget -nv --timeout=20 --tries=2 -O "$work/GPG-KEY" "$bootstrap/GPG-KEY"
gpg1 --batch --homedir "$work/keyring" --import "$work/GPG-KEY"
fingerprints=$(gpg1 --batch --homedir "$work/keyring" --with-colons --fingerprint)
[ "$(printf '%s\n' "$fingerprints" | awk -F: '$1 == "fpr" {print $10}')" = "$key_fingerprint" ] ||
    die 'Slackware package signing key fingerprint mismatch'

verify_pkg() {
    printf '%s  %s\n' "$1" "$2" | sha256sum --check &&
        gpgv1 --homedir "$work/keyring" --keyring "$work/keyring/pubring.gpg" "$2.asc" "$2"
}

ca=ca-certificates-20261118-noarch-1.txz
ca_url=$bootstrap/slackware64/n/$ca
wget -nv --timeout=20 --tries=2 -O "$work/$ca" "$ca_url"
wget -nv --timeout=20 --tries=2 -O "$work/$ca.asc" "$ca_url.asc"
verify_pkg b037c047dbe4075dae4145cd481f66c52e07d90afceb1b1cdd852ba223c4e17b "$work/$ca"
tar -xf "$work/$ca" -C "$work/certs" usr/share/ca-certificates/mozilla
cat "$work/certs/usr/share/ca-certificates/mozilla/"*.crt > "$work/ca-bundle.pem"

fetch_pkg() {
    pkg_path=$1
    pkg_digest=$2
    pkg_file=$work/deps/${pkg_path##*/}
    for mirror in https://slackware.osuosl.org/slackware64-current \
        https://slackware.uk/cumulative/slackware64-current; do
        pkg_url=$mirror/slackware64/$pkg_path
        if wget -nv --https-only --timeout=20 --tries=2 --ca-certificate="$work/ca-bundle.pem" -O "$pkg_file" "$pkg_url" &&
            wget -nv --https-only --timeout=20 --tries=2 --ca-certificate="$work/ca-bundle.pem" -O "$pkg_file.asc" "$pkg_url.asc" &&
            verify_pkg "$pkg_digest" "$pkg_file"; then
            return 0
        fi
    done
    die "could not fetch the exact signed dependency: $pkg_path"
}

while read -r digest dependency; do
    fetch_pkg "$dependency" "$digest"
done <<'EOF'
b65c6a5070548305fa53df7c0db71d68fdc9e526a1d5515d8ee61c8f8068936a d/binutils-2.47-x86_64-1.txz
cb780fb11f45945e9bf0d903088501e9eeab5eae4bd2c3c74d2fb1d474a8c4be l/elfutils-0.197-x86_64-1.txz
bf445681b8d3b7e5407aef9589713b9d481704470ef86962aa41b83216dc6b5e l/brotli-1.2.1-x86_64-1.txz
2b6a3f771abb570eecf9deac1632de02eb7d46828d05735dbee16ac1d1629e5d n/cyrus-sasl-2.1.28-x86_64-6.txz
61f8f3d69f1e28e9cbb85581d21fc421df52c36a9f28a1ba31a7b6f8987f2a3b n/nghttp2-1.71.0-x86_64-1.txz
3aed85f4ca1dba60d3d44e2d1234b0c6f80c9d2359f1985fe02937622fbe86d4 n/nghttp3-1.19.0-x86_64-1.txz
f8a4b1382e60f0f1f2ce6bb96aa1f5b089c8cb9ff5d6d42f357d3ee9c566e4dd n/ngtcp2-1.26.0-x86_64-1.txz
0d7e110029569e3de59545ae7b518bfc4388cfeab2b37e347eea43595fba4e6c x/libXau-1.0.12-x86_64-2.txz
191aacf8c390ed5a29ec4263dcf7fae1002a12524dd4b8e49b4e15fec0b53386 x/libXdmcp-1.1.5-x86_64-2.txz
92a4a23195a16159d53d85ede0720fb47fc41c911309ac8cf7736415e89421f9 x/libxcb-1.17.0-x86_64-2.txz
73c461a8d1ba804e4ed37f8723867fbea39621ec86388a44c152693270effb8f l/libxkbcommon-1.13.2-x86_64-2.txz
4628f522dedbca910c08cf3440c589b64f1de1b1926d968c301c4ec03f788c61 a/dbus-1.16.4-x86_64-1.txz
EOF
upgradepkg --install-new --reinstall "$work/deps/"*.txz
readelf --version >/dev/null

sh "$recipe/package.sh" "$stage" "$version" "$work/package"
pkg=$work/package/$archive
xz --test "$pkg"
installpkg "$pkg"
cmp "$stage/$binary" "/$binary"
cmp "$stage/$desktop" "/$desktop"
sh "$recipe/../verify-icon.sh" /usr/share
for file in $documents; do cmp "$stage/$doc/$file" "/$doc/$file"; done
libraries=$(ldd "/$binary")
printf '%s\n' "$libraries"
case "$libraries" in *'not found'*) die 'installed executable has unresolved shared libraries' ;; esac
reported=$(HOME="$work/home" timeout 20 "/$binary" --version)
[ "$reported" = "MQTT Explorer Rust $version" ] || die "unexpected installed version: $reported"
printf '%s\n' "$reported"
removepkg "${archive%.txz}"
for path in "/$binary" "/$desktop" "/$icon"; do
    [ ! -e "$path" ] && [ ! -L "$path" ] || die "uninstall left: $path"
done
for file in $documents; do
    [ ! -e "/$doc/$file" ] && [ ! -L "/$doc/$file" ] || die "uninstall left: /$doc/$file"
done

pending=$(mktemp -d -- "$output/.slackware-ci.XXXXXXXX")
install -m644 -- "$pkg" "$pending/$archive"
ln -T -- "$pending/$archive" "$output/$archive"
printf 'Verified and created %s\n' "$output/$archive"
