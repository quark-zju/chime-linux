#!/usr/bin/env bash
# No arguments: print the shared verified asset directory on stdout.
# An explicit pair of archives remains an offline import, bypassing the cache.
set -euo pipefail
root=$(realpath "$(dirname "$0")/..")
manifest=$root/linux/assets.sha256
if [[ $# == 1 ]]; then
    assets=$("$root/linux/resources.sh")
    mkdir -- "$1"
    cp -a -- "$assets/." "$1/"
    exit
elif [[ $# == 0 ]]; then
    digest=$(sha256sum < "$manifest")
    cache=$root/.bench/assets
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
    legacy=$root/.bench/android-assets-${digest:0:16}
    if [[ -d $legacy ]] && valid "$legacy" >&2; then
        cp -a -- "$legacy/." "$tmp/assets"
    else
        url=https://github.com/tyrchen/chime/releases/download/v0.46.0
        curl --proto '=https' -fLsS "$url/chime-base-model-v0.46.0.zip" -o "$tmp/base.zip"
        curl --proto '=https' -fLsS "$url/Chime-app-v0.46.0-macos-arm64.zip" -o "$tmp/app.zip"
        "$root/linux/resources.sh" "$tmp/assets" "$tmp/base.zip" "$tmp/app.zip" >&2
    fi
    # Publish only complete assets and keep a corrupt cache until replacement succeeds.
    if [[ -e $dest ]]; then mv -T "$dest" "$tmp/invalid"; fi
    mv -T "$tmp/assets" "$dest"
    echo "$dest"
    exit
elif [[ $# != 3 ]]; then
    echo "usage: $0 [NEW_DIRECTORY [BASE_ZIP APP_ZIP]]" >&2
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
verify "$base" f9db51c9019f422869bdd424a891f9e5e6f5066963dac3b80339ca909dd5da1a
verify "$app" edea1bea6ef5cf0fbe7242ff90df4e01633192ce70d0d00faa3b35889f35b7b8
mkdir -- "$dest"
unzip -q "$base" 'neural/*' -d "$dest"
unzip -jq "$app" 'Chime.app/Contents/Resources/core.imedict' 'Chime.app/Contents/Resources/NOTICE' -d "$dest"
(cd "$dest" && sha256sum --strict -c "$manifest")
