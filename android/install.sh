#!/usr/bin/env bash
# Build and install a personal APK. Enabling the IME stays a user action.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ANDROID_HOME:?set ANDROID_HOME to the Android SDK directory}"
export ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-"$ANDROID_HOME/ndk/26.1.10909125"}
adb get-state >/dev/null
rustup +stable target add aarch64-linux-android
rustup +stable component add rust-src
if [[ -z ${MODEL:-} ]]; then
    assets=$(linux/resources.sh)
    export MODEL="$assets/neural"
fi
./android/apk.sh
adb install --no-incremental -r .bench/android/chime.apk
