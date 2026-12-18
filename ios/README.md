# Shared Apple client code

Anton targets Windows and macOS. To use Anton on an iPhone, open the private web interface in Safari. Follow the [connection steps](../README.md#continue-on-another-device).

The `JarvisKit` Swift package implements the request and response types, chat state and pairing format used by the desktop companion. The older phone prototype is retained here for compatibility and reference. Native iPhone builds have been retired.

Run the shared client tests on a Mac with `swift test --package-path ios/JarvisKit` from the repository root. No signing key is needed for those tests.
