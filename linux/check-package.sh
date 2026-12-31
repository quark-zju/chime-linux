#!/usr/bin/env bash
# Test a staged or unpacked package without a live desktop or source-tree helpers.
set -euo pipefail
root=$(realpath "${1:?expected a staging directory containing usr/}")
probe=$(realpath "${2:?expected chime-fcitx5-test from the build directory}")
manifest=$(realpath "$(dirname "$0")/assets.sha256")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS FCITX_CONFIG_DIRS FCITX_DATA_DIRS
unset CHIME_DATA_DIR CHIME_RESOURCE_DIR CHIME_CPU_WORKER CHIME_CPU_MODEL
unset CHIME_TEST_CPU_WAIT CHIME_TEST_SCHEME CHIME_TEST_CPU_KEYS CHIME_TEST_CPU_CANDIDATE
export HOME="$work/home" XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data"
export XDG_RUNTIME_DIR="$work/run" XDG_CACHE_HOME="$work/cache"
export XDG_DATA_DIRS="$root/usr/share:/usr/share"
export FCITX_ADDON_DIRS="$root/usr/lib/fcitx5"
export PYTHONDONTWRITEBYTECODE=1
mkdir -m 700 "$HOME" "$XDG_RUNTIME_DIR"
mkdir -p "$XDG_CONFIG_HOME/fcitx5"
(cd "$root/usr/share/chime" && sha256sum --strict -c "$manifest")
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
export CHIME_TEST_CPU_KEYS=woyongpythonxiejiaoben CHIME_TEST_CPU_CANDIDATE='我用 Python 写脚本'
timeout 40 "$probe" --disable=all --enable=chime
test -f "$XDG_DATA_HOME/chime/config.toml"
test -s "$XDG_DATA_HOME/chime/user_store.db"
