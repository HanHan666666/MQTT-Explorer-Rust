#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

fail() { printf 'Nix package: %s\n' "$*" >&2; exit 1; }

[[ $# == 3 ]] || fail 'usage: package.sh STAGE VERSION OUTPUT_DIRECTORY'
[[ $(uname -sm) == 'Linux x86_64' ]] || fail 'requires an x86-64 Linux Nix environment'
version=$2
[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || fail 'VERSION must be MAJOR.MINOR.PATCH'
stage=$(realpath -e -- "$1")
out=$(realpath -e -- "$3")
[[ -d $out ]] || fail 'OUTPUT_DIRECTORY must be an existing directory'
recipe=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
source "$recipe/../architecture.sh"

app=mqtt-explorer-rust
filename=$app-$version-nix-x86_64-linux.tar.xz
destination=$out/$filename
[[ ! -e $destination && ! -L $destination ]] || fail "output already exists: $destination"
[[ -f $stage/usr/bin/$app && -x $stage/usr/bin/$app ]] || fail "missing staged executable: $stage/usr/bin/$app"
docs=(LICENSE THIRD-PARTY-NOTICES USER-GUIDE.md ICON-NOTICE.txt)
for doc in "${docs[@]}"; do
    [[ -s $stage/usr/share/doc/$app/$doc ]] || fail "missing staged document: $doc"
done

work=$(mktemp -d /tmp/mqtt-nix-package.XXXXXXXX)
pending=
cleanup() {
    rm -rf -- "$work"
    if [[ -n $pending ]]; then rm -f -- "$pending/$filename"; rmdir -- "$pending"; fi
}
trap cleanup EXIT

revision=5b31ff946309736077f0c4ee23bb85d0a0a1c181
nixpkgs_sha256=5d360761fb0eae9d3bb4b8b92db7a924ff2c66e5f051414de520dfe36a63fe66
cache=https://cache.nixos.org
cache_options=(--option substituters "$cache" --option require-sigs true)
prefetched=$(nix-prefetch-url --type sha256 --print-path \
    "https://codeload.github.com/NixOS/nixpkgs/tar.gz/$revision" "$nixpkgs_sha256")
nixpkgs_archive=${prefetched##*$'\n'}
printf '%s  %s\n' "$nixpkgs_sha256" "$nixpkgs_archive" | sha256sum --check --status
source_tree=$work/$app-$version-linux-x86_64
mkdir "$work/nixpkgs" "$work/package" "$source_tree"
tar -xzf "$nixpkgs_archive" -C "$work/nixpkgs" --strip-components=1
pkgs="import $work/nixpkgs { system = \"x86_64-linux\"; }"

tool_paths=$(nix-build -E "let pkgs = $pkgs; in [ pkgs.binutils-unwrapped pkgs.gawk pkgs.xz.bin pkgs.diffutils ]" \
    --no-out-link --option sandbox false "${cache_options[@]}")
mapfile -t tools <<< "$tool_paths"
[[ ${#tools[@]} == 4 && -x ${tools[0]}/bin/readelf && -x ${tools[1]}/bin/awk && -x ${tools[2]}/bin/xz && -x ${tools[3]}/bin/cmp ]] ||
    fail 'could not realise binutils, awk, xz and diffutils'
export PATH="${tools[0]}/bin:${tools[1]}/bin:${tools[2]}/bin:${tools[3]}/bin:$PATH"
linux_validate_elf "$stage/usr/bin/$app" gnu x86_64
sh "$recipe/../verify-icon.sh" "$stage/usr/share"
cp -a -- "$stage/usr" "$source_tree/"

built=$(nix-build "$recipe/default.nix" --arg pkgs "$pkgs" --arg stage "$source_tree" \
    --argstr version "$version" --out-link "$work/result" --option sandbox false "${cache_options[@]}")
[[ $built == /nix/store/* && -x $built/bin/$app ]] || fail 'the derivation did not produce an executable'
for doc in "${docs[@]}"; do
    [[ $(sha256sum < "$built/share/doc/$app/$doc") == "$(sha256sum < "$stage/usr/share/doc/$app/$doc")" ]] ||
        fail "the derivation changed or omitted $doc"
done

nix-store --query --requisites "$built" | sort > "$work/closure"
package=$work/package
grep -Fxv "$built" "$work/closure" > "$package/requisites.txt"
printf '%s\n' "$built" > "$package/store-path.txt"
nix-store --export "$built" > "$package/app.export"
printf '# MQTT Explorer Rust %s for Nix (x86-64 Linux)\n\n' "$version" > "$package/README.md"
cat >> "$package/README.md" <<'EOF'
Requires Nix and runtime dependencies from the signed binary cache at
`https://cache.nixos.org`. This archive exports only the application store
path; it is not an offline installer. Verify the archive SHA-256 against the
release checksums before importing `app.export`, which is not separately signed.

Extract to an empty directory. From there, run as the intended user:

```sh
nix-store --realise $(cat requisites.txt)
```

On multi-user Nix, import into the daemon-owned store as root:

```sh
sudo "$(command -v nix-store)" --import < app.export
```

On single-user Nix, use `nix-store --import < app.export` instead. Then, as the
intended user, install to a legacy profile:

```sh
nix-env --install "$(cat store-path.txt)"
```

If the default profile is managed by `nix profile`, choose a separate legacy
profile with `nix-env --profile PATH --install "$(cat store-path.txt)"`.
The license, third-party notices and user guide are in `share/doc/mqtt-explorer-rust/`
under the installed store path.
EOF
printf '\nNixpkgs revision: `%s`.\n' "$revision" >> "$package/README.md"

archive=$work/$filename
members=(README.md app.export requisites.txt store-path.txt)
tar --mtime=@0 --owner=0 --group=0 --numeric-owner -cJf "$archive" -C "$package" "${members[@]}"
xz --test "$archive"
[[ $(tar -tJf "$archive") == "$(printf '%s\n' "${members[@]}")" ]] || fail 'unexpected archive entries'
mkdir "$work/unpacked" "$work/verify-store" "$work/verify-home"
tar -xJf "$archive" -C "$work/unpacked"

mapfile -t requisites < "$work/unpacked/requisites.txt"
verify_store=$work/verify-store
nix-store --store "$verify_store" "${cache_options[@]}" --realise "${requisites[@]}" >/dev/null
nix --extra-experimental-features nix-command store verify --store "$verify_store" \
    --sigs-needed 1 "${requisites[@]}"
[[ ! -e $verify_store$built ]] || fail 'the app unexpectedly exists before import'
[[ $(nix-store --store "$verify_store" --import < "$work/unpacked/app.export") == "$built" ]] ||
    fail 'archive must import exactly one application store path'
[[ $(nix-store --store "$verify_store" --query --requisites "$built" | sort) == "$(cat "$work/closure")" ]] ||
    fail 'the imported closure differs from the built closure'
nix-store --store "$verify_store" --verify-path "$built"
sh "$recipe/../verify-icon.sh" "$verify_store$built/share"

profile=$work/profile
nix-env --option sandbox false --profile "$profile" --install "$built"
sh "$recipe/../verify-icon.sh" "$profile/share"
reported_version=$(HOME="$work/verify-home" timeout 20 "$profile/bin/$app" --version)
[[ $reported_version == "MQTT Explorer Rust $version" ]] || fail "unexpected installed version: $reported_version"

pending=$(mktemp -d -- "$out/.nix-package.XXXXXXXX")
install -m644 -- "$archive" "$pending/$filename"
ln -T -- "$pending/$filename" "$destination"
printf 'Created %s\n' "$destination"
