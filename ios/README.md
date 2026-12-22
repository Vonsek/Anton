# Anton for iPhone

The native app connects to the Anton instance on your own Windows computer. It needs iOS 17 or later and Tailscale on the phone. No prebuilt app is published yet.

## Connect

1. On Windows, open **Settings → Connections** and enable remote access. Follow the steps for Tailscale.
2. In the app, scan the QR code or paste the private link. The key stays in the iPhone Keychain and is only sent to your computer.

The app shows the main chat, threads and projects. It handles approvals, attachments, dictation, search, earlier messages and project goals. The app follows the phone's language, and you can choose any of the 21 languages in **Settings**.

Notifications come from a background check that iOS schedules. They can be late, and they stop while Tailscale is off or the app is force quit.

## How the code is shared

- `JarvisKit` holds the requests, response types and message state.
- The Mac app's conversation model is compiled into the phone app from `macOS/Sources/AntonMac`. The exact files are listed in `project.yml`. Its tests run with the Mac package.
- `locales/translations.json` holds all visible text. Run `python3 ios/scripts/make-strings.py` after changing a permission prompt.

## Build and test

Use a Mac with Xcode and [XcodeGen](https://github.com/yonaskolb/XcodeGen). Run from the repository root.

```sh
swift test --package-path ios/JarvisKit
swift test --package-path macOS
python3 -m unittest discover -s ios/scripts
cd ios && xcodegen generate && open Jarvis.xcodeproj
```

The macOS workflow compiles the app for the Simulator without signing. It never creates a package for a device.

## Install on your own iPhone

An iPhone only runs a signed app. Register your own identifiers for the app, the share extension and the widget. Create the two app groups named in `project.yml`. Change the identifiers in the Swift code and `project.yml` together if the names are taken.

| Way | Needs | A build works for |
| --- | --- | --- |
| [TestFlight](https://developer.apple.com/help/app-store-connect/test-a-beta-version/testflight-overview/) | [Apple Developer Program](https://developer.apple.com/programs/enroll/), 99 USD a year | 90 days |
| [Xcode with a free account](https://developer.apple.com/support/compare-memberships/) | A Mac and the phone | 7 days |

Never add certificates, provisioning profiles or App Store Connect keys to the repository.
