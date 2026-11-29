#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    echo 'Usage: generate.sh OUTPUT_FILE' >&2
    exit 2
fi

output=$(realpath -m -- "$1")
license_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace=$(cd -- "$license_dir/../.." && pwd)
for tool in cargo jq rustc; do
    command -v "$tool" >/dev/null || { echo "$tool is required" >&2; exit 1; }
done
[[ $(cargo about --version) == 'cargo-about 0.8.4' ]] || {
    echo 'Install cargo-about 0.8.4: cargo install cargo-about --version 0.8.4 --locked' >&2
    exit 1
}
[[ ! -e $output && ! -L $output ]] || { echo "Output already exists: $output" >&2; exit 1; }
[[ -d $(dirname -- "$output") ]] || { echo 'Output directory must exist.' >&2; exit 1; }

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cargo metadata --locked --manifest-path "$workspace/apps/desktop/Cargo.toml" --format-version 1 > "$scratch/metadata.json"
if ! cargo about generate --locked --fail --manifest-path "$workspace/apps/desktop/Cargo.toml" \
    --config "$license_dir/about.toml" "$license_dir/notices.hbs" > "$scratch/notices" 2> "$scratch/diagnostics"; then
    cat -- "$scratch/diagnostics" >&2
    exit 1
fi
cat -- "$scratch/diagnostics" >&2
if grep -q '\[.*ERROR.*\]' "$scratch/diagnostics"; then
    echo 'cargo-about reported errors despite exiting successfully; review them before generating notices.' >&2
    exit 1
fi

crate_directory() {
    local manifest
    manifest=$(jq -er --arg name "$1" --arg version "$2" \
        '[.packages[] | select(.source != null and .name == $name and .version == $version) | .manifest_path] |
        if length == 1 then .[0] else error("expected exactly one locked \($name) \($version)") end' \
        "$scratch/metadata.json") || return
    dirname -- "$manifest"
}

append_license() {
    if [[ ! -s $2 ]]; then
        echo "Missing license for $1: $2" >&2
        exit 1
    fi
    printf '\n-------------------------------------------------------------------------------\n%s\n\n' "$1"
    cat -- "$2"
    printf '\n'
}

assets=$(crate_directory gpui-kit-assets 0.10.0)
aws_lc=$(crate_directory aws-lc-sys 0.47.0)
ring=$(crate_directory ring 0.17.14)
rust_docs=$(rustc --print sysroot)/share/doc/rust
{
    append_license 'Bundled Lucide and Feather icons (gpui-kit-assets 0.10.0)' "$assets/LICENSE-LUCIDE"
    append_license 'Application icon attribution' "$workspace/apps/desktop/resources/ICON-NOTICE.txt"
    append_license 'Bundled AWS-LC (aws-lc-sys 0.47.0)' "$aws_lc/aws-lc/LICENSE"
    append_license 'AWS-LC Fiat Cryptography' "$aws_lc/aws-lc/third_party/fiat/LICENSE"
    for file in LICENSE LICENSE-BoringSSL LICENSE-other-bits third_party/fiat/LICENSE \
        src/polyfill/once_cell/LICENSE-MIT src/polyfill/once_cell/LICENSE-APACHE; do
        append_license "ring 0.17.14 — $file" "$ring/$file"
    done

    cat <<'EOF'

-------------------------------------------------------------------------------
Bundled SQLite and source for MPL-2.0 components

SQLite is distributed in the public domain (https://sqlite.org/copyright.html).
The bundled SQLite amalgamation is available in the locked libsqlite3-sys crate:
https://crates.io/api/v1/crates/libsqlite3-sys/0.40.0/download

Unmodified Source Code Form for MPL-2.0 components in the locked graph:
https://crates.io/api/v1/crates/cbindgen/0.28.0/download
https://crates.io/api/v1/crates/dwrote/0.11.5/download
https://crates.io/api/v1/crates/option-ext/0.2.0/download
The MPL-2.0 components remain available under that license, not under the
application's CC BY-ND 4.0 license.

Rust 1.98.1 library source: https://github.com/rust-lang/rust/tree/1.98.1/library
EOF
    append_license 'Rust standard library copyright (verbatim upstream HTML)' "$rust_docs/COPYRIGHT-library.html"
    for file in "$rust_docs"/licenses/*.txt; do
        append_license "Rust toolchain notice — ${file##*/}" "$file"
    done
} >> "$scratch/notices"
(set -C; cat -- "$scratch/notices" > "$output")
printf 'Created %s\n' "$output"
