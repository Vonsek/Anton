from pathlib import Path
import tempfile, os, subprocess, sys, time
exe = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory() as root:
    home = Path(root) / "data"
    env = dict(os.environ, JARVIS_HOME=str(home), JARVIS_STORAGE_ROOT=str(Path(root) / "storage"))
    children = []
    def launch():
        startup = subprocess.STARTUPINFO()
        startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        startup.wShowWindow = subprocess.SW_HIDE
        children.append(subprocess.Popen([exe], env=env, startupinfo=startup))
    try:
        import msvcrt
        home.mkdir()
        with (home / "anton.lock").open("w+b") as owner:
            msvcrt.locking(owner.fileno(), msvcrt.LK_NBLCK, 1)
            launch()
            deadline = time.monotonic() + 15
            while not (home / "anton.activate").is_file():
                assert children[-1].poll() is None and time.monotonic() < deadline, "did not ask for the window"
                time.sleep(0.05)
            # The living one answers by taking the file, and then the second one leaves.
            (home / "anton.activate").unlink()
            assert children[-1].wait(10) == 0 and not (home / "jarvis.db").exists(), "started a second supervisor"
            children.clear()
        for i in range(3):
            launch()
        deadline = time.monotonic() + 18
        while [p.poll() for p in children].count(0) < 2 and time.monotonic() < deadline:
            time.sleep(0.2)
        time.sleep(1)
        codes = [p.poll() for p in children]
        print("three simultaneous starts", codes)
        assert codes.count(None) == 1 and codes.count(0) == 2, codes
        assert (home / "jarvis.db").is_file()
        primary = children[codes.index(None)]
        primary.terminate()
        primary.wait(5)
        launch()
        time.sleep(3)
        assert children[-1].poll() is None
        print("restart after abrupt exit OK")
    finally:
        for p in children:
            if p.poll() is None:
                p.terminate()
                p.wait(5)
