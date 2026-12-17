#!/usr/bin/env bash
# Android emulators for testing the app, headless.
#
#   tools/android/emulator.sh run <avd> [port]    run the emulator in the foreground (wrap it in a memory cap and
#                                                 run it in the background)
#   tools/android/emulator.sh start <avd> [port]  start it detached (log: $SZN_EMU_LOG or $TMPDIR), wait for boot
#   tools/android/emulator.sh wait [port] [secs]  wait until the emulator on that port has booted
#   tools/android/emulator.sh stop [port]         shut it down
#   tools/android/emulator.sh create <avd> [system image] [device]
#                                                 make an AVD (default: android-36 default x86_64, pixel_7)
#
# Needs ANDROID_HOME (SDK with emulator, platform-tools, cmdline-tools, the system image); AVDs live in
# ANDROID_AVD_HOME when set. Port: the console port (even, 5554-5584), default 5554; adb names the device
# emulator-<port>. Memory and look: SZN_EMU_MEMORY (MB, default 3072), SZN_EMU_GPU (default swiftshader_indirect),
# SZN_EMU_ARGS (extra arguments).
set -euo pipefail

die() { echo "emulator.sh: $*" >&2; exit 1; }
[ -n "${ANDROID_HOME:-}" ] || die "set ANDROID_HOME to the Android SDK"
EMU="$ANDROID_HOME/emulator/emulator"
ADB="$ANDROID_HOME/platform-tools/adb"
AVDMANAGER="$ANDROID_HOME/cmdline-tools/latest/bin/avdmanager"

cmd="${1:-}"; shift || true

emulator_args() {
    local avd="$1" port="$2"
    # shellcheck disable=SC2086 # SZN_EMU_ARGS is a list of words
    echo -avd "$avd" -port "$port" -no-window -no-audio -no-boot-anim -no-snapshot \
        -gpu "${SZN_EMU_GPU:-swiftshader_indirect}" -memory "${SZN_EMU_MEMORY:-3072}" \
        -camera-back none -camera-front none ${SZN_EMU_ARGS:-}
}

wait_boot() {
    local port="$1" secs="$2" serial="emulator-$1" t=0
    "$ADB" -s "$serial" wait-for-device >/dev/null 2>&1 &
    local waiter=$!
    until [ "$("$ADB" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = "1" ]; do
        t=$((t + 2))
        [ "$t" -le "$secs" ] || { kill "$waiter" 2>/dev/null || true; die "$serial did not boot in ${secs}s"; }
        sleep 2
    done
    kill "$waiter" 2>/dev/null || true
    # Animations off: steadier screenshots and UI tests.
    for s in window_animation_scale transition_animation_scale animator_duration_scale; do
        "$ADB" -s "$serial" shell settings put global "$s" 0 >/dev/null 2>&1 || true
    done
    echo "$serial"
}

case "$cmd" in
    run)
        [ $# -ge 1 ] || die "usage: run <avd> [port]"
        # shellcheck disable=SC2046
        exec "$EMU" $(emulator_args "$1" "${2:-5554}")
        ;;
    start)
        [ $# -ge 1 ] || die "usage: start <avd> [port]"
        port="${2:-5554}"
        log="${SZN_EMU_LOG:-${TMPDIR:-/tmp}/szn-emulator-$port.log}"
        # shellcheck disable=SC2046
        nohup "$EMU" $(emulator_args "$1" "$port") >"$log" 2>&1 &
        echo "emulator pid $! (log $log)" >&2
        wait_boot "$port" "${SZN_EMU_BOOT_SECS:-600}"
        ;;
    wait)
        wait_boot "${1:-5554}" "${2:-600}"
        ;;
    stop)
        "$ADB" -s "emulator-${1:-5554}" emu kill
        ;;
    create)
        [ $# -ge 1 ] || die "usage: create <avd> [system image] [device]"
        image="${2:-system-images;android-36;default;x86_64}"
        args=(create avd -n "$1" -k "$image" -d "${3:-pixel_7}")
        [ -n "${ANDROID_AVD_HOME:-}" ] && args+=(-p "$ANDROID_AVD_HOME/$1.avd")
        echo no | "$AVDMANAGER" "${args[@]}"
        ;;
    *)
        sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'
        exit 2
        ;;
esac
