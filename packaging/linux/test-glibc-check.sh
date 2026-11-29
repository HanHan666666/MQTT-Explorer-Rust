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

printf '%s\n' 'GLIBC_99.99 { native_probe; };' > exports.map
printf '%s\n' '#include <unistd.h>' 'int native_probe(void) { return getpid() > 0; }' > library.c
cc -shared -fPIC library.c -Wl,--version-script=exports.map -o definitions.so
linux_check_glibc_max definitions.so 2.17

cc -fPIE -pie -Wl,-z,pack-relative-relocs main.c -o packed
expect_rejection linux_check_glibc_max packed 2.99
echo 'glibc ABI gate tests passed'
