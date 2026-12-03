#!/usr/bin/env bash
set -euo pipefail

fail() { printf '%s\n' "$*" >&2; exit 1; }

repo=${GITHUB_REPOSITORY:?Run on the GitHub-hosted release workflow}
validation_run=${VALIDATION_RUN:?Set the Desktop validation run ID}
packaging_run=${PACKAGING_RUN:?Set the Desktop packaging run ID}
[[ $validation_run =~ ^[0-9]+$ && $packaging_run =~ ^[0-9]+$ ]] || fail 'Run IDs must be numeric.'

verified_commit() {
    gh api "repos/$repo/actions/runs/$1" | jq -er --arg repo "$repo" --arg path "$2" '
        if .repository.full_name == $repo and .head_repository.full_name == $repo
           and (.path | split("@")[0]) == $path and .head_branch == "master" and .event == "push"
           and .status == "completed" and .conclusion == "success"
           and (.head_sha | test("^[0-9a-f]{40}$"))
        then .head_sha else error("Expected a successful master push: " + $path) end'
}

commit=$(verified_commit "$packaging_run" .github/workflows/packaging.yml)
validated=$(verified_commit "$validation_run" .github/workflows/ci.yml)
[[ $commit == "$validated" ]] || fail 'Validation and packaging must come from the same commit.'
git merge-base --is-ancestor "$commit" HEAD || fail 'The tested commit is not an ancestor of the release workflow.'

version=$(git show "${commit}:Cargo.toml" | python3 -c \
    'import sys, tomllib; print(tomllib.loads(sys.stdin.read())["workspace"]["package"]["version"])')
[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || fail 'Expected a numeric MAJOR.MINOR.PATCH release version.'
tag=v$version
if git show-ref --quiet --verify "refs/tags/$tag" || gh release view "$tag" -R "$repo" >/dev/null 2>&1; then
    fail "$tag already exists; refusing to overwrite a tag or release."
fi

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
out=$work/assets
mkdir "$out"
gh api "repos/$repo/actions/runs/$packaging_run/artifacts?per_page=100" > "$work/artifacts.json"

collect() {
    local name=$1 artifact id digest archive entry
    shift
    artifact=$(jq -cer --arg name "$name" '
        [.artifacts[] | select(.name == $name and .expired == false)]
        | if length == 1 then .[0] else error("Expected one unexpired artifact: " + $name) end' \
        "$work/artifacts.json")
    id=$(jq -er '.id | tostring | select(test("^[0-9]+$"))' <<< "$artifact")
    digest=$(jq -er '.digest | select(test("^sha256:[0-9a-f]{64}$")) | ltrimstr("sha256:")' <<< "$artifact")
    archive=$work/$name.zip
    gh api "repos/$repo/actions/artifacts/$id/zip" > "$archive"
    printf '%s  %s\n' "$digest" "$archive" | sha256sum --check
    unzip -Z -1 "$archive" | LC_ALL=C sort > "$work/entries"
    printf '%s\n' "$@" | LC_ALL=C sort > "$work/expected"
    diff -u "$work/expected" "$work/entries"
    for entry in "$@"; do
        unzip -p "$archive" "$entry" > "$out/$entry"
        [[ -s $out/$entry ]] || fail "Empty release asset: $entry"
    done
}

verify_uploaded() {
    local uploaded=$1 file hash
    shift
    for file in "$@"; do
        hash=$(sha256sum -- "$file")
        jq -e --arg name "${file##*/}" --arg digest "sha256:${hash%% *}" \
            '[.[] | select(.name == $name and .digest == $digest and .state == "uploaded")] | length == 1' \
            "$uploaded" >/dev/null || fail "Uploaded asset checksum mismatch: ${file##*/}"
    done
}

name=mqtt-explorer-rust
collect license-notices THIRD-PARTY-NOTICES
collect packages-linux-x86_64-glibc "$name-$version-linux-x86_64.tar.gz" "${name}_${version}_amd64.deb" \
    "$name-$version-1.x86_64.rpm" "$name-$version-1-x86_64.pkg.tar.zst" "$name-${version}_1.x86_64.xbps" \
    x86_64-repodata "$name-$version-linux-x86_64.flatpak" "$name-$version-linux-x86_64.AppImage"
collect packages-linux-aarch64-glibc "$name-$version-linux-arm64.tar.gz" "${name}_${version}_arm64.deb" \
    "$name-$version-1.aarch64.rpm" "$name-$version-linux-aarch64.AppImage"
collect packages-linux-loong64-glibc "$name-$version-linux-loong64.tar.gz" "${name}_${version}_loong64.deb"
collect packages-windows-x64 "$name-$version-windows-x64-setup.exe" "$name-$version-windows-x64.exe" "$name-$version-windows-x64.zip"
collect packages-macos-x64 "$name-$version-macos-x64.dmg"
collect packages-macos-arm64 "$name-$version-macos-arm64.dmg"
collect packages-alpine-x86_64 "$name-$version-r0.apk"
collect packages-linyaps-x86_64 "$name-$version-x86_64.uab"
collect packages-linyaps-arm64 "$name-$version-arm64.uab"
collect packages-linyaps-loong64 "$name-$version-loong64.uab"
collect packages-linux-slackware-nix-x86_64 "$name-$version-x86_64-1.txz" "$name-$version-nix-x86_64-linux.tar.xz"
git show "${commit}:LICENSE" > "$out/LICENSE"
assets=("$out"/*)
(cd "$out"; sha256sum -- "${assets[@]##*/}") > "$work/SHA256SUMS.txt"
mv "$work/SHA256SUMS.txt" "$out/"
assets=("$out"/*)

cat > "$work/notes.md" <<'EOF'
MQTT Explorer Rust is an independent native desktop client for MQTT 3.1.1 and 5.0. This is a functional-alpha release, not a v1 compatibility guarantee.

MQTT Explorer Rust uses its own data directory and credential namespace. On first startup it can import saved connections from the classic Electron MQTT Explorer; it does not import message history or global preferences. The connection list includes the public `test.mosquitto.org` example without connecting automatically.

### Downloads

| Target | Choose |
| --- | --- |
| Windows x64 | `*-setup.exe` for per-user installation, the portable `.zip` with the Agent CLI, or the standalone GUI `.exe` |
| macOS | `*-arm64.dmg` for Apple Silicon, `*-x64.dmg` for Intel. Drag the app into Applications. |
| Debian 12 | `*_amd64.deb` (x86-64) or `*_arm64.deb` (ARM64) |
| Debian Forky, LoongArch64 | `*_loong64.deb` or `*-linux-loong64.tar.gz` (package and version checks under QEMU) |
| Fedora 44 | `*.x86_64.rpm` or `*.aarch64.rpm` |
| Arch Linux x86-64 | `*.pkg.tar.zst` |
| Void Linux x86-64 glibc | Keep the `.xbps` and `x86_64-repodata` in the same local repository directory. |
| Alpine 3.23 x86-64 | Native musl `.apk` for Alpine Linux, not Android |
| Other x86-64 / ARM64 glibc desktops | `.tar.gz` for the native executable, or `.AppImage` on hosts with compatible system `libfuse3` even for `--appimage-extract-and-run` |
| Flatpak x86-64 | Standalone `.flatpak` bundle (Freedesktop Platform 26.08 required) |
| Linyaps | Installable `.uab` for x86-64, ARM64, and LoongArch64 (Deepin 25.2.2 base) |
| Slackware-current x86-64 | `.txz` |
| Nix x86-64 Linux | `*-nix-x86_64-linux.tar.xz` with import instructions |

All application packages use the unchanged classic application icon, attributed in `THIRD-PARTY-NOTICES`. The Windows executables and Linux binaries are unsigned. The macOS bundles are ad-hoc signed and not notarized. See `SHA256SUMS.txt` for checksums.

The native tarball executables target glibc 2.17 (x86-64/ARM64) or 2.36 (LoongArch64). On Debian 9 and 10, CI checks that the x86-64 and ARM64 tarballs load and report their version; that does not make the DEB/AppImage or the old graphical stack supported. LoongArch64's 2.36 check uses QEMU, not native hardware.

The checks do not validate every graphics driver, broker, keyring, or desktop integration.

UOS Store drafts are prepared separately; they are not automatically submitted for review.

The original implementation is licensed under CC BY-ND 4.0. Bundled dependencies and assets retain their own terms; see `LICENSE` and `THIRD-PARTY-NOTICES`.
EOF
printf '\n[Desktop validation](https://github.com/%s/actions/runs/%s) and [package checks](https://github.com/%s/actions/runs/%s) passed for `%s`. See the [packaging guide](https://github.com/%s/blob/%s/packaging/README.md).\n' \
    "$repo" "$validation_run" "$repo" "$packaging_run" "$commit" "$repo" "$commit" >> "$work/notes.md"

gh release create "$tag" -R "$repo" --draft --target "$commit" \
    --title "MQTT Explorer Rust $tag" --notes-file "$work/notes.md" "${assets[@]}"
gh api --paginate "repos/$repo/releases?per_page=100" | jq -ces --arg tag "$tag" --arg commit "$commit" '
    [ .[][] | select(.tag_name == $tag) ]
    | if length == 1 and .[0].draft and (.[0].prerelease | not) and .[0].target_commitish == $commit
      then .[0].assets else error("Unexpected draft release state") end' > "$work/uploaded.json"
[[ $(jq 'length' "$work/uploaded.json") -eq ${#assets[@]} ]] || fail 'Unexpected draft asset count.'
verify_uploaded "$work/uploaded.json" "${assets[@]}"

tag_commit=$(gh api --method POST "repos/$repo/git/refs" \
    -f "ref=refs/tags/$tag" -f "sha=$commit" --jq .object.sha)
[[ $tag_commit == "$commit" ]] || fail "Tag points to an unexpected commit: $tag_commit"
gh release edit "$tag" -R "$repo" --draft=false --latest
if [[ -n ${GITHUB_OUTPUT:-} ]]; then
    printf 'tag=%s\ncommit=%s\n' "$tag" "$commit" >> "$GITHUB_OUTPUT"
fi
