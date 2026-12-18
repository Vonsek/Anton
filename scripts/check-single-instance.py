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
            time.sleep(2)
            assert children[-1].poll() == 0 and not (home / "jarvis.db").exists(), "started a second supervisor"
            assert (home / "anton.activate").is_file()
            children.clear()
        for i in range(3):
            launch()
        time.sleep(5)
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
