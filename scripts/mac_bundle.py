"""Validate the exact contents of a signed universal Mac archive before upload."""
from pathlib import Path
import plistlib
import stat
import struct
import sys
from zipfile import ZipFile

ROOT = "Anton.app/Contents/"
FILES = {
    "Info.plist", "MacOS/Anton", "_CodeSignature/CodeResources",
    "Resources/Anton.icns", "Resources/glod-poster.png", "Resources/glod.png",
    "Resources/InstrumentSerif.ttf", "Resources/instrumentserif-OFL.txt",
    "Resources/translations.json",
}


def verify(archive: Path) -> None:
    with ZipFile(archive) as package:
        names = {ROOT + path for path in FILES}
        expected_dirs = {str(parent).replace("\\", "/") + "/" for path in names
                         for parent in Path(path).parents if str(parent) != "."}
        seen: set[str] = set()
        for item in package.infolist():
            name = item.filename
            if (name in seen or name not in names | expected_dirs
                    or stat.S_ISLNK(item.external_attr >> 16)):
                raise ValueError(f"unexpected archive entry: {name}")
            seen.add(name)
        if names - seen:
            raise ValueError(f"missing bundle files: {sorted(names - seen)}")
        meta = plistlib.loads(package.read(ROOT + "Info.plist"))
        if (meta.get("CFBundleIdentifier") != "org.antonlocal.mac"
                or meta.get("CFBundleExecutable") != "Anton"
                or meta.get("LSMinimumSystemVersion") != "14.0"
                or not str(meta.get("CFBundleVersion", "")).isdigit()):
            raise ValueError("invalid application identity or minimum OS")
        with package.open(ROOT + "MacOS/Anton") as executable:
            header = executable.read(48)
        if (len(header) != 48 or struct.unpack_from(">II", header) != (0xCAFEBABE, 2)
                or {struct.unpack_from(">I", header, start)[0] for start in (8, 28)}
                != {0x100000C, 0x1000007}):
            raise ValueError("a universal arm64 and x86_64 binary is required")
        if package.testzip() is not None:
            raise ValueError("corrupt archive")


if __name__ == "__main__":
    verify(Path(sys.argv[1]))
