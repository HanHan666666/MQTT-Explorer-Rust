#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || $(getconf GNU_LIBC_VERSION) != 'glibc 2.17' ]]; then
    echo 'Usage: build-glibc217.sh NEW_EXECUTABLE VERSION (inside native manylinux2014)' >&2
    exit 2
fi

arch=$(uname -m)
rpm_keys=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-CentOS-7
case "$arch" in
    x86_64)
        rustup_sha=4acc9acc76d5079515b46346a485974457b5a79893cfb01112423c89aeb5aa10
        vault=https://vault.centos.org/7.9.2009
        archive_path=7.9.2009
        ;;
    aarch64)
        rustup_sha=9732d6c5e2a098d3521fca8145d826ae0aaa067ef2385ead08e6feac88fa5792
        vault=https://vault.centos.org/altarch/7.9.2009
        archive_path=altarch/7.9.2009
        rpm_keys+=' file:///etc/pki/rpm-gpg/RPM-GPG-KEY-CentOS-7-aarch64'
        ;;
    *) echo "Unsupported glibc 2.17 build architecture: $arch" >&2; exit 2 ;;
esac

output=$(realpath -m -- "$1")
if [[ -e "$output" || -L "$output" ]]; then
    echo "Output already exists: $output" >&2
    exit 1
fi
linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
source "$linux_dir/architecture.sh"
cd -- "$linux_dir/../.."

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/repos"
for repo in os updates; do
    cat > "$scratch/repos/centos-$repo.repo" <<EOF
[centos-$repo]
name=CentOS 7.9.2009 $repo ($arch)
baseurl=$vault/$repo/$arch/
        https://archive.kernel.org/centos-vault/$archive_path/$repo/$arch/
failovermethod=priority
gpgcheck=1
repo_gpgcheck=1
gpgkey=$rpm_keys
EOF
done
yum --setopt="reposdir=$scratch/repos" -y install \
    dbus-devel fontconfig-devel libxkbcommon-devel libxkbcommon-x11-devel

export CARGO_HOME=${CARGO_HOME:-$scratch/cargo}
export RUSTUP_HOME=${RUSTUP_HOME:-$scratch/rustup}
export PATH="$CARGO_HOME/bin:$PATH"
curl -fLsS --retry 3 -o "$scratch/rustup-init" \
    "https://static.rust-lang.org/rustup/archive/1.29.0/$arch-unknown-linux-gnu/rustup-init"
printf '%s  %s\n' "$rustup_sha" "$scratch/rustup-init" | sha256sum --check
chmod 755 "$scratch/rustup-init"
"$scratch/rustup-init" -y --profile minimal --default-toolchain none --no-modify-path
rustup set auto-self-update disable

export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$scratch/target}
cargo build --locked --release -p mqtt-explorer-rust -p mqtt-explorer-cli --jobs "${CARGO_BUILD_JOBS:-4}"
executable="$CARGO_TARGET_DIR/release/mqtt-explorer-rust"
linux_validate_elf "$executable" gnu "$arch"
linux_check_glibc_max "$executable" 2.17
env -u LD_LIBRARY_PATH LD_BIND_NOW=1 timeout 15 "$executable" --version | grep -Fx "MQTT Explorer Rust $2"
install -m755 -- "$executable" "$output"
cli="$CARGO_TARGET_DIR/release/mqtt-explorer-cli"
linux_check_glibc_max "$cli" 2.17
env -u LD_LIBRARY_PATH LD_BIND_NOW=1 timeout 15 "$cli" --version | grep -Fx "mqtt-explorer-cli $2"
install -m755 -- "$cli" "$(dirname -- "$output")/mqtt-explorer-cli"
