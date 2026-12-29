# Anton on iPhone

Windows runs Anton and stores your conversations. Keep the PC awake and connected while you use your phone.

## Use Safari

Follow the [connection steps](../README.md#continue-on-another-device) to open the private web interface. Choose **Share → Add to Home Screen** for a shortcut. This opens the web interface without installing the native app.

## Pair the native app

This directory contains the SwiftUI app for iOS 17 or later. If you have the app installed, pair it directly with your Windows PC.

1. Turn on Tailscale on your iPhone.
2. In Anton on Windows, open **Settings → Connections**.
3. In the iPhone app, choose **Scan the QR code** and scan the code on the PC. You can also enter the link in **Private link** and tap **Connect**.

Keep the QR code and link private. After pairing, use the chat list to open a thread or search conversations.

## Shared Apple client code

The iPhone and Mac apps share the [JarvisKit](JarvisKit/Package.swift) Swift package for pairing, chat state and API messages. From the repository root on a Mac, run the package tests with `swift test --package-path ios/JarvisKit`. These tests do not require app signing.
