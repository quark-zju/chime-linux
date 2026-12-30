#!/usr/bin/env bash
# Cross-build and run the original keyboard model on one adb device.
set -eu
cd "$(dirname "$0")/.."
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME to an installed NDK}"
: "${MODEL:?set MODEL to the neural assets directory}"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android24-clang"
features=()
mode=fp32
if [[ ${SDOT:-0} == 1 || ${SDOT:-0} == residual ]]; then
    features=(--features sdot)
    if [[ $SDOT == residual ]]; then features=(--features sdot-residual); fi
    mode=int8
    if [[ $SDOT == residual ]]; then mode=residual; fi
fi
cargo +stable build "${features[@]}" --locked --release --target aarch64-linux-android -p chime-cpu --examples
bin=$(android/release-dir.sh)/examples
ANDROID_SERIAL=$(adb get-serialno)
export ANDROID_SERIAL
adb shell getprop ro.product.model
host=$(mktemp -d)
trap 'rmdir "$host"' EXIT
remote=$(adb shell -T 'mktemp -d /data/local/tmp/chime.XXXXXXXX')
[[ "$remote" =~ ^/data/local/tmp/chime\.[a-zA-Z0-9]{8}$ ]]
export remote
cleanup() {
    adb shell "cd $remote && rm -f probe route config.json model.safetensors vocab.json token_pinyin.json && rmdir $remote" || echo "Device cleanup failed for $remote" >&2
    rm -f "$host/probe" "$host/route"
    rmdir "$host"
}
trap cleanup EXIT
adb push "$bin"/{probe,route} "$MODEL"/{config.json,model.safetensors,vocab.json,token_pinyin.json} "$remote/"
adb shell "chmod 700 $remote/probe $remote/route"
# The host comparators supply a local model path. Replace it on the device.
cat > "$host/probe" <<'WRAPPER'
#!/usr/bin/env python3
import os
import shlex
import sys

name = os.path.basename(sys.argv[0])
directory = os.environ["remote"]
command = shlex.join([directory + "/" + name, directory, *sys.argv[2:]])
os.execvp("adb", ["adb", "shell", "-T", command])
WRAPPER
chmod +x "$host/probe"
ln -s probe "$host/route"
python3 -B linux/cpu/check_native.py "$host" "$MODEL" --mode "$mode" --repeats "${REPEATS:-1}"
[[ -n ${REPLAY_MS:-} ]] || exit 0
for ((i=0; i<${REPEATS:-1}; i++)); do
    for keys in nihk jntmtmqi jntmtmqivfbuco niiifjlemzyb; do
        cold=$("$host/route" "$MODEL" "$keys" "" "$REPLAY_MS" 0)
        warm=$("$host/route" "$MODEL" "$keys" "" "$REPLAY_MS" 256)
        if [[ "$cold" != "$warm" ]]; then
            echo "Candidate drift for $keys" >&2
            exit 1
        fi
        python3 -c 'import json, sys; print(json.load(sys.stdin)[0]["text"])' <<< "$warm"
    done
done
