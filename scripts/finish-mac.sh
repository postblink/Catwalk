#!/usr/bin/env bash
# Finishes a signed Mac build: gets the disk image notarized by Apple too, then
# checks it and the app inside the way a Mac does when someone opens a download.
#
#   scripts/finish-mac.sh <Catwalk.dmg>
#
# Tauri signs and notarizes the app but only signs the disk image, and it carries
# on with a warning if it can't notarize. This stops instead.
#
# Needs APPLE_API_KEY, APPLE_API_ISSUER and APPLE_API_KEY_PATH.
set -euo pipefail

dmg="${1:?which disk image?}"
[ -f "$dmg" ] || { echo "::error::There is no $dmg."; exit 1; }

xcrun notarytool submit "$dmg" --wait \
  --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER"
# Fails unless Apple accepted it.
xcrun stapler staple "$dmg"
spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"

mount="$(mktemp -d)"
hdiutil attach "$dmg" -nobrowse -readonly -mountpoint "$mount" >/dev/null
trap 'hdiutil detach "$mount" >/dev/null || true' EXIT
app="$mount/Catwalk.app"
codesign --verify --deep --strict --verbose=2 "$app"
xcrun stapler validate "$app"
spctl --assess --type execute --verbose=2 "$app"
echo "$(basename "$dmg") and the app inside are signed and notarized."
