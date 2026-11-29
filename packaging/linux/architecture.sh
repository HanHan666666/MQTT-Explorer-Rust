linux_deb_arch() {
    case "$1" in
        x86_64) echo amd64 ;;
        aarch64) echo arm64 ;;
        loong64) echo loong64 ;;
        *) echo "Unsupported Linux architecture: $1" >&2; return 2 ;;
    esac
}

linux_tar_arch() {
    if [[ $1 == x86_64 ]]; then echo x86_64; else linux_deb_arch "$1"; fi
}

linux_validate_elf() {
    local executable=$1 libc=$2 arch=$3 interpreter expected_machine elf_headers class machine
    case "$libc:$arch" in
        gnu:x86_64) interpreter=/lib64/ld-linux-x86-64.so.2; expected_machine='Advanced Micro Devices X86-64' ;;
        gnu:aarch64) interpreter=/lib/ld-linux-aarch64.so.1; expected_machine=AArch64 ;;
        gnu:loong64) interpreter=/lib64/ld-linux-loongarch-lp64d.so.1; expected_machine=LoongArch ;;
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
}

linux_glibc_requirement() {
    local versions
    versions=$(LC_ALL=C readelf --version-info --wide -- "$1") || return
    awk '{ for (i = 1; i < NF; i++) if ($i == "Name:" && $(i+1) ~ /^GLIBC_[0-9]/) print substr($(i+1), 7) }' <<< "$versions" |
        sort -V | tail -n 1
}
