#!/usr/bin/env bash
# Run after apk.sh. Exercise the same Kotlin smoke tests with a Linux JNI library.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
out="$PWD/.bench/android"
kotlin=${KOTLIN_HOME:-/opt/android-studio/plugins/Kotlin/kotlinc}
work=$(mktemp -d "$out/check.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
unzip -q "$out/chime.apk" 'assets/*' -d "$work"
(cd "$work/assets"; sha256sum --strict -c "$OLDPWD/linux/assets.sha256")
cmp LICENSE "$work/assets/LICENSE"
for file in android/notices/*.txt; do cmp "$file" "$work/assets/notices/${file##*/}"; done
mkdir "$work/runtime"
bash android/runtime-notices.sh "$work/runtime"
for file in "$work/runtime"/*; do cmp "$file" "$work/assets/notices/${file##*/}"; done
target=${CARGO_TARGET_DIR:-"$out/host"}
cargo +stable build --locked --release -p chime-android --target-dir "$target"
cp "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/include/jni.h" "$work/"
cc -shared -O2 -Wall -Wextra -Werror -I"$work" android/app/bridge.c \
    "$target/release/libchime_android.a" -ldl -lpthread -lm -o "$work/assets/libchime.so"
java -cp "$out/chime.jar:$kotlin/lib/kotlin-stdlib.jar:$ANDROID_HOME/platforms/android-35/android.jar" \
    io.github.quarkzju.chime.Smoke "$work/assets"
