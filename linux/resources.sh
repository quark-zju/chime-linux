#!/usr/bin/env bash
# Usage: resources.sh [--model q4|q8] [NEW_DIRECTORY [BASE_ZIP APP_ZIP]]
# No destination: print the verified asset directory on stdout for the selected model.
# An explicit pair of archives remains an offline import, bypassing the cache.
set -euo pipefail
root=$(realpath "$(dirname "$0")/..")
build_root=${CHIME_BUILD_DIR:-$root/.build}
model=q8
case ${1:-} in
    --model)
        model=${2:?--model requires q4 or q8}
        shift 2
        ;;
    --model=*)
        model=${1#--model=}
        shift
        ;;
esac
case $model in
    q4)
        manifest=$root/linux/assets-q4.sha256
        base_url=https://github.com/tyrchen/chime/releases/download/v0.30.0/chime-base-model-v0.30.0.zip
        app_url=https://github.com/tyrchen/chime/releases/download/v0.45.5/Chime-app-v0.45.5-macos-arm64.zip
        base_sha=8134fbb6fcf728a60bccc3b6ab51629b36e6e3351704adccf8d544f82f864378
        app_sha=54ad68c84968200aab7512b9b8815f496e4fbfae1f378699e5bfbd087b47ee49
        ;;
    q8)
        manifest=$root/linux/assets.sha256
        base_url=https://github.com/tyrchen/chime/releases/download/v0.46.0/chime-base-model-v0.46.0.zip
        app_url=https://github.com/tyrchen/chime/releases/download/v0.46.0/Chime-app-v0.46.0-macos-arm64.zip
        base_sha=f9db51c9019f422869bdd424a891f9e5e6f5066963dac3b80339ca909dd5da1a
        app_sha=edea1bea6ef5cf0fbe7242ff90df4e01633192ce70d0d00faa3b35889f35b7b8
        ;;
    *)
        echo "unknown model: $model (expected q4 or q8)" >&2
        exit 2
        ;;
esac
if [[ $# == 1 ]]; then
    assets=$("$root/linux/resources.sh" --model "$model")
    mkdir -- "$1"
    cp -a -- "$assets/." "$1/"
    exit
elif [[ $# == 0 ]]; then
    digest=$(sha256sum < "$manifest")
    cache=$build_root/assets
    dest=$cache/${digest:0:16}
    mkdir -p "$cache"
    exec 9>"$cache/.lock"
    flock 9
    valid() { (cd "$1" && sha256sum --strict --quiet -c "$manifest"); }
    if [[ -d $dest ]] && valid "$dest" >&2; then
        echo "$dest"
        exit
    fi
    tmp=$(mktemp -d "$cache/.tmp.XXXXXXXX")
    trap 'rm -rf -- "$tmp"' EXIT
    legacy_assets=$root/.bench/assets/${digest:0:16}
    legacy=$root/.bench/android-assets-${digest:0:16}
    if [[ -d $legacy_assets ]] && valid "$legacy_assets" >&2; then
        cp -a -- "$legacy_assets/." "$tmp/assets"
    elif [[ -d $legacy ]] && valid "$legacy" >&2; then
        cp -a -- "$legacy/." "$tmp/assets"
    else
        curl --proto '=https' -fLsS "$base_url" -o "$tmp/base.zip"
        curl --proto '=https' -fLsS "$app_url" -o "$tmp/app.zip"
        "$root/linux/resources.sh" --model "$model" "$tmp/assets" "$tmp/base.zip" "$tmp/app.zip" >&2
    fi
    # Publish only complete assets and keep a corrupt cache until replacement succeeds.
    if [[ -e $dest ]]; then mv -T "$dest" "$tmp/invalid"; fi
    mv -T "$tmp/assets" "$dest"
    echo "$dest"
    exit
elif [[ $# != 3 ]]; then
    echo "usage: $0 [--model q4|q8] [NEW_DIRECTORY [BASE_ZIP APP_ZIP]]" >&2
    exit 2
fi
dest=$1
base=$2
app=$3
verify() {
    local actual
    actual=$(sha256sum < "$1")
    [[ ${actual%% *} == "$2" ]] || { echo "SHA-256 mismatch: $1" >&2; exit 1; }
}
verify "$base" "$base_sha"
verify "$app" "$app_sha"
mkdir -- "$dest"
unzip -q "$base" 'neural/*' -d "$dest"
unzip -jq "$app" 'Chime.app/Contents/Resources/core.imedict' 'Chime.app/Contents/Resources/NOTICE' -d "$dest"
(cd "$dest" && sha256sum --strict -c "$manifest")
