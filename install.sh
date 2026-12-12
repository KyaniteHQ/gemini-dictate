#!/bin/sh
# Build the app, sign it, and start it now and at every login.
#   ./install.sh              install or update
#   ./install.sh uninstall    stop and remove
set -eu
cd "$(dirname "$0")"

ID=com.fc.gemini-dictate
APP="$HOME/Applications/GeminiDictate.app"
AGENT="$HOME/Library/LaunchAgents/$ID.plist"
LOG="$HOME/Library/Logs/gemini-dictate.log"
# A fixed identity keeps the macOS permissions after a rebuild. "-" is an ad-hoc signature.
SIGN_ID="${SIGN_ID:-Developer ID Application}"

launchctl bootout "gui/$(id -u)/$ID" 2>/dev/null || true
if [ "${1:-}" = uninstall ]; then
    rm -rf "$APP" "$AGENT"
    echo "removed"
    exit 0
fi

cargo build --release
mkdir -p "$APP/Contents/MacOS" "$(dirname "$AGENT")"
cp target/release/gemini-dictate "$APP/Contents/MacOS/"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>CFBundleIdentifier</key><string>$ID</string>
    <key>CFBundleName</key><string>GeminiDictate</string>
    <key>CFBundleExecutable</key><string>gemini-dictate</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>LSUIElement</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Dictation records your voice while you hold the hotkey.</string>
</dict></plist>
PLIST
codesign --force --sign "$SIGN_ID" "$APP"

cat > "$AGENT" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>Label</key><string>$ID</string>
    <key>ProgramArguments</key><array><string>$APP/Contents/MacOS/gemini-dictate</string></array>
    <key>AssociatedBundleIdentifiers</key><string>$ID</string>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>ProcessType</key><string>Interactive</string>
    <key>LimitLoadToSessionType</key><string>Aqua</string>
    <key>StandardOutPath</key><string>$LOG</string>
    <key>StandardErrorPath</key><string>$LOG</string>
</dict></plist>
PLIST
launchctl bootstrap "gui/$(id -u)" "$AGENT"
echo "started. Log: $LOG"
