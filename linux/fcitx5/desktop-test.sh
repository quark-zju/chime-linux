#!/usr/bin/env bash
# Always enter a private session bus and a new X server before sending keys.
set -euo pipefail
dir=$(cd "$(dirname "$0")" && pwd)
if [[ $# != 2 || ( "$1" != x11 && "$1" != wayland ) ]]; then
    echo "usage: $0 x11|wayland PATH_TO_LIBCHIME_SO" >&2
    exit 2
fi
mode=$1
addon=$(realpath "$2")
for path in "${CHIME_TEST_CPU_WORKER:?}" "${CHIME_CPU_MODEL:?}/model.safetensors" "${CHIME_TEST_RESOURCES:?}/core.imedict"; do
    [[ "$path" = /* && -r "$path" ]] || { echo "Expected readable absolute path: $path" >&2; exit 2; }
done
work=$(mktemp -d)
cleanup() {
    local status=$?
    # Desktop subprocesses can finish writing after the session exits.
    for attempt in {1..10}; do
        if rm -rf -- "$work" 2>/dev/null; then
            exit "$status"
        fi
        sleep .05
    done
    if ! rm -rf -- "$work" && (( status == 0 )); then
        status=1
    fi
    exit "$status"
}
trap cleanup EXIT
cc -Wall -Wextra -Werror "$dir/gtk_entry.c" -o "$work/entry" $(pkg-config --cflags --libs gtk+-3.0)
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK I3SOCK DBUS_SESSION_BUS_ADDRESS SESSION_MANAGER XAUTHORITY XDG_ACTIVATION_TOKEN
export GIO_USE_VFS=local NO_AT_BRIDGE=1
export HOME="$work/home" XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_RUNTIME_DIR="$work/run" XDG_CACHE_HOME="$work/cache"
export CHIME_DATA_DIR="$work/chime" CHIME_RESOURCE_DIR="${CHIME_TEST_RESOURCES:?set CHIME_TEST_RESOURCES}"
export CHIME_CPU_WORKER="$CHIME_TEST_CPU_WORKER" PYTHONDONTWRITEBYTECODE=1
export FCITX_ADDON_DIRS="$work/addons:$(pkg-config --variable=libdir Fcitx5Core)/fcitx5"
mkdir -p "$HOME" "$XDG_CONFIG_HOME/fcitx5" "$XDG_DATA_HOME/fcitx5/"{inputmethod,addon} "$CHIME_DATA_DIR" "$work/addons"
mkdir -m 700 "$XDG_RUNTIME_DIR"
cp "$addon" "$work/addons/libchime.so"
cp "$dir/inputmethod.conf" "$XDG_DATA_HOME/fcitx5/inputmethod/chime.conf"
cp "$dir/addon.conf" "$XDG_DATA_HOME/fcitx5/addon/chime.conf"
cat >"$XDG_CONFIG_HOME/fcitx5/profile" <<'PROFILE'
[Groups/0]
Name=Test
Default Layout=us
DefaultIM=chime
[Groups/0/Items/0]
Name=keyboard-us
[Groups/0/Items/1]
Name=chime
[GroupOrder]
0=Test
PROFILE
cd "$work"
timeout 35s dbus-run-session -- xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp" bash -eu -o pipefail -s -- "$mode" <<'SESSION'
trap 'jobs -pr | xargs -r kill 2>/dev/null || true; wait || true' EXIT
if [[ "$1" == wayland ]]; then
    printf 'xwayland disable\noutput * bg #333333 solid_color\n' >sway.conf
    WLR_BACKENDS=x11 WLR_RENDERER=pixman sway -c "$PWD/sway.conf" >sway.log 2>&1 &
    for i in {1..100}; do
        socket=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'wayland-*' -print -quit)
        [[ -n "$socket" ]] && break
        sleep .05
    done
    [[ -n "$socket" ]] || { tail sway.log; exit 1; }
    export WAYLAND_DISPLAY="${socket##*/}"
fi
fcitx5 --disable=all --enable=keyboard,dbus,dbusfrontend,chime >fcitx.log 2>&1 &
for i in {1..100}; do
    if fcitx5-remote --check >/dev/null 2>&1; then break; fi
    sleep .05
done
GTK_IM_MODULE=fcitx GDK_BACKEND="$1" ./entry >commits 2>gtk.log &
if [[ "$1" == wayland ]]; then
    # The nested wlroots output is the only X window. It has no WM title.
    win=$(xwininfo -root -children | awk '/^ +0x[[:xdigit:]]+ / {print $1}')
    [[ "$win" =~ ^0x[[:xdigit:]]+$ ]] || { tail sway.log; exit 1; }
else
    win=$(timeout 5s xdotool search --sync --onlyvisible --name 'Chime GTK probe' | head -1)
fi
xdotool windowfocus --sync "$win"
sleep .5
fcitx5-remote -s chime
sleep .2
[[ $(fcitx5-remote -n) == chime ]] || { tail fcitx.log; tail gtk.log; exit 1; }
xdotool type --delay 80 wowanshangyoudianshi
sleep "${CHIME_TEST_SPACE_GAP_SECONDS:-3}"
xdotool key space
for i in {1..50}; do
    grep -qx '我晚上有点事' commits && break
    sleep .05
done
case "$1" in
    wayland) grep -qx 'GTK display GdkWaylandDisplay' gtk.log ;;
    x11) grep -qx 'GTK display GdkX11Display' gtk.log ;;
esac
cat gtk.log
cat commits
[[ $(cat commits) == '我晚上有点事' ]] || { tail -15 fcitx.log; exit 1; }
SESSION
