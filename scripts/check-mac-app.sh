#!/bin/bash
# Uses the packaged Mac app as its owner does: unzip, start, close and reopen
# the window, connect. Only for a disposable runner, because it trusts a
# certificate made for this run. The conversations come from the sample host.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${RUNNER_TEMP:?}"
zip="$1"
shots="$2"
work="$RUNNER_TEMP/packaged-app"
mkdir -p "$work" "$shots"
ditto -x -k "$zip" "$work"
app="$work/Anton.app"
codesign --verify --deep --strict "$app"

host=""
finish() {
  code=$?
  if [ "$code" != 0 ]; then
    screencapture -x "$shots/packaged-failed.png" || true
    texts || true
    find "$HOME/Library/Logs/DiagnosticReports" -name 'Anton*' -exec head -c 6000 {} \; || true
    tail -n 20 "$work/host.log" || true
  fi
  [ -z "$host" ] || kill "$host" || true
  pkill -x Anton || true
  exit "$code"
}
trap finish EXIT

cat > "$work/windows.swift" <<'SWIFT'
import CoreGraphics
import Foundation
let owner = Int(CommandLine.arguments[1])
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
print(list.filter { $0[kCGWindowOwnerPID as String] as? Int == owner && $0[kCGWindowLayer as String] as? Int == 0 }.count)
SWIFT
swiftc -o "$work/windows" "$work/windows.swift"

windows() { "$work/windows" "$(pgrep -x Anton)"; }
expect_windows() {
  for _ in $(seq 40); do
    [ "$(windows)" = "$1" ] && return 0
    sleep 0.5
  done
  echo "Expected $1 windows, found $(windows)."
  return 1
}
close_window() {
  osascript -e 'tell application "System Events" to tell process "Anton" to click (first button of window 1 whose subrole is "AXCloseButton")' >/dev/null
  expect_windows 0
}
texts() {
  osascript <<'SCRIPT'
tell application "System Events" to tell process "Anton"
  set found to ""
  repeat with part in (entire contents of window 1)
    -- Not every element has each of these.
    try
      set found to found & (value of part as text) & linefeed
    end try
    try
      set found to found & (name of part as text) & linefeed
    end try
    try
      set found to found & (description of part as text) & linefeed
    end try
  end repeat
  return found
end tell
SCRIPT
}
expect_text() {
  for _ in $(seq 10); do
    texts > "$work/texts" 2>&1 || true
    grep -qF "$1" "$work/texts" && return 0
    sleep 1
  done
  echo "Not on screen: $1. Found:"
  sort -u "$work/texts"
  return 1
}

echo "First start on a Mac in Swedish"
open "$app" --args -AppleLanguages "(sv-SE)"
sleep 12
first="$(pgrep -x Anton)"
expect_windows 1
screencapture -x "$shots/packaged-first-start.png"
echo "Close the window and open it again from the Dock"
close_window
sleep 3
[ "$(pgrep -x Anton)" = "$first" ]
open "$app"
expect_windows 1
[ "$(pgrep -x Anton)" = "$first" ]
echo "Quit with a closed window, then start again"
close_window
osascript -e 'tell application id "org.antonlocal.mac" to quit'
for _ in $(seq 20); do pgrep -x Anton >/dev/null || break; sleep 0.5; done
open "$app" --args -AppleLanguages "(en-US)"
sleep 5
expect_windows 1
expect_text "Connect to your Windows PC"

echo "Connect to the sample host"
python3 -u ios/scripts/sample-host.py "$work/host" 8443 > "$work/host.log" 2>&1 &
host=$!
for _ in $(seq 20); do [ -s "$work/host/link" ] && break; sleep 0.5; done
sudo security authorizationdb write com.apple.trust-settings.admin allow
sudo security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain "$work/host/localhost.crt"
pbcopy < "$work/host/link"
osascript -e 'tell application id "org.antonlocal.mac" to activate' -e 'delay 1' \
  -e 'tell application "System Events" to keystroke "v" using command down' -e 'delay 1' \
  -e 'tell application "System Events" to key code 36'
expect_text "I started a thread for the tide tables."
sleep 2
screencapture -x "$shots/packaged-connected.png"

echo "Keep looking with a closed window"
close_window
badge="$(osascript -e 'tell application "System Events" to tell process "Dock" to get value of attribute "AXStatusLabel" of UI element "Anton" of list 1')"
echo "Dock badge: $badge"
before="$(grep -c 'GET /api/state' "$work/host.log")"
sleep 45
after="$(grep -c 'GET /api/state' "$work/host.log")"
echo "Polls with a closed window in 45 seconds: $((after - before))"
[ "$((after - before))" -ge 1 ] && [ "$((after - before))" -le 5 ]
open "$app"
expect_windows 1
expect_text "I started a thread for the tide tables."
screencapture -x "$shots/packaged-reopened.png"
