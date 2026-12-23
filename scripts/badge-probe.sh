#!/bin/bash
# Temporary: three small apps set the badge "5". "plain" never asks for notifications,
# "once" asks and sets the badge once, "again" asks and sets it every second like Anton.
set -uo pipefail
work="${RUNNER_TEMP:?}/badge"
mkdir -p "$work"
cat > "$work/app.swift" <<'SWIFT'
import AppKit
import UserNotifications
let mode = Bundle.main.object(forInfoDictionaryKey: "CFBundleName") as! String
func note(_ text: String) {
    let file = URL(fileURLWithPath: "/tmp/\(mode).log")
    let old = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
    try? (old + text + "\n").write(to: file, atomically: true, encoding: .utf8)
}
final class Delegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.dockTile.badgeLabel = "5"
        guard mode != "Plain" else { return }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) { granted, error in
            note("answer: \(granted) \(String(describing: error))")
        }
        Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in
            if mode == "Again" { NSApp.dockTile.badgeLabel = "5" }
            UNUserNotificationCenter.current().getNotificationSettings { note("status \($0.authorizationStatus.rawValue) badge \($0.badgeSetting.rawValue)") }
        }
    }
}
let delegate = Delegate()
NSApplication.shared.setActivationPolicy(.regular)
NSApplication.shared.delegate = delegate
NSApplication.shared.run()
SWIFT
cat > "$work/allow.swift" <<'SWIFT'
import AppKit
import ApplicationServices
func read(_ e: AXUIElement, _ n: String) -> CFTypeRef? { var v: CFTypeRef?; return AXUIElementCopyAttributeValue(e, n as CFString, &v) == .success ? v : nil }
var allowed = 0
func walk(_ e: AXUIElement, _ depth: Int) {
    var names: CFArray?
    AXUIElementCopyActionNames(e, &names)
    let actions = names as? [String] ?? []
    let labels = ["AXTitle", "AXDescription", "AXValue"].compactMap { read(e, $0) as? String }
    print(String(repeating: " ", count: depth), read(e, "AXRole") as? String ?? "?", labels, actions)
    if let allow = actions.first(where: { $0.contains("Allow") && !$0.contains("Don") }) {
        print("allow:", AXUIElementPerformAction(e, allow as CFString).rawValue); allowed += 1
    } else if labels.contains("Allow") {
        print("press:", AXUIElementPerformAction(e, "AXPress" as CFString).rawValue); allowed += 1
    }
    for child in read(e, "AXChildren") as? [AXUIElement] ?? [] { walk(child, depth + 1) }
}
for app in NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.notificationcenterui") {
    for window in read(AXUIElementCreateApplication(app.processIdentifier), "AXWindows") as? [AXUIElement] ?? [] { walk(window, 0) }
}
print("allowed \(allowed)")
SWIFT
swiftc -o "$work/app" "$work/app.swift" && swiftc -o "$work/allow" "$work/allow.swift" || exit 1
for name in Plain Once Again; do
  app="$work/$name.app"
  mkdir -p "$app/Contents/MacOS"
  cp "$work/app" "$app/Contents/MacOS/$name"
  cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>org.example.badge.$name</string>
<key>CFBundleName</key><string>$name</string><key>CFBundleExecutable</key><string>$name</string>
<key>CFBundlePackageType</key><string>APPL</string></dict></plist>
PLIST
  codesign --force --sign - "$app"
  open "$app"
done
look() {
  echo "== $1"
  for name in Plain Once Again; do
    echo "$name: $(osascript -e "tell application \"System Events\" to tell process \"Dock\" to get value of attribute \"AXStatusLabel\" of UI element \"$name\" of list 1" 2>&1) | $(tail -n 1 "/tmp/$name.log" 2>/dev/null)"
  done
  screencapture -x "$work/$1.png"
}
sleep 8
look asked
for _ in 1 2 3; do "$work/allow"; sleep 4; done
look answered
sleep 5
look later
grep -h answer /tmp/Once.log /tmp/Again.log
pkill -x Plain; pkill -x Once; pkill -x Again
exit 0
