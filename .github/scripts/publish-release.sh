#!/usr/bin/env bash
set -euo pipefail

fail() { printf '%s\n' "$*" >&2; exit 1; }

repo=${GITHUB_REPOSITORY:?Run on the GitHub-hosted release workflow}
validation_run=${VALIDATION_RUN:?Set the Desktop validation run ID}
packaging_run=${PACKAGING_RUN:?Set the Desktop packaging run ID}
linux_supplement=${LINUX_SUPPLEMENT:-false}
linux_extras=${LINUX_EXTRAS:-false}
[[ $validation_run =~ ^[0-9]+$ && $packaging_run =~ ^[0-9]+$ ]] || fail 'Run IDs must be numeric.'
[[ $linux_supplement == true || $linux_supplement == false ]] || fail 'LINUX_SUPPLEMENT must be true or false.'
[[ $linux_extras == true || $linux_extras == false ]] || fail 'LINUX_EXTRAS must be true or false.'
[[ $linux_supplement == false || $linux_extras == false ]] || fail 'Choose one Linux supplement.'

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
if [[ $linux_supplement == true || $linux_extras == true ]]; then
    tagged=$(gh api "repos/$repo/git/ref/tags/$tag" --jq '.object | select(.type == "commit") | .sha')
    [[ $tagged =~ ^[0-9a-f]{40}$ ]] || fail "Expected a lightweight tag at $tag."
    git diff --exit-code "$tagged" "$commit" -- . ':(exclude).github' ':(exclude)packaging' \
        ':(exclude)README.md' ':(exclude)README.zh-CN.md' ':(exclude)docs/VALIDATION.md' ||
        fail 'The tested application source differs from the existing release tag.'
else
    if git show-ref --quiet --verify "refs/tags/$tag" || gh release view "$tag" -R "$repo" >/dev/null 2>&1; then
        fail "$tag already exists; refusing to overwrite a tag or release."
    fi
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

name=mqtt-explorer-next
uab_x86=$name-$version-x86_64.uab
uab_arm=$name-$version-arm64.uab
uab_loong=$name-$version-loong64.uab
slackware=$name-$version-x86_64-1.txz
nix=$name-$version-nix-x86_64-linux.tar.xz

collect_extras() {
    collect packages-linyaps-x86_64 "$uab_x86"
    collect packages-linyaps-arm64 "$uab_arm"
    collect packages-linyaps-loong64 "$uab_loong"
    collect packages-linux-extras-x86_64 "$slackware" "$nix"
}

file_digest() {
    local hash
    hash=$(sha256sum -- "$1") || return
    printf 'sha256:%s\n' "${hash%% *}"
}

verify_uploaded() {
    local uploaded=$1 file hash
    shift
    for file in "$@"; do
        hash=$(file_digest "$file")
        jq -e --arg name "${file##*/}" --arg digest "$hash" \
            '[.[] | select(.name == $name and .digest == $digest and .state == "uploaded")] | length == 1' \
            "$uploaded" >/dev/null || fail "Uploaded asset checksum mismatch: ${file##*/}"
    done
}

declare -A replace_digest=()

read_public_release() {
    gh api "repos/$repo/releases/tags/$tag" > "$work/release.json"
    jq -e '(.draft | not) and (.prerelease | not) and (.immutable | not)' "$work/release.json" >/dev/null ||
        fail 'Expected an existing mutable, public, non-prerelease release.'
    jq -e '.assets | arrays' "$work/release.json" > "$work/uploaded.json"
}

publish_supplement_assets() {
    local sums=$1 filename file existing id hash
    shift
    local -a selected=() pending=()
    local -A replace_id=()
    (cd "$out"; sha256sum -- "$@" > "$sums")
    read_public_release
    for filename in "$@" "$sums"; do
        file=$out/$filename
        selected+=("$file")
        existing=$(jq -ce --arg name "$filename" '
            [.[] | select(.name == $name)]
            | if length == 0 then "missing" elif length == 1 then .[0] else error("Duplicate release asset") end' \
            "$work/uploaded.json")
        if [[ $existing != '"missing"' ]]; then
            hash=$(file_digest "$file")
            if jq -e --arg digest "$hash" '.state == "uploaded" and .digest == $digest' <<< "$existing" >/dev/null; then
                continue
            fi
            [[ -n ${replace_digest[$filename]:-} ]] || fail "Refusing to replace release asset: $filename"
            id=$(jq -er --arg legacy "${replace_digest[$filename]}" '
                select(.state == "uploaded" and .digest == $legacy) | .id | tostring | select(test("^[0-9]+$"))' \
                <<< "$existing") || fail "Release asset does not match the known legacy build: $filename"
            replace_id[$filename]=$id
        fi
        pending+=("$filename")
    done
    for filename in "${pending[@]}"; do
        if [[ -n ${replace_id[$filename]:-} ]]; then
            gh api --method DELETE "repos/$repo/releases/assets/${replace_id[$filename]}"
        fi
        gh release upload "$tag" -R "$repo" "$out/$filename"
    done
    read_public_release
    verify_uploaded "$work/uploaded.json" "${selected[@]}"
}

if [[ $linux_extras == true ]]; then
    sums=SHA256SUMS-LINUX-EXTRAS.txt
    collect_extras
    if [[ $tag == v0.1.0 && $tagged == 9ccb8d24b84b8e08cc610b6e5a097549c279f189 ]]; then
        replace_digest[$uab_x86]=sha256:b37e5441d6bc9c98c90160d7832b051d416cbf2a43140b4eae757bb4ca5d523c
        replace_digest[$slackware]=sha256:62b7abf1471e86c959964f54e85f38515f207202aa0cb85d4cac703cee47d757
        replace_digest[$nix]=sha256:ac48e19368316710809c5fd8d1dba207de1b3256d6ed2fa638ab0d362e03f9d7
        replace_digest[$sums]=sha256:639fa65717307819f1084019f36572980fcdadf7c13eb17c3595e5ea5478c09f
    fi
    publish_supplement_assets "$sums" "$uab_x86" "$uab_arm" "$uab_loong" "$slackware" "$nix"
    jq -er '.body' "$work/release.json" > "$work/notes.md"
    heading='### Linyaps, Slackware, and Nix builds from GitHub Actions'
    if grep -Fxq "$heading" "$work/notes.md"; then exit 0; fi
    base=https://github.com/$repo/releases/download/$tag
    cat >> "$work/notes.md" <<EOF

$heading

| Format | Downloads |
| --- | --- |
| Linyaps UAB | [x86-64]($base/$uab_x86), [ARM64]($base/$uab_arm), [LoongArch64]($base/$uab_loong) |
| Slackware-current | [x86-64 .txz]($base/$slackware) |
| Nix | [x86-64 Linux archive]($base/$nix) |

The UABs are installable with Linyaps and use the Deepin 25.2.2 base. The LoongArch64 UAB uses a separate Deepin glibc 2.38 build rather than the Forky DEB/tar.gz binary. The UAB checks verify the package contents; they do not establish graphical compatibility on every target. The Nix archive includes instructions for importing the app and fetching its runtime dependencies from the signed Nix cache.

Use [$sums]($base/$sums) for all five downloads. [Desktop validation](https://github.com/$repo/actions/runs/$validation_run) and [package checks](https://github.com/$repo/actions/runs/$packaging_run) passed for packaging commit \`$commit\`, whose application source matches \`$tag\`.
EOF
    gh release edit "$tag" -R "$repo" --notes-file "$work/notes.md"
    exit 0
fi

appimage_x86=$name-$version-linux-x86_64.AppImage
appimage_arm=$name-$version-linux-aarch64.AppImage
tar_arm=$name-$version-linux-arm64.tar.gz
deb_arm=${name}_${version}_arm64.deb
rpm_arm=$name-$version-1.aarch64.rpm
tar_loong=$name-$version-linux-loong64.tar.gz
deb_loong=${name}_${version}_loong64.deb
collect license-notices THIRD-PARTY-NOTICES
collect packages-linux-x86_64-glibc "$name-$version-linux-x86_64.tar.gz" "${name}_${version}_amd64.deb" \
    "$name-$version-1.x86_64.rpm" "$name-$version-1-x86_64.pkg.tar.zst" "$name-${version}_1.x86_64.xbps" \
    x86_64-repodata "$name-$version-linux-x86_64.flatpak" "$appimage_x86"
collect packages-linux-aarch64-glibc "$tar_arm" "$deb_arm" "$rpm_arm" "$appimage_arm"
collect packages-linux-loong64-glibc "$tar_loong" "$deb_loong"

if [[ $linux_supplement == true ]]; then
    notices=THIRD-PARTY-NOTICES-LINUX-MULTIARCH.txt
    sums=SHA256SUMS-LINUX-MULTIARCH.txt
    mv "$out/THIRD-PARTY-NOTICES" "$out/$notices"
    publish_supplement_assets "$sums" "$appimage_x86" "$appimage_arm" "$tar_arm" "$deb_arm" "$rpm_arm" \
        "$tar_loong" "$deb_loong" "$notices"
    jq -er '.body' "$work/release.json" | sed \
        's/^No app-store submissions were made\. AppImage is not distributed in this release\.$/No app-store submissions were made./' \
        > "$work/notes.md"
    base=https://github.com/$repo/releases/download/$tag
    if grep -Fq "[$sums]($base/$sums)" "$work/notes.md"; then exit 0; fi
    cat >> "$work/notes.md" <<EOF

### Linux multi-architecture downloads

| Format | Added downloads |
| --- | --- |
| AppImage | [x86-64]($base/$appimage_x86), [ARM64]($base/$appimage_arm) |
| Debian | [ARM64]($base/$deb_arm), [LoongArch64]($base/$deb_loong) |
| Fedora RPM | [ARM64]($base/$rpm_arm) |
| Binary tar.gz | [ARM64]($base/$tar_arm), [LoongArch64]($base/$tar_loong) |

The ARM64 tests ran natively on Debian 12 and Fedora 44. The LoongArch64 package was built against Debian Forky and checked with QEMU. AppImage was checked in extract-and-run mode. It requires the system FUSE 3 library (\`libfuse3.so.3\`); ordinary mounting also needs \`fusermount3\` and \`/dev/fuse\`.

Use [$sums]($base/$sums) and [$notices]($base/$notices) for these assets. Previously published downloads and their checksums are unchanged.

[Desktop validation](https://github.com/$repo/actions/runs/$validation_run) and [package checks](https://github.com/$repo/actions/runs/$packaging_run) passed for packaging commit \`$commit\`, whose application source matches \`$tag\`.
EOF
    gh release edit "$tag" -R "$repo" --notes-file "$work/notes.md"
    exit 0
fi

collect packages-windows-x64 "$name-$version-windows-x64-setup.exe" "$name-$version-windows-x64.exe"
collect packages-macos-x64 "$name-$version-macos-x64.dmg"
collect packages-macos-arm64 "$name-$version-macos-arm64.dmg"
collect packages-alpine-x86_64 "$name-$version-r0.apk"
collect_extras
git show "${commit}:LICENSE" > "$out/LICENSE"
assets=("$out"/*)
(cd "$out"; sha256sum -- "${assets[@]##*/}") > "$work/SHA256SUMS.txt"
mv "$work/SHA256SUMS.txt" "$out/"
assets=("$out"/*)

cat > "$work/notes.md" <<'EOF'
MQTT Explorer Next is an independent native desktop client for MQTT 3.1.1 and 5.0. This is a functional-alpha release, not a v1 compatibility guarantee.

### Downloads

| Target | Choose |
| --- | --- |
| Windows x64 | `*-setup.exe` for per-user installation, or the portable `.exe` |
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

The Windows executables and Linux binaries are unsigned. The macOS bundles are ad-hoc signed and not notarized. See `SHA256SUMS.txt` for checksums.

The native tarball executables target glibc 2.17 (x86-64/ARM64) or 2.36 (LoongArch64). On Debian 9 and 10, CI checks that the x86-64 and ARM64 tarballs load and report their version; that does not make the DEB/AppImage or the old graphical stack supported. LoongArch64's 2.36 check uses QEMU, not native hardware.

The checks do not establish upgrade compatibility or validate every graphics driver, broker, keyring, or desktop integration.

No app-store submissions were made.

The original implementation is licensed under CC BY-ND 4.0. Bundled dependencies and assets retain their own terms; see `LICENSE` and `THIRD-PARTY-NOTICES`.
EOF
printf '\n[Desktop validation](https://github.com/%s/actions/runs/%s) and [package checks](https://github.com/%s/actions/runs/%s) passed for `%s`. See the [packaging guide](https://github.com/%s/blob/%s/packaging/README.md).\n' \
    "$repo" "$validation_run" "$repo" "$packaging_run" "$commit" "$repo" "$commit" >> "$work/notes.md"

gh release create "$tag" -R "$repo" --draft --target "$commit" \
    --title "MQTT Explorer Next $tag" --notes-file "$work/notes.md" "${assets[@]}"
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
