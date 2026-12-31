#!/bin/sh
set -eu

if [ ! -f "${CHIME_TEST_RESOURCES:-}/core.imedict" ] || [ -z "${CHIME_TEST_RESOURCES:-}" ]; then
    echo "Set CHIME_TEST_RESOURCES to a directory with core.imedict"
    exit 77
fi

fixture=$(mktemp -d)
cleanup() {
    if [ -n "${activator:-}" ]; then
        kill "$activator" 2>/dev/null || :
        wait "$activator" 2>/dev/null || :
    fi
    rm -rf "$fixture"
}
trap cleanup EXIT
source_dir=$1
addon=$2
test_program=$3

export HOME="$fixture/home"
export XDG_CONFIG_HOME="$HOME/config"
export XDG_DATA_HOME="$HOME/data"
export XDG_CACHE_HOME="$HOME/cache"
export XDG_RUNTIME_DIR="$HOME/runtime"
export FCITX_ADDON_DIRS="$fixture/addon"
export CHIME_DATA_DIR="$fixture/chime"
export CHIME_RESOURCE_DIR="$CHIME_TEST_RESOURCES"
unset FCITX_CONFIG_DIRS FCITX_DATA_DIRS DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS CHIME_TEST_SCHEME
unset CHIME_SHIFT_COMMIT CHIME_TEST_SHIFT CHIME_COMMIT_WAIT_MS CHIME_TEST_CPU_WAIT CHIME_RECOVER_SPACE

mkdir -p "$XDG_CONFIG_HOME/fcitx5" "$XDG_DATA_HOME/fcitx5/addon" \
    "$XDG_DATA_HOME/fcitx5/inputmethod" "$fixture/addon" "$CHIME_DATA_DIR"
mkdir -m 700 "$XDG_RUNTIME_DIR"
cp "$source_dir/addon.conf" "$XDG_DATA_HOME/fcitx5/addon/chime.conf"
cp "$source_dir/inputmethod.conf" "$XDG_DATA_HOME/fcitx5/inputmethod/chime.conf"
cp "$addon" "$fixture/addon/libchime.so"
cat > "$XDG_CONFIG_HOME/fcitx5/profile" <<'PROFILE'
[Groups/0]
Name=Test
Default Layout=us
DefaultIM=chime
[Groups/0/Items/0]
Name=chime
[GroupOrder]
0=Test
PROFILE

support=$CHIME_DATA_DIR
case "${4:-}" in
    shift|shift-raw|shift-space|shift-neural)
        # The test host has no static keyboard loader. Register a second IM
        # so Fcitx handles the actual Shift press/release and AltTrigger switch.
        sed -i '/^Name=chime$/i Name=keyboard-us\n[Groups/0/Items/1]' "$XDG_CONFIG_HOME/fcitx5/profile"
        cp "$source_dir/inputmethod.conf" "$XDG_DATA_HOME/fcitx5/inputmethod/keyboard-us.conf"
        export CHIME_TEST_SHIFT="$4" CHIME_CPU_WORKER=""
        if [ "$4" = shift-raw ]; then export CHIME_SHIFT_COMMIT=raw; fi
        if [ "$4" = shift-neural ]; then
            export CHIME_TEST_CPU_WAIT=reply CHIME_CPU_WORKER="$source_dir/smoke-worker.py"
        elif [ "$4" = shift-space ]; then
            export CHIME_SHIFT_COMMIT=raw CHIME_CPU_WORKER="$source_dir/smoke-worker.py"
        else
            echo 'scheme = "microsoft"' > "$support/config.toml"
        fi
        ;;
    xdg|home)
        export CHIME_CPU_WORKER=""
        unset CHIME_DATA_DIR CHIME_TEST_CPU_KEYS CHIME_TEST_CPU_CANDIDATE
        support="$XDG_DATA_HOME/chime"
        if [ "$4" = home ]; then
            # Keep Fcitx's own metadata available at its HOME fallback.
            mkdir -p "$HOME/.local"
            mv "$XDG_DATA_HOME" "$HOME/.local/share"
            unset XDG_DATA_HOME
            support="$HOME/.local/share/chime"
        fi
        ;;
    wait-*)
        export CHIME_CPU_WORKER="$source_dir/smoke-worker.py"
        if [ "$4" != wait-timeout ] && [ "$4" != wait-disconnect ]; then export CHIME_COMMIT_WAIT_MS=140; fi
        export CHIME_TEST_CPU_WAIT="${4#wait-}"
        if [ "$4" != wait-private-blur ]; then export CHIME_RECOVER_SPACE=1; fi
        ;;
    socket|socket-microsoft)
        command -v systemd-socket-activate >/dev/null || exit 77
        unset CHIME_CPU_WORKER
        if [ "$4" = socket-microsoft ]; then
            helper=${CHIME_TEST_CPU_WORKER:-}
            [ -x "$helper" ] || exit 77
            echo 'scheme = "microsoft"' > "$support/config.toml"
            export CHIME_TEST_CPU_KEYS=woyspythonxxjcbf CHIME_TEST_CPU_CANDIDATE='我用 Python 写脚本'
        else
            helper="$source_dir/smoke-worker.py"
            export CHIME_TEST_CPU_KEYS=nihao CHIME_TEST_CPU_CANDIDATE=拟好
        fi
        # Mirror the installed path but omit the fallback helper so the test
        # cannot succeed unless the addon connects to the private listener.
        export FCITX_ADDON_DIRS="$fixture/usr/lib/fcitx5"
        mkdir -p "$FCITX_ADDON_DIRS"
        cp "$addon" "$FCITX_ADDON_DIRS/libchime.so"
        socket="$XDG_RUNTIME_DIR/chime-cpu.sock"
        umask 077
        systemd-socket-activate --accept --inetd -l "$socket" \
            -E CHIME_CPU_MODEL \
            "$helper" >"$fixture/activate.log" 2>&1 &
        activator=$!
        for _ in $(seq 1 100); do
            [ ! -S "$socket" ] || break
            sleep .02
        done
        [ -S "$socket" ] || { cat "$fixture/activate.log"; exit 1; }
        chmod 600 "$socket"
        ;;
    fixture)
        export CHIME_CPU_WORKER="$source_dir/smoke-worker.py"
        export CHIME_TEST_CPU_KEYS=nihao
        export CHIME_TEST_CPU_CANDIDATE=拟好
        ;;
    real)
        if [ -z "${CHIME_TEST_CPU_WORKER:-}" ]; then
            echo "Set CHIME_TEST_CPU_WORKER to an executable CPU helper"
            exit 77
        fi
        export CHIME_CPU_WORKER="$CHIME_TEST_CPU_WORKER"
        export CHIME_TEST_CPU_KEYS=woyongpythonxiejiaoben
        export CHIME_TEST_CPU_CANDIDATE='我用 Python 写脚本'
        ;;
    *)
        unset CHIME_CPU_WORKER CHIME_TEST_CPU_KEYS CHIME_TEST_CPU_CANDIDATE
        ;;
esac

"$test_program" --disable=all --enable=chime
case "${4:-}" in
    xdg|home)
        test -f "$support/config.toml"
        test "$(stat -c %a "$support")" = 700
        test ! -e "$XDG_CONFIG_HOME/chime"
        ;;
    "") ;;
    *) exit 0 ;;
esac
python3 -I - "$support/user_store.db" <<'PY'
import sqlite3
import sys

with sqlite3.connect(sys.argv[1]) as db:
    rows = db.execute("SELECT commit_count FROM user_habits WHERE surface = '你好'")
    assert sum(count for (count,) in rows) > 0, "candidate commit was not learned"
PY

export CHIME_TEST_SCHEME=xiaohe
grep -v '^scheme = ' "$support/config.toml" > "$fixture/settings"
{ echo 'scheme = "xiaohe"'; cat "$fixture/settings"; } > "$support/config.toml"
"$test_program" --disable=all --enable=chime
