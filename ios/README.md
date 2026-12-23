# Anton for iPhone

The native app connects to the Anton instance on your own Windows computer. It needs iOS 17 or later and Tailscale on the phone. No signed app is published. You install it yourself with Sideloadly.

## Install with Sideloadly on Windows

You need Windows 11, a USB cable and an Apple account. A free account is enough. [Sideloadly](https://sideloadly.io/) states support for Windows 7 to 11 and iOS 7 to 27 and later.

**About the Apple account.** Sideloadly asks for your Apple account email and password, because Apple creates the signature. [Its FAQ](https://sideloadly.io/faq) says that they are only sent to Apple. That is the maker's own statement and this project has not checked it. If you choose **Remote Anisette**, Sideloadly's server also receives your IP address, operating system and Sideloadly version. A separate Apple account used only for this is the more careful choice. Choose before the first installation, because every update needs the same account.

### First installation

1. If you have iTunes or iCloud from the Microsoft Store, uninstall them. Sideloadly needs the web versions, which are linked under the Windows download on [sideloadly.io](https://sideloadly.io/).
2. Install iTunes and iCloud, and then Sideloadly, from that page.
3. Sign in to GitHub and open the newest green **macOS** run under **Actions**. Download `iphone-unsigned` at the bottom of the page. It is kept for one day. If it is gone, fork the repository and run the macOS workflow in your fork. Unzip the download to get `Anton.ipa`, and keep that file.
4. Connect the iPhone by USB, unlock it and tap **Trust**.
5. Open Sideloadly and drag `Anton.ipa` into it. Enter your Apple account. Do not change the bundle ID or other advanced options.
6. Leave automatic refresh on and start the installation. Enter Apple's verification code if you are asked for it.
7. On the iPhone, open **Settings → General → VPN & Device Management**. Tap your Apple account email and trust it.
8. Open **Settings → Privacy & Security → Developer Mode** and turn it on. The iPhone restarts. The choice appears after the first installation.
9. Turn on Tailscale on the iPhone. Open Anton and scan the QR code from **Settings → Connections** in Anton on Windows.

### Automatic renewal

A free account signs an app for 7 days. The Sideloadly Daemon on the PC renews it before then.

1. Connect the iPhone by USB and open iTunes. Select the iPhone, then **Summary → Options**. Turn on **Sync with this iDevice over Wi-Fi**, then choose **Sync** and **Done**.
2. Let the Sideloadly Daemon start with Windows. If it does not, automatic renewal is off.
3. At least every few days, have the PC on and the iPhone on the same network with its screen on. USB also works.

### Update, or repair an expired app

1. Do not delete Anton from the iPhone. Deleting it removes the settings and unsent drafts.
2. Drag the new `Anton.ipa` into Sideloadly. If the app has only expired, use the file you kept.
3. Use **the same Apple account and the same bundle ID** as before, and leave automatic refresh on. Sideloadly then installs over the old app.
4. Open Anton. The connection, the settings and unsent text are still there. A file attached to an unsent message must be chosen again. The conversations are always on your computer.

If the account or bundle ID changes, the iPhone treats Anton as a different app and you must scan the QR code again.

### Limits

- A free Apple account can have [3 apps on a phone and register 10 App IDs, which expire after 7 days](https://developer.apple.com/support/compare-memberships/). Anton uses one of each.
- Push messages need a paid membership. Anton uses background checks instead, so notifications can be late or missing.
- The widget and sharing from other apps are not in this package. The package asks for no entitlements, so there is nothing a free account cannot sign.

Checked against Sideloadly 0.80.0 and its website on 22 December 2026. The site does not date its versions. It does not describe how Sideloadly treats app groups or the Keychain, and it does not say how long the iPhone must stay in reach. The renewal and the update have not yet been tested on an iPhone.

## Connect

1. On Windows, open **Settings → Connections** and enable remote access. Follow the steps for Tailscale.
2. In the app, scan the QR code or paste the private link. The key stays in the iPhone Keychain and is only sent to your computer.

The app shows the main chat, threads grouped by project folder, and projects. Tap the name of a thread in an answer to open it, and go back to return to the answer. It handles approvals, attachments, dictation, search, earlier messages and project goals. The app follows the phone's language, and you can choose any of the 21 languages in **Settings**.

Notifications come from a background check that iOS schedules. They never show the request itself, so they offer **Deny** but not **Allow**. They can be late, and they stop while Tailscale is off or the app is force quit.

## How the code is shared

- `JarvisKit` holds the requests, response types and message state.
- The Mac app's conversation model is compiled into the phone app from `macOS/Sources/AntonMac`. The exact files are listed in `project.yml`. Its tests run with the Mac package.
- `JarvisKit/Tests/JarvisKitTests/Fixtures/contract-*.json` are examples of what Windows sends and expects, with invented content. `contract-fields.json` lists every field the app reads. Change them together with the Windows server.
- `locales/translations.json` holds all visible text. Run `python3 ios/scripts/make-strings.py` after changing a permission prompt.

## Build and test

Use a Mac with Xcode and [XcodeGen](https://github.com/yonaskolb/XcodeGen). Run from the repository root.

```sh
swift test --package-path ios/JarvisKit
swift test --package-path macOS
python3 -m unittest discover -s ios/scripts
cd ios && xcodegen generate && open Jarvis.xcodeproj
```

The macOS workflow pairs the app in the Simulator with `scripts/sample-host.py`, which serves the same examples. It opens a thread, sends a message, answers two requests and keeps screenshots. It then builds `Anton.ipa`, an unsigned arm64 package for an iPhone, from `sideload.yml`. `scripts/check-ipa.py` rejects a package with a signature, a provisioning profile or anything that looks like a key. A green run keeps the file for one day.

`sideload.yml` leaves out the widget and the share extension. Each would use one more App ID, and both need app groups, which an unsigned package cannot request. `project.yml` builds the app with them for people who sign in Xcode. The app hides what is missing and says so in **Settings**.

## Sign with your own developer team

Register your own identifiers for the app, the share extension and the widget, and create the two app groups named in `project.yml`. Change the identifiers in the Swift code and `project.yml` together. Never add certificates, provisioning profiles or App Store Connect keys to the repository.
