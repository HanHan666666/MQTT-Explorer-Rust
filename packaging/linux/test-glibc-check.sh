#!/usr/bin/env bash
set -euo pipefail

source "$(dirname -- "${BASH_SOURCE[0]}")/architecture.sh"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cd -- "$scratch"

expect_rejection() {
    if "$@" >check.log 2>&1; then
        echo "Unexpected ABI check success: $*" >&2
        cat check.log >&2
        exit 1
    fi
}

printf '%s\n' 'int main(void) { return 0; }' > main.c
cc main.c -o native
linux_validate_elf native gnu "$(uname -m)"
required=$(linux_glibc_requirement native)
linux_check_glibc_max native "$required"
expect_rejection linux_check_glibc_max native 2.1
expect_rejection linux_check_glibc_max main.c 2.17

printf '%s\n' 'int imported(void) { return 0; }' > imported.c
printf '%s\n' 'int imported(void);' 'int main(void) { return imported(); }' > consumer.c
for requirement in 2.9 2.16 2.29; do
    printf 'GLIBC_%s { imported; };\n' "$requirement" > imported.map
    cc -nostdlib -shared -fPIC imported.c -Wl,--version-script=imported.map -o "libimported-$requirement.so"
    cc -nostdlib -fPIE -pie -Wl,-e,main consumer.c "./libimported-$requirement.so" -o "consumer-$requirement"
done
arch=$(uname -m)
[[ $(linux_deb_runtime "$arch" consumer-2.9 consumer-2.9) == 'libc6 (>= 2.9), libgcc1 | libgcc-s1' ]]
[[ $(linux_deb_runtime "$arch" consumer-2.9 consumer-2.16) == 'libc6 (>= 2.16), libgcc1 | libgcc-s1' ]]
[[ $(linux_deb_runtime "$arch" consumer-2.16 consumer-2.9) == 'libc6 (>= 2.16), libgcc1 | libgcc-s1' ]]
expect_rejection linux_deb_runtime unknown consumer-2.9 consumer-2.16
expect_rejection linux_deb_runtime "$arch" consumer-2.9 main.c
expect_rejection linux_deb_runtime "$arch" consumer-2.9 consumer-2.29
grep -F 'consumer-2.29 requires glibc 2.29, above the 2.28 baseline' check.log

printf '%s\n' 'GLIBC_99.99 { native_probe; };' > exports.map
printf '%s\n' '#include <unistd.h>' 'int native_probe(void) { return getpid() > 0; }' > library.c
cc -shared -fPIC library.c -Wl,--version-script=exports.map -o definitions.so
linux_check_glibc_max definitions.so 2.17

lld_dir=$(realpath -- "$(rustc --print target-libdir)/../bin/gcc-ld")
cc -B"$lld_dir" -fuse-ld=lld -fPIE -pie -Wl,--pack-dyn-relocs=relr main.c -o packed
packed_tags=$(LC_ALL=C readelf --dynamic --wide packed)
if [[ $packed_tags != *'(RELR)'* ]]; then
    echo 'The packed-relative-relocation fixture has no DT_RELR tag' >&2
    exit 1
fi
expect_rejection linux_check_glibc_max packed 2.99
grep -F 'uses DT_RELR' check.log
echo 'glibc ABI gate tests passed'
