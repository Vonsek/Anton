"""Package a Windows release from a clean build directory. Python 3.11+."""
from __future__ import annotations

import argparse
from hashlib import sha256
from pathlib import Path
import re
import subprocess
import tomllib
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
PROGRAMS = ("jarvis.exe", "jarvis-mcp.exe")
NOTICES = ("README.md", "THIRD_PARTY.md", "LICENSES/Apache-2.0.txt", "assets/fonts/LICENSE.txt",
           "assets/fonts/manrope-OFL.txt", "assets/fonts/OFL-Schibsted.txt", "assets/fonts/instrumentserif-OFL.txt")
SUPPLEMENT = ("OFL.txt", "UFL.txt", "emoji-icon-font-mit-license.txt", "Hack-Regular.txt", "egui-icons.txt")
PACKAGE = re.compile(r"([\w-]+) v([0-9][a-zA-Z0-9.+-]*)(?: .*)?", flags=re.ASCII)
LICENSE_NAME = re.compile(r"(?:LICEN[SC]ES?|COPYING|NOTICE|COPYRIGHT|UNLICENSE)(?:[-_.][\w.-]+)?", re.I)


def file_contents(path: Path) -> bytes:
    if path.is_symlink() or not path.is_file():
        raise FileNotFoundError(f"Expected regular file {path.name}")
    return path.read_bytes()


def dependencies(tree: str) -> list[tuple[str, str]]:
    result: set[tuple[str, str]] = set()
    for line in tree.strip().splitlines():
        match = PACKAGE.fullmatch(line)
        if not match:
            raise ValueError(f"Malformed cargo tree row: {line[:50]}")
        name, version = match.groups()
        if name not in ("jarvis-app", "jarvis-core", "jarvis-learning", "jarvis-icon", "jarvis-setup"):
            result.add((name, version))
    if not result:
        raise ValueError("Missing cargo tree")
    return sorted(result)


def license_files(source: Path, expression: str) -> list[Path]:
    files = [p for p in source.iterdir() if LICENSE_NAME.fullmatch(p.name) and p.is_file()]
    if source.name.startswith("epaint_default_fonts-"):
        files.extend(source / "fonts" / name for name in SUPPLEMENT)
    if not files:
        if expression in ("Apache-2.0", "MIT OR Apache-2.0", "Apache-2.0 OR MIT"):
            files.append(ROOT / "LICENSES/Apache-2.0.txt")
        elif expression == "BSL-1.0":
            # The Boost license is common to clipboard-win and error-code.
            files.extend(sorted(source.parent.glob("error-code-*/LICENSE"))[:1])
    if not files:
        raise ValueError(f"Missing license for {source.name}")
    return sorted(files)


def notices(home: Path, tree: str, commit: str) -> dict[str, bytes]:
    result = {name: file_contents(ROOT / name) for name in NOTICES}
    workspace = tomllib.loads(file_contents(ROOT / "Cargo.toml").decode("utf-8"))
    patches = workspace.get("patch", {}).get("crates-io", {})
    manifest = ["Windows dependencies. Each link supplies the corresponding crate source.", ""]
    for name, version in dependencies(tree):
        library = f"{name}-{version}"
        if name in patches:
            source = (ROOT / patches[name]["path"]).resolve(strict=True)
            relative = source.relative_to((ROOT / "vendor").resolve()).as_posix()
            url = f"https://github.com/Vonsek/Anton/tree/{commit}/vendor/{relative}"
        else:
            paths = list((home / "registry/src").glob(f"index.crates.io-*/{library}"))
            if len(paths) != 1:
                raise ValueError(f"Expected one cached source directory for {library}")
            source = paths[0]
            url = f"https://crates.io/crates/{name}/{version}"
        package = tomllib.loads(file_contents(source / "Cargo.toml").decode("utf-8"))["package"]
        if package["name"] != name or package["version"] != version:
            raise ValueError(f"Wrong source metadata for {library}")
        expression = package.get("license", "see license files")
        manifest.append(f"{library}    {expression}    {url}")
        for path in license_files(source, expression):
            result[f"LICENSES/crates/{library}/{path.name}"] = file_contents(path)
    result["DEPENDENCIES.txt"] = ("\n".join(manifest) + "\n").encode("utf-8")
    return result


def build(release: Path, out: Path, cargo_home: Path, tree: str, commit: str) -> Path:
    if not re.fullmatch(r"[a-f0-9]{40}", commit):
        raise ValueError("Expected a complete source revision")
    payload = {name: file_contents(release / name) for name in PROGRAMS}
    if not all(binary.startswith(b"MZ") for binary in payload.values()):
        raise ValueError("Expected Windows binaries")
    if commit.encode("ascii") not in payload["jarvis.exe"]:
        raise ValueError("This executable was built from another revision")
    payload.update(notices(cargo_home, tree, commit))
    receipt = [f"Anton for Windows x64, revision {commit}", ""]
    receipt.extend(f"{sha256(payload[name]).hexdigest()}  {name}" for name in PROGRAMS)
    payload["BUILD.txt"] = ("\n".join(receipt) + "\n").encode("ascii")
    out.mkdir(exist_ok=True, parents=True)
    name = f"Anton-Windows-x64-{commit[:8]}.zip"
    target = out / name
    checksum = target.with_suffix(".zip.sha256")
    if checksum.exists():
        raise FileExistsError(checksum)
    with ZipFile(target, "x", ZIP_DEFLATED, compresslevel=6) as archive:
        for entry, content in sorted(payload.items()):
            archive.writestr(entry, content)
    with checksum.open("x", encoding="ascii", newline="\n") as f:
        f.write(sha256(target.read_bytes()).hexdigest() + "  " + name + "\n")
    return target


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--tree", type=Path, required=True, help="UTF-8 cargo tree output without prefixes")
    parser.add_argument("--cargo-home", type=Path, required=True)
    parser.add_argument("--commit", help="Full SHA of the built revision; defaults to HEAD")
    args = parser.parse_args()
    revision = args.commit or subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True
    ).strip()
    print(build(args.bin_dir, args.out, args.cargo_home, args.tree.read_text(encoding="utf-8-sig"), revision))


if __name__ == "__main__":
    main()
