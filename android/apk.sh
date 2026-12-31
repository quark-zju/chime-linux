#!/usr/bin/env bash
# Local ARM64 keyboard. No Gradle, network access or device installation.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
build_root=${CHIME_BUILD_DIR:-$root/.build}
case ${CHIME_MODEL:-q4} in
    q4) manifest=$PWD/linux/assets-q4.sha256 ;;
    q8) manifest=$PWD/linux/assets.sha256 ;;
    *)
        echo "unknown CHIME_MODEL: ${CHIME_MODEL:-} (expected q4 or q8)" >&2
        exit 2
        ;;
esac
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
: "${MODEL:?set MODEL to the neural assets directory}"
tools=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin
sdk=$ANDROID_HOME/build-tools/${BUILD_TOOLS:-36.0.0}
api=$ANDROID_HOME/platforms/android-35/android.jar
kotlin=${KOTLIN_HOME:-/opt/android-studio/plugins/Kotlin/kotlinc}
export CC_aarch64_linux_android="$tools/aarch64-linux-android24-clang"
export AR_aarch64_linux_android="$tools/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
out="$build_root/android"
mkdir -p "$out"
assets=$(realpath "$MODEL/..")
(cd "$assets"; sha256sum -c "$manifest")
cargo +stable build --locked --release --target aarch64-linux-android -p chime-android
lib=$(android/release-dir.sh)/libchime_android.a
mkdir -p "$out/lib/arm64-v8a"
"$CC_aarch64_linux_android" -shared -O2 -Wall -Werror -Wl,--exclude-libs,ALL,-z,max-page-size=16384,-z,defs \
    android/app/bridge.c "$lib" -ldl -lm -llog -o "$out/lib/arm64-v8a/libchime.so"
"$tools/llvm-strip" "$out/lib/arm64-v8a/libchime.so"
bash "$kotlin/bin/kotlinc" android/app/*.kt -classpath "$api" -jvm-target 1.8 -d "$out/chime.jar"
"$sdk/d8" --min-api 26 --lib "$api" --output "$out" "$out/chime.jar" "$kotlin/lib/kotlin-stdlib.jar"
"$sdk/aapt2" compile --dir android/res -o "$out/resources.zip"
legal=$(mktemp -d "$out/legal.XXXXXXXX")
trap 'rm -rf -- "$legal"' EXIT
cp LICENSE "$legal/"
cp -r android/notices "$legal/"
bash android/runtime-notices.sh "$legal/notices"
"$sdk/aapt2" link -I "$api" -A "$legal" "$out/resources.zip" --manifest android/app/AndroidManifest.xml -o "$out/raw.apk"
(cd "$out"
    zip -q -0 raw.apk classes.dex lib/arm64-v8a/libchime.so
    ln -sfn "$assets" assets
    zip -q -0 raw.apk assets/{NOTICE,core.imedict} assets/neural/{config.json,model.safetensors,token_pinyin.json,vocab.json}
    "$sdk/zipalign" -P 16 -f 4 raw.apk aligned.apk
    if [[ ! -f debug.p12 ]]; then
        keytool -genkeypair -keystore debug.p12 -alias chime -keyalg RSA -keysize 2048 \
          -validity 3650 -storepass android -dname "CN=Local Chime"
    fi
    "$sdk/apksigner" sign --ks debug.p12 --ks-pass pass:android --out chime.apk aligned.apk
    "$sdk/apksigner" verify chime.apk
    ls -lh chime.apk
)
