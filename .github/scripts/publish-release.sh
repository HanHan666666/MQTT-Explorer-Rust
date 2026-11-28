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

name=mqtt-explorer-next
collect license-notices THIRD-PARTY-NOTICES
collect packages-windows-x64 "$name-$version-windows-x64-setup.exe" "$name-$version-windows-x64.exe"
collect packages-macos-x64 "$name-$version-macos-x64.dmg"
collect packages-macos-arm64 "$name-$version-macos-arm64.dmg"
collect packages-linux-x86_64-glibc "$name-$version-linux-x86_64.tar.gz" "${name}_${version}_amd64.deb" \
    "$name-$version-1.x86_64.rpm" "$name-$version-1-x86_64.pkg.tar.zst" "$name-${version}_1.x86_64.xbps" \
    x86_64-repodata "$name-$version-linux-x86_64.flatpak"
collect packages-alpine-x86_64 "$name-$version-r0.apk"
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
| Debian x86-64 | `*_amd64.deb`, tested on Debian 12 |
| Fedora x86-64 | `*.rpm`, tested on Fedora 44 |
| Arch Linux x86-64 | `*.pkg.tar.zst` |
| Void Linux x86-64 glibc | Keep the `.xbps` and `x86_64-repodata` in the same local repository directory. |
| Alpine 3.23 x86-64 | Native musl `.apk` for Alpine Linux, not Android |
| Other x86-64 glibc desktops | `.tar.gz` (glibc 2.36 or newer) or the standalone `.flatpak` (Freedesktop Platform 26.08 required) |

The Windows executables and Linux binaries are unsigned. The macOS bundles are ad-hoc signed and not notarized. See `SHA256SUMS.txt` for checksums.

The checks do not establish upgrade compatibility or validate every graphics driver, broker, keyring, or desktop integration.

No app-store submissions were made. AppImage, Linyaps, Slackware, and Nix are not distributed in this release.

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
for file in "${assets[@]}"; do
    filename=${file##*/}
    hash=$(sha256sum -- "$file")
    jq -e --arg name "$filename" --arg digest "sha256:${hash%% *}" \
        '[.[] | select(.name == $name and .digest == $digest and .state == "uploaded")] | length == 1' \
        "$work/uploaded.json" >/dev/null || fail "Draft asset checksum mismatch: $filename"
done

tag_commit=$(gh api --method POST "repos/$repo/git/refs" \
    -f "ref=refs/tags/$tag" -f "sha=$commit" --jq .object.sha)
[[ $tag_commit == "$commit" ]] || fail "Tag points to an unexpected commit: $tag_commit"
gh release edit "$tag" -R "$repo" --draft=false --latest
