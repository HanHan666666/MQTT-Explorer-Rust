#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    echo 'Usage: verify.sh BUNDLE (as root in disposable Docker or on a GitHub-hosted Actions runner)' >&2
    exit 2
fi
if [[ $EUID != 0 || ( ! -f /.dockerenv && ( ${GITHUB_ACTIONS:-} != true || ${RUNNER_ENVIRONMENT:-} != github-hosted ) ) ]]; then
    echo 'Run this verifier as root in disposable Docker or on a GitHub-hosted Actions runner.' >&2
    exit 2
fi

bundle=$(realpath -e -- "$1")
recipe_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
app_id=io.github.hanhan666666.MQTTExplorerRust
if [[ ! -f $bundle || ! -r $bundle ]]; then
    echo "Expected a readable Flatpak bundle: $bundle" >&2
    exit 2
fi
for tool in dbus-daemon dbus-run-session flatpak id pgrep pkill runuser timeout useradd userdel xauth Xvfb xvfb-run xwininfo; do
    if ! command -v "$tool" >/dev/null; then
        echo "Missing tool in the verification environment: $tool" >&2
        exit 2
    fi
done

work=$(mktemp -d /tmp/mqtt-flatpak-verify.XXXXXXXX)
account="mqtt-verify-$BASHPID"
home="$work/home"
created_user=false
account_uid=
bus_pid=
stop_account_processes() {
    local signal attempt result
    if [[ ! $account_uid =~ ^[1-9][0-9]*$ || $(id -u "$account") != "$account_uid" ]]; then
        echo "Refusing to stop processes: cannot confirm the temporary UID for $account." >&2
        return 1
    fi
    for signal in TERM KILL; do
        for attempt in {1..20}; do
            result=0
            pgrep -U "$account_uid" -u "$account_uid" >/dev/null || result=$?
            case $result in
                0) ;;
                1) return 0 ;;
                *) return "$result" ;;
            esac
            if [[ $signal == KILL || $attempt == 1 ]]; then
                result=0
                pkill --signal "$signal" -U "$account_uid" -u "$account_uid" || result=$?
                if (( result > 1 )); then return "$result"; fi
            fi
            sleep 0.1
        done
    done
    result=0
    pgrep -U "$account_uid" -u "$account_uid" >/dev/null || result=$?
    if (( result == 1 )); then return 0; fi
    if (( result > 1 )); then return "$result"; fi
    echo "Temporary UID $account_uid still has processes after cleanup." >&2
    return 1
}
cleanup() {
    local status=$? cleanup_status=0
    trap - EXIT
    if [[ -n $bus_pid ]]; then kill "$bus_pid" || cleanup_status=1; fi
    if [[ $created_user == true ]]; then
        if stop_account_processes; then userdel "$account" || cleanup_status=1; else cleanup_status=1; fi
    fi
    rm -rf -- "$work" || cleanup_status=1
    if (( status != 0 )); then exit "$status"; fi
    exit "$cleanup_status"
}
trap cleanup EXIT

chmod 755 "$work"
useradd --no-create-home --home-dir "$home" --shell /bin/sh "$account"
created_user=true
account_uid=$(id -u "$account")
install -d -o "$account" -m 700 "$home" "$home/runtime"
install -m 644 "$bundle" "$work/input.flatpak"

bus_env=()
if [[ ! -S /run/dbus/system_bus_socket ]]; then
    bus_address="unix:path=$work/system-bus"
    bus_pid=$(dbus-daemon --system --address="$bus_address" --nopidfile --fork --print-pid)
    bus_env=("DBUS_SYSTEM_BUS_ADDRESS=$bus_address")
fi

runuser -u "$account" -- env -u DBUS_SYSTEM_BUS_ADDRESS "${bus_env[@]}" \
    HOME="$home" XDG_CONFIG_HOME="$home/config" XDG_CACHE_HOME="$home/cache" \
    XDG_DATA_HOME="$home/data" XDG_STATE_HOME="$home/state" XDG_RUNTIME_DIR="$home/runtime" \
    FLATPAK_USER_DIR="$home/flatpak" dbus-run-session -- bash -s -- "$work/input.flatpak" "$app_id" <<'SESSION'
set -euo pipefail
app_id=$2
app_ref="app/$app_id/x86_64/stable"
runtime=org.freedesktop.Platform/x86_64/26.08
timeout -k 5s 60s flatpak --user remote-add flathub https://flathub.org/repo/flathub.flatpakrepo
if ! timeout -k 5s 600s flatpak --user install --noninteractive -y flathub "$runtime"; then
    echo 'Platform install failed; retrying once with downloaded objects.' >&2
    timeout -k 5s 600s flatpak --user install --noninteractive -y flathub "$runtime"
fi
timeout -k 5s 120s flatpak --user install --noninteractive -y --no-deps --bundle "$1"
if [[ $(flatpak --user info --show-runtime "$app_ref") != "$runtime" ]]; then
    echo "The bundle did not install with its expected runtime: $runtime" >&2
    exit 1
fi

smoke_data="$HOME/.var/app/$app_id/data/smoke"
if ! timeout -k 5s 60s xvfb-run -a -s '-screen 0 1280x800x24' bash -s -- "$app_ref" "$smoke_data" <<'DISPLAY_SESSION'
set -euo pipefail
log="$HOME/startup.log"
flatpak run --user --env=LIBGL_ALWAYS_SOFTWARE=1 --env=VK_ICD_FILENAMES=/tmp/nonexistent.json \
    "$1" --smoke-test --data-dir "$2" >"$log" 2>&1 &
desktop=$!
window_seen=false
while kill -0 "$desktop" 2>/dev/null; do
    if [[ $(xwininfo -root -tree) == *'"MQTT Explorer Rust":'* ]]; then
        window_seen=true
        break
    fi
    sleep 0.1
done
wait "$desktop"
[[ $window_seen == true ]]
DISPLAY_SESSION
then
    if [[ -f $HOME/startup.log ]]; then cat -- "$HOME/startup.log" >&2; fi
    echo 'The Flatpak did not open and close its main window successfully.' >&2
    exit 1
fi

if [[ ! -s $smoke_data/config.sqlite || ! -s $smoke_data/history.sqlite ]]; then
    echo 'Flatpak did not initialize both isolated startup databases.' >&2
    exit 1
fi
SESSION

sh "$recipe_dir/../verify-icon.sh" "$home/flatpak/app/$app_id/x86_64/stable/active/files/share"
sh "$recipe_dir/../verify-icon.sh" "$home/flatpak/exports/share"
echo 'Verified Flatpak installation, exported icon, X11 startup and isolated databases.'
