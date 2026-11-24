#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=13.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
version=$(cargo metadata --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "murmur") | .version')
if [[ "${1:-}" == --universal ]]; then
  arch=universal
  targets=(aarch64-apple-darwin x86_64-apple-darwin)
elif [[ $# == 0 ]]; then
  arch=$(uname -m)
  case "$arch" in
    arm64) targets=(aarch64-apple-darwin);;
    x86_64) targets=(x86_64-apple-darwin);;
    *) echo "Unsupported architecture: $arch" >&2; exit 1;;
  esac
else
  echo "Usage: $0 [--universal]" >&2; exit 1
fi
for target in "${targets[@]}"; do cargo build --locked --release --target "$target" >&2; done
mkdir -p dist
work=$(mktemp -d "$PWD/dist/.package.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
app="$work/Murmur.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
if [[ "$arch" == universal ]]; then
  lipo -create "$CARGO_TARGET_DIR/${targets[0]}/release/murmur" "$CARGO_TARGET_DIR/${targets[1]}/release/murmur" -output "$app/Contents/MacOS/murmur"
else
  cp "$CARGO_TARGET_DIR/${targets[0]}/release/murmur" "$app/Contents/MacOS/murmur"
fi
chmod 755 "$app/Contents/MacOS/murmur"
PG_VERSION="$version" perl -pe 's/\@VERSION\@/$ENV{PG_VERSION}/g' packaging/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >&2
swift scripts/icons.swift "$work"
iconutil -c icns "$work/Murmur.iconset" -o "$app/Contents/Resources/Murmur.icns"
cp "$work"/MenuBarTemplate*.png "$app/Contents/Resources/"
cp "$work/Murmur.iconset/icon_256x256.png" dist/Murmur.png
identity=${MURMUR_SIGN_IDENTITY:--}
if [[ "$identity" == - ]]; then
  codesign --force --sign - "$app"
else
  codesign --force --timestamp --options runtime --sign "$identity" "$app"
fi
codesign --verify --strict --verbose=2 "$app"
artifact="Murmur-$version-macos-$arch.zip"
ditto -c -k --keepParent "$app" "$work/$artifact"
if [[ -n "${MURMUR_NOTARY_PROFILE:-}" ]]; then
  [[ "$identity" != - ]] || { echo "Notarization needs a Developer ID identity" >&2; exit 1; }
  xcrun notarytool submit "$work/$artifact" --keychain-profile "$MURMUR_NOTARY_PROFILE" --wait >&2
  xcrun stapler staple "$app" >&2
  rm "$work/$artifact"
  ditto -c -k --keepParent "$app" "$work/$artifact"
fi
mv -f "$work/$artifact" "dist/$artifact"
rm -rf dist/Murmur.app
mv "$app" dist/Murmur.app
printf '%s\n' "$PWD/dist/$artifact"
