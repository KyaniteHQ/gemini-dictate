#!/bin/sh
# Build a universal app and publish it as a GitHub release.
#   ./release.sh              release the version in Cargo.toml
# Set NOTARY_PROFILE to a notarytool keychain profile to notarize the app:
#   xcrun notarytool store-credentials <profile>
set -eu
cd "$(dirname "$0")"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
OUT=target/release-app
ZIP="$OUT/GeminiDictate-$VERSION-macos-universal.zip"

for target in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --target "$target"
done
mkdir -p "$OUT"
lipo -create -output "$OUT/gemini-dictate" \
    target/aarch64-apple-darwin/release/gemini-dictate target/x86_64-apple-darwin/release/gemini-dictate

if [ -n "${NOTARY_PROFILE:-}" ]; then
    HARDENED=1 ./make-app.sh "$OUT/GeminiDictate.app" "$OUT/gemini-dictate"
    ditto -c -k --keepParent "$OUT/GeminiDictate.app" "$ZIP"
    xcrun notarytool submit "$ZIP" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$OUT/GeminiDictate.app"
else
    echo "NOTARY_PROFILE is not set: the app is signed but not notarized"
    ./make-app.sh "$OUT/GeminiDictate.app" "$OUT/gemini-dictate"
fi
rm -f "$ZIP"
ditto -c -k --keepParent "$OUT/GeminiDictate.app" "$ZIP"
shasum -a 256 "$ZIP"
gh release create "v$VERSION" "$ZIP" --title "v$VERSION" --generate-notes
