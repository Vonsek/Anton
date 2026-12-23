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

cat > "$work/look.swift" <<'SWIFT'
// look windows|texts|press PID [LABEL INDEX]|click PID TEXT
import ApplicationServices
import Foundation
let arguments = CommandLine.arguments
let owner = pid_t(arguments[2]) ?? 0

func read(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
    var value: CFTypeRef?
    return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}
func walk(_ element: AXUIElement, _ visit: (AXUIElement, [String]) -> Bool) -> Bool {
    let labels = ["AXValue", "AXTitle", "AXDescription"].compactMap { read(element, $0) as? String }.filter { !$0.isEmpty }
    if visit(element, labels) { return true }
    return (read(element, "AXChildren") as? [AXUIElement] ?? []).contains { walk($0, visit) }
}
let app = AXUIElementCreateApplication(owner)

switch arguments[1] {
case "windows":
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
    print(list.filter { $0[kCGWindowOwnerPID as String] as? Int == Int(owner) && $0[kCGWindowLayer as String] as? Int == 0 }.count)
case "texts":
    if !AXIsProcessTrusted() { print("(no permission to read the screen)") }
    _ = (read(app, "AXWindows") as? [AXUIElement] ?? []).contains { walk($0) { _, labels in labels.forEach { print($0) }; return false } }
case "press":
    var found = [AXUIElement]()
    _ = (read(app, "AXWindows") as? [AXUIElement] ?? []).contains {
        walk($0) { element, labels in
            if read(element, "AXRole") as? String == "AXButton", labels.contains(arguments[3]) { found.append(element) }
            return false
        }
    }
    print("\(found.count) buttons named \(arguments[3])")
    let index = Int(arguments[4]) ?? 0
    guard found.indices.contains(index), AXUIElementPerformAction(found[index], "AXPress" as CFString) == .success else { exit(1) }
case "click":
    // A real click on the last word of a text, which is where the sample has its link.
    var found: AXUIElement?
    _ = (read(app, "AXWindows") as? [AXUIElement] ?? []).contains {
        walk($0) { element, labels in
            guard read(element, "AXRole") as? String == "AXStaticText", labels.contains(where: { $0.contains(arguments[3]) }) else { return false }
            found = element
            return true
        }
    }
    var corner = CGPoint.zero, size = CGSize.zero
    guard let text = found, let position = read(text, "AXPosition"), let extent = read(text, "AXSize"),
          AXValueGetValue(position as! AXValue, .cgPoint, &corner), AXValueGetValue(extent as! AXValue, .cgSize, &size) else {
        print("No text \(arguments[3])")
        exit(1)
    }
    let point = CGPoint(x: corner.x + size.width - 30, y: corner.y + min(size.height / 2, 12))
    print("Click at \(point) in \(CGRect(origin: corner, size: size))")
    for kind in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
        CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left)?.post(tap: .cghidEventTap)
        usleep(150_000)
    }
default: exit(2)
}
SWIFT
swiftc -o "$work/look" "$work/look.swift"

windows() { "$work/look" windows "$(pgrep -x Anton)"; }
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
texts() { "$work/look" texts "$(pgrep -x Anton)"; }
missing=0
expect_text() {
  for _ in $(seq 10); do
    texts > "$work/texts" 2>&1 || true
    grep -qF "$1" "$work/texts" && return 0
    sleep 1
  done
  echo "Not on screen: $1. Found:"
  sort -u "$work/texts"
  missing=1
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
# Newer systems refuse a changed rule for trust settings, but root may add one. The alarm
# ends a password question that nobody can answer.
sudo perl -e 'alarm 60; exec @ARGV' security add-trusted-cert -d -r trustRoot \
  -k /Library/Keychains/System.keychain "$work/host/localhost.crt" || { echo "The certificate is not trusted."; exit 1; }
pbcopy < "$work/host/link"
osascript -e 'tell application id "org.antonlocal.mac" to activate' -e 'delay 1' \
  -e 'tell application "System Events" to keystroke "v" using command down' -e 'delay 1' \
  -e 'tell application "System Events" to key code 36'
expect_text "I started a thread for the tide tables."
sleep 2
screencapture -x "$shots/packaged-connected.png"
echo "Copy the code in an answer"
# The first message has one Copy button, then the code block has its own.
"$work/look" press "$(pgrep -x Anton)" Copy 1 || missing=1
sleep 1
[ "$(pbpaste)" = "tide --month 3" ] || { echo "The clipboard does not hold the code."; missing=1; }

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

echo "Follow a link in an answer and go back"
"$work/look" click "$(pgrep -x Anton)" "I started a thread for the tide tables." || missing=1
expect_text "March matches the printed table"
screencapture -x "$shots/packaged-linked.png"
"$work/look" press "$(pgrep -x Anton)" "Back, Anton" 0 || missing=1
expect_text "I started a thread for the tide tables."
screencapture -x "$shots/packaged-back.png"
exit "$missing"
