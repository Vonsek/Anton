#!/usr/bin/env python3
"""Writes the texts iOS itself shows (permission prompts and Shortcuts) from the shared catalog.

    python3 ios/scripts/make-strings.py
"""
import json
import os

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
OUT = os.path.join(ROOT, "ios", "App", "Localized")
USAGE = {
    "NSMicrophoneUsageDescription": "Anton uses the microphone when you tap the microphone button. The recording is sent to your own computer.",
    "NSLocalNetworkUsageDescription": "Anton connects to your own computer to show conversations and send messages.",
    "NSCameraUsageDescription": "The camera is only used to scan the QR code that Anton shows on your computer.",
}
SHORTCUTS = ["Open the main conversation", "Talk to Anton"]


def files():
    with open(os.path.join(ROOT, "locales", "translations.json"), encoding="utf-8") as source:
        catalog = json.load(source)

    def table(rows):
        return "".join(f"{json.dumps(k)} = {json.dumps(v, ensure_ascii=False)};\n" for k, v in rows)

    for index, language in enumerate(catalog["languages"]):
        folder = os.path.join(OUT, language["id"] + ".lproj")
        text = lambda key: catalog["messages"][key][index]
        yield os.path.join(folder, "InfoPlist.strings"), table((k, text(v)) for k, v in USAGE.items())
        yield os.path.join(folder, "Localizable.strings"), table((k, text(k)) for k in SHORTCUTS)


if __name__ == "__main__":
    for path, content in files():
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="\n") as target:
            target.write(content)
