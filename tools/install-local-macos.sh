#!/usr/bin/env bash
# Build and install Chime with a local Apple Development certificate.
# Set CHIME_SIGN_IDENTITY to a certificate name or SHA-1 if you have multiple identities.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

identity=${CHIME_SIGN_IDENTITY:-}
if [[ -z "$identity" ]]; then
    identity=$(/usr/bin/security find-identity -v -p codesigning |
        awk '/"Apple Development: / && !found { print $2; found = 1 }')
fi
if [[ -z "$identity" || "$identity" == "-" ]]; then
    echo "A local Apple Development signing identity is required. Set CHIME_SIGN_IDENTITY to select one." >&2
    exit 1
fi

# The Makefile assembles the bundle. Apply the local signature without a release timestamp.
/usr/bin/make macos-bundle "DIST_DIR=$PWD/dist" APP_SIGN_IDENTITY=
app="$PWD/dist/Chime.app"
/usr/bin/codesign --force --timestamp=none --sign "$identity" \
    --entitlements macos/Resources/Chime.entitlements "$app"
/usr/bin/codesign --verify --deep --strict "$app"

install_dir="$HOME/Library/Input Methods"
staging_dir="$HOME/Library/Application Support/Chime/.install-staging"
mkdir -p "$install_dir" "$staging_dir"
stage=$(mktemp -d "$staging_dir/local.XXXXXXXX")
destination="$install_dir/Chime.app"

/usr/bin/ditto --norsrc --noextattr "$app" "$stage/Chime.app"
/usr/bin/codesign --verify --deep --strict "$stage/Chime.app"
rm -rf -- "$destination"
mv "$stage/Chime.app" "$destination"
rmdir "$stage"

lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
"$lsregister" -f -R -trusted "$destination"
/usr/bin/pkill -x -u "$(/usr/bin/id -u)" Chime 2>/dev/null || true
sleep 0.4
/usr/bin/open -g -a "$destination"
echo "Installed $destination"
