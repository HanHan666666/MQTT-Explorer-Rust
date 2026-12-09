linux_deb_arch() {
    case "$1" in
        x86_64) echo amd64 ;;
        aarch64) echo arm64 ;;
        loong64|loongarch64) echo "$1" ;;
        *) echo "Unsupported Linux architecture: $1" >&2; return 2 ;;
    esac
}

linux_tar_arch() {
    if [[ $1 == x86_64 ]]; then echo x86_64; else linux_deb_arch "$1"; fi
}

linux_validate_elf() {
    local executable=$1 libc=$2 arch=$3 interpreter expected_machine elf_headers class machine flags expected_flags=''
    case "$libc:$arch" in
        gnu:x86_64) interpreter=/lib64/ld-linux-x86-64.so.2; expected_machine='Advanced Micro Devices X86-64' ;;
        gnu:aarch64) interpreter=/lib/ld-linux-aarch64.so.1; expected_machine=AArch64 ;;
        gnu:loong64) interpreter=/lib64/ld-linux-loongarch-lp64d.so.1; expected_machine=LoongArch; expected_flags=0x43 ;;
        gnu:loongarch64) interpreter=/lib64/ld.so.1; expected_machine=LoongArch; expected_flags=0x3 ;;
        musl:x86_64) interpreter=/lib/ld-musl-x86_64.so.1; expected_machine='Advanced Micro Devices X86-64' ;;
        *) echo "Unsupported Linux libc/architecture: $libc/$arch" >&2; return 2 ;;
    esac
    if [[ ! -f "$executable" ]] || ! elf_headers=$(LC_ALL=C readelf -hlW -- "$executable"); then
        echo "Could not read ELF headers from $executable" >&2
        return 1
    fi
    class=$(awk -F ': *' '/^[[:blank:]]*Class:/ {print $2}' <<< "$elf_headers")
    machine=$(awk -F ': *' '/^[[:blank:]]*Machine:/ {print $2}' <<< "$elf_headers")
    if [[ $class != ELF64 || $machine != "$expected_machine" ]]; then
        echo "Expected ELF64 / $expected_machine, got $class / $machine: $executable" >&2
        return 1
    fi
    if [[ $elf_headers != *"[Requesting program interpreter: $interpreter]"* ]]; then
        echo "Expected interpreter $interpreter: $executable" >&2
        return 1
    fi
    if [[ -n $expected_flags ]]; then
        flags=$(awk '/^[[:blank:]]*Flags:/ {sub(/,$/, "", $2); print $2}' <<< "$elf_headers")
        if [[ $flags != "$expected_flags" ]]; then
            echo "Expected LoongArch ELF flags $expected_flags, got $flags: $executable" >&2
            return 1
        fi
    fi
}

linux_glibc_requirement() {
    local versions requirements
    versions=$(LC_ALL=C readelf --version-info --wide -- "$1") || return
    requirements=$(awk '
        /^Version needs section / { needs = 1; next }
        /^Version .* section / { needs = 0 }
        needs {
            for (field = 1; field < NF; field++) {
                if ($field != "Name:" || $(field+1) !~ /^GLIBC_/) continue
                if ($(field+1) !~ /^GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?$/) {
                    print "Unsupported glibc version node: " $(field+1) > "/dev/stderr"
                    exit 1
                }
                print substr($(field+1), 7)
            }
        }
    ' <<< "$versions") || return
    printf '%s\n' "$requirements" | LC_ALL=C sort -V | tail -n 1
}

linux_check_glibc_max() {
    local executable=$1 max=$2 required dynamic
    if ! required=$(linux_glibc_requirement "$executable") ||
        [[ ! $required =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ || ! $max =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]; then
        echo "Missing or unsupported ELF glibc requirement in $executable: ${required:-none}" >&2
        return 1
    fi
    if [[ $(printf '%s\n' "$required" "$max" | LC_ALL=C sort -V | tail -n 1) != "$max" ]]; then
        echo "$executable requires glibc $required, above the $max baseline" >&2
        return 1
    fi
    dynamic=$(LC_ALL=C readelf --dynamic --wide -- "$executable") || return
    if [[ $dynamic =~ \((RELR|RELRSZ|RELRENT)\) ]] || grep -Eq '^ *0x0*(23|24|25)[[:space:]]' <<< "$dynamic"; then
        echo "$executable uses DT_RELR, outside the native Linux release ABI" >&2
        return 1
    fi
    printf '%s requires glibc %s (baseline %s)\n' "$executable" "$required" "$max"
}

linux_deb_glibc_baseline() {
    case "$1" in
        x86_64|aarch64|loongarch64) echo 2.28 ;;
        loong64) echo 2.36 ;;
        *) echo "Unsupported DEB runtime architecture: $1" >&2; return 2 ;;
    esac
}

linux_deb_runtime() {
    local baseline gcc_runtime='libgcc1 | libgcc-s1'
    baseline=$(linux_deb_glibc_baseline "$1") || return
    if [[ $1 == loong64 ]]; then gcc_runtime=libgcc-s1; fi
    printf 'libc6 (>= %s), %s\n' "$baseline" "$gcc_runtime"
}

linux_check_deb_runtime() {
    local arch=$1 executable=$2 cli=$3 baseline
    baseline=$(linux_deb_glibc_baseline "$arch") || return
    linux_validate_elf "$executable" gnu "$arch" &&
        linux_validate_elf "$cli" gnu "$arch" &&
        linux_check_glibc_max "$executable" "$baseline" &&
        linux_check_glibc_max "$cli" "$baseline"
}
