#!/usr/bin/env bash
# Test the full keyboard backend without installing an IME.
set -eu
cd "$(dirname "$0")/.."
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
: "${MODEL:?set MODEL to the neural assets directory}"
tools=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin
export CC_aarch64_linux_android="$tools/aarch64-linux-android24-clang"
export AR_aarch64_linux_android="$tools/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
cargo +stable build --locked --release --target aarch64-linux-android \
    -p chime-cpu --features chime-core,sdot-residual --example ime
bin=$(android/release-dir.sh)/examples/ime
ANDROID_SERIAL=$(adb get-serialno)
export ANDROID_SERIAL
remote=$(adb shell -T 'mktemp -d /data/local/tmp/chime.XXXXXXXX')
[[ "$remote" =~ ^/data/local/tmp/chime\.[a-zA-Z0-9]{8}$ ]]
trap 'adb shell "rm -rf $remote"' EXIT
adb shell "mkdir $remote/neural"
adb push "$bin" "$MODEL/../core.imedict" "$remote/"
adb push "$MODEL"/{config.json,model.safetensors,vocab.json,token_pinyin.json} "$remote/neural/"
adb shell "chmod 700 $remote/ime"
trace=
if [[ ${CHIME_TRACE:-0} == 1 ]]; then trace=CHIME_TRACE=1; fi
if [[ ${STAGE1_BENCH:-0} == 1 ]]; then
    adb shell -T "$remote/ime $remote $remote/bench bench && sha256sum $remote/bench/pages.json"
fi
learned=0
for keys in nihk jntmtmqi jntmtmqivfbuco niiifjlemzyb; do
    result=$(adb shell -T "$trace $remote/ime $remote $remote/profile $keys 200 0")
    echo "$result"
    grep -q "^words=.* learned=$learned " <<< "$result"
    learned=$(sed -n 's/^learned=//p' <<< "$result")
    [[ "$learned" =~ ^[0-9]+$ ]]
done
(( learned > 0 ))
# Supersede unfinished requests, then delay the last one past the commit budget.
adb shell -T "$trace $remote/ime $remote $remote/timeout nihk 40 0 stall"
