#!/usr/bin/env bash
# Exercise the APK's actual DEX, native library and model without installing it.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
build_root=${CHIME_BUILD_DIR:-$root/.build}
ANDROID_SERIAL=$(adb get-serialno)
export ANDROID_SERIAL
remote=$(adb shell -T 'mktemp -d /data/local/tmp/chime.XXXXXXXX')
[[ "$remote" =~ ^/data/local/tmp/chime\.[a-zA-Z0-9]{8}$ ]]
trap 'adb shell "rm -rf $remote"' EXIT
adb push "$build_root/android/chime.apk" "$remote/"
adb shell -T "set -e
cd $remote
chmod 400 chime.apk
unzip -q chime.apk 'assets/*' lib/arm64-v8a/libchime.so
mv lib/arm64-v8a/libchime.so assets/
chmod 500 assets/libchime.so
CLASSPATH=$remote/chime.apk app_process /system/bin io.github.quarkzju.chime.Smoke $remote/assets"
