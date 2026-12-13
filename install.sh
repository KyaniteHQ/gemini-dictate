#!/bin/sh
# Build the app, sign it, and start it now and at every login.
#   ./install.sh              build from source, then install or update
#   PREBUILT_APP=path/to/GeminiDictate.app ./install.sh    install an app from a release, no Rust needed
#   ./install.sh uninstall    stop and remove
set -eu
cd "$(dirname "$0")"

ID=com.fc.gemini-dictate
APP="$HOME/Applications/GeminiDictate.app"
AGENT="$HOME/Library/LaunchAgents/$ID.plist"
LOG="$HOME/Library/Logs/gemini-dictate.log"
launchctl bootout "gui/$(id -u)/$ID" 2>/dev/null || true
if [ "${1:-}" = uninstall ]; then
    rm -rf "$APP" "$AGENT"
    echo "removed"
    exit 0
fi

mkdir -p "$(dirname "$AGENT")" "$(dirname "$APP")"
if [ -n "${PREBUILT_APP:-}" ]; then
    # Install an app from a release. It keeps its own signature.
    rm -rf "$APP"
    ditto "$PREBUILT_APP" "$APP"
else
    cargo build --release
    ./make-app.sh "$APP" target/release/gemini-dictate
fi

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
