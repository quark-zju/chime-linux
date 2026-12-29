#!/usr/bin/env bash
# Build and exercise a local CPU addon without writing desktop configuration.
set -euo pipefail
if (( $# != 2 )); then
    echo "usage: $0 BUILD_DIRECTORY VERIFIED_ASSET_DIRECTORY" >&2
    exit 2
fi
mkdir -p -- "$1"
out=$(realpath "$1")
assets=$(realpath "$2")
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
for file in core.imedict neural/{config.json,vocab.json,token_pinyin.json,model.safetensors}; do
    [[ -r "$assets/$file" ]] || { echo "Missing $assets/$file" >&2; exit 1; }
done
export PYTHONDONTWRITEBYTECODE=1
cargo +stable build --locked --release --no-default-features --target-dir "$out/rust" \
    -p chime-ffi --features neural-cpu
cargo +stable build --locked --release --target-dir "$out/rust" \
    -p chime-cpu --features linux-worker --bin chime-cpu --example probe --example route
cmake -S linux/fcitx5 -B "$out/addon" -DCMAKE_BUILD_TYPE=Release \
    -DCHIME_CPU=ON -DBUILD_TESTING=ON -DCHIME_FFI_LIBRARY="$out/rust/release/libchime_ffi.a"
cmake --build "$out/addon" --parallel 2
cc -shared -o "$out/core.so" -Wl,-u,chime_process_key -Wl,-u,chime_cpu_request \
    "$out/rust/release/libchime_ffi.a" -ldl -lpthread -lm

# Paths for the isolated harnesses only. Do not export an addon search path or
# set the live Fcitx daemon's profile.
{
    printf 'export CHIME_CPU_MODEL=%q\n' "$assets/neural"
    printf 'export CHIME_TEST_CPU_WORKER=%q\n' "$out/rust/release/chime-cpu"
    printf 'export CHIME_TEST_RESOURCES=%q\n' "$assets"
    printf 'export CHIME_TEST_ADDON=%q\n' "$out/addon/libchime.so"
} >"$out/test-env.sh"
source "$out/test-env.sh"
python3 -B linux/cpu/check_native.py "$out/rust/release/examples" "$CHIME_CPU_MODEL"
ctest --test-dir "$out/addon" --output-on-failure
