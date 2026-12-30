#!/usr/bin/env bash
# Ask Cargo so target-dir in config.toml and environment overrides both work.
set -euo pipefail
cargo +stable metadata --locked --no-deps --format-version 1 |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"] + "/aarch64-linux-android/release")'
