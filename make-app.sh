#!/bin/sh
# Wrap a built binary in a signed GeminiDictate.app.
#   ./make-app.sh <path/to/GeminiDictate.app> <path/to/binary>
# SIGN_ID picks the signing identity. A fixed identity keeps the macOS permissions
# after a rebuild. "-" is an ad-hoc signature. HARDENED=1 turns on the hardened
# runtime, which notarization needs.
set -eu
APP="$1"
BINARY="$2"
ID=com.fc.gemini-dictate
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$(dirname "$0")/Cargo.toml" | head -1)

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "$BINARY" "$APP/Contents/MacOS/gemini-dictate"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>CFBundleIdentifier</key><string>$ID</string>
    <key>CFBundleName</key><string>GeminiDictate</string>
    <key>CFBundleExecutable</key><string>gemini-dictate</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>LSUIElement</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Dictation records your voice while you hold the hotkey.</string>
</dict></plist>
PLIST
if [ "${HARDENED:-}" = 1 ]; then
    ENTITLEMENTS=$(mktemp)
    cat > "$ENTITLEMENTS" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>com.apple.security.device.audio-input</key><true/>
</dict></plist>
PLIST
    codesign --force --timestamp --options runtime --entitlements "$ENTITLEMENTS" \
        --sign "${SIGN_ID:-Developer ID Application}" "$APP"
    rm -f "$ENTITLEMENTS"
else
    codesign --force --sign "${SIGN_ID:-Developer ID Application}" "$APP"
fi
