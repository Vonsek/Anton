"""Run Cargo's compiled desktop build script against disposable Git checkouts."""
from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile


def fixture(script: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="anton-stamp-") as directory:
        root = Path(directory) / "workspace"
        app = root / "crates/jarvis-app"
        app.mkdir(parents=True)
        (root / "assets").mkdir()
        (root / "scripts").mkdir()
        (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
        (root / "Cargo.lock").write_text("", encoding="utf-8")
        (app / "Cargo.toml").write_text('[package]\nname="app"\nversion="1.0.0"\n', encoding="utf-8")
        (app / "src").mkdir()
        (app / "src/main.rs").write_text("fn main() {}", encoding="utf-8")
        shutil.copyfile(Path(__file__).resolve().parents[1] / "assets/jarvis.ico", root / "assets/jarvis.ico")
        out = Path(directory) / "output"
        out.mkdir()

        def git(*args: str, cwd: Path = root) -> str:
            return subprocess.check_output(
                ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                 "-c", "commit.gpgsign=false", *args], cwd=cwd,
                stderr=subprocess.PIPE, text=True).strip()

        def metadata(tree: Path) -> tuple[str, set[Path]]:
            manifest = tree / "crates/jarvis-app"
            env = dict(os.environ, CARGO_MANIFEST_DIR=str(manifest), OUT_DIR=str(out),
                       HOST="x86_64-pc-windows-msvc", TARGET="x86_64-pc-windows-msvc",
                       CARGO_CFG_TARGET_ENV="msvc", CARGO_CFG_TARGET_ARCH="x86_64",
                       CARGO_PKG_VERSION="1.0.0", CARGO_PKG_VERSION_MAJOR="1",
                       CARGO_PKG_VERSION_MINOR="0", CARGO_PKG_VERSION_PATCH="0",
                       CARGO_PKG_VERSION_PRE="", CARGO_PKG_NAME="app",
                       CARGO_PKG_DESCRIPTION="test", CARGO_PKG_AUTHORS="Fixture")
            result = subprocess.run([script], cwd=manifest, env=env, capture_output=True,
                                    text=True, encoding="utf-8", timeout=30)
            if result.returncode:
                raise RuntimeError(result.stderr[:440])
            lines = result.stdout.splitlines()
            commit, = [v.split("=", 2)[2] for v in lines if v.startswith("cargo:rustc-env=ANTON_BUILD_COMMIT=")]
            watched = {(manifest / line.split("=", 1)[1]).resolve() for line in lines
                       if line.startswith("cargo:rerun-if-changed=")}
            return commit, watched

        git("init", "-b", "fixture")
        git("add", ".")
        git("commit", "-m", "Original")
        linked = Path(directory) / "linked tree"
        git("worktree", "add", "-b", "separate", str(linked), "HEAD")
        for tree in (root, linked):
            commit, watched = metadata(tree)
            assert commit == git("rev-parse", "HEAD", cwd=tree)
            branch = git("symbolic-ref", "HEAD", cwd=tree)
            for ref in ("HEAD", branch):
                location = git("rev-parse", "--path-format=absolute", "--git-path", ref, cwd=tree)
                assert Path(location).resolve() in watched, f"Cargo cannot observe {ref}"
            git("commit", "--allow-empty", "-m", "New revision", cwd=tree)
            assert metadata(tree)[0] == git("rev-parse", "HEAD", cwd=tree) != commit
            (tree / "crates/jarvis-app/src/main.rs").write_text("fn main() { panic!() }", encoding="utf-8")
            assert metadata(tree)[0] in ("", "unknown"), "Modified source claimed the committed version"
        print("PASS normal checkout, linked checkout, branch advance and uncommitted source")


if __name__ == "__main__":
    fixture(Path(sys.argv[1]).resolve())
