"""Run finished test programs outside the build slot, so the next build can start.

1. Under the guard, build everything and run only the tests that start cargo themselves:
     cargo test --workspace --no-fail-fast -- lab_ review_proof::tests rust_review_rejects *> build.log
2. After it, run all the others. Two more words after the log run only tests with either in the name.
     python scripts/run_tests.py build.log

Every test must be accounted for: run here, or passed in the build log. These programs do not
get cargo on PATH. A new test that needs it fails here, instead of compiling beside another
build, and belongs in the first step. Do not build in the same target folder meanwhile.
"""
import argparse, ctypes, msvcrt, os, pathlib, re, subprocess, sys, tempfile, threading, time
from concurrent.futures import ThreadPoolExecutor

ROOT = pathlib.Path(__file__).resolve().parents[1]
PART = 25  # Tests per process. Small parts keep all workers busy to the end.
KEEP_FREE = 12 << 30  # A build refuses to start below 8 GB. The parts together use about 4 GB.
BELOW_NORMAL, NO_WINDOW = 0x4000, 0x08000000


def programs(log):
    """(package, program) for every test program of this cargo run."""
    if not re.search(r"^\s+Finished `test` profile", log, re.M):
        sys.exit("The build did not finish.")
    found = dict.fromkeys(re.findall(r"^\s+(?:Running|Executable) .*\((.+\.exe)\)\s*$", log, re.M))
    return [(re.search(r"[\\/]debug[\\/]build[\\/]([\w-]+)[\\/]", exe)[1], pathlib.Path(exe)) for exe in found]


def passed_in_build(log):
    """The tests that passed under the guard, per program."""
    passed = {}
    for section in re.split(r"^\s+(?=(?:Running|Doc-tests) )", log, flags=re.M)[1:]:
        exe = re.match(r"Running .*\((.+\.exe)\)", section)
        if exe:
            # Output from a test's own threads can land between its name and its result.
            rows = re.split(r"\btest (?=\S+ \.\.\. )", section.split("\nfailures:")[0])[1:]
            passed[pathlib.Path(exe[1])] = {r.split(" ")[0] for r in rows if re.search(r"\bok\s*$", r.split("\ntest result")[0], re.M)}
        elif not re.search(r"; 0 filtered out", section):
            sys.exit("Doc tests were left out. Run under the guard: cargo test --workspace --doc")
    return passed


def summary(text, names):
    """[passed, failed, ignored] and the failed names. A part that died has failed."""
    end = re.findall(r"^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", text, re.M)
    counts = [int(n) for n in end[-1]] if end else [0, 0, 0]
    failed = re.findall(r"^    (\S+)$", text[text.rfind("\nfailures:"):], re.M) if counts[1] else []
    if sum(counts) != len(names) or len(failed) != counts[1]:
        failed.append(f"a part ended early, somewhere in: {' '.join(names)}")
    return counts, failed


def free_ram():
    status = (ctypes.c_ulonglong * 8)(64)  # MEMORYSTATUSEX: length and load, total, available, ...
    ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status))
    return status[2]


def only_test_run():
    """One test run at a time beside one build. Windows frees the lock if this process dies."""
    lock = open(pathlib.Path(os.environ.get("CARGO_HOME") or pathlib.Path.home()) / "anton-tests.lock", "a+")
    waiting = False
    while True:
        try:
            lock.seek(0)
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            return lock
        except OSError:
            if not waiting:
                print("waiting for another test run", flush=True)
            waiting = True
            time.sleep(2)


def main():
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    args.add_argument("log", type=pathlib.Path)
    args.add_argument("filters", nargs="*")
    args.add_argument("--jobs", type=int, default=8)
    args = args.parse_args()
    raw = args.log.read_bytes()
    log = raw.decode("utf-16" if raw[:2] == b"\xff\xfe" else "utf-8", "replace")
    exes, passed = programs(log), passed_in_build(log)
    lock = only_test_run()
    start = time.time()
    # A slow drive makes time limits run out, so the profiles go to TEMP and not beside the build.
    work = pathlib.Path(tempfile.mkdtemp(prefix="anton-tests-"))
    env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1", PYTHONUTF8="1", JARVIS_STORAGE_ROOT=str(work / "storage"),
               JARVIS_STORAGE_FOLDERS="Archives,Builds,Cache,Models,Artifacts,Temp,Logs,Backups")
    env.setdefault("JARVIS_SHOTS", str(work / "shots"))
    env["PATH"] = os.pathsep.join(p for p in env["PATH"].split(os.pathsep) if not (pathlib.Path(p) / "cargo.exe").exists())
    running, gate = [0], threading.Lock()

    def run(part):
        tag, package, exe, names = part
        while True:
            with gate:
                if not running[0] or free_ram() > KEEP_FREE:
                    running[0] += 1
                    break
            time.sleep(1)
        begun, code = time.time(), 0
        (work / tag).mkdir()
        try:
            with open(work / f"{tag}.log", "wb") as out:
                code = subprocess.run([exe, "--test-threads=1", "--exact", *names], cwd=ROOT / "crates" / package,
                                      env=dict(env, TEMP=str(work / tag), TMP=str(work / tag)), stdin=subprocess.DEVNULL,
                                      stdout=out, stderr=subprocess.STDOUT, timeout=600, creationflags=BELOW_NORMAL | NO_WINDOW).returncode
        except subprocess.TimeoutExpired:
            code = "time limit"  # Its log has no summary, so the part counts as failed.
        finally:
            with gate:
                running[0] -= 1
        text = (work / f"{tag}.log").read_text("utf-8", "replace")
        result = summary(text, names)
        # A program that Windows ended leaves no other word about it.
        if not sum(result[0]):
            text += f"\nended with {code if isinstance(code, str) else hex(code & 0xffffffff)}, {free_ram() >> 30} GB free"
        return tag, time.time() - begun, text, *result

    parts, total, before = [], 0, 0
    for package, exe in exes:
        listed = subprocess.run([exe, "--list"], env=env, capture_output=True, text=True, encoding="utf-8", check=True).stdout
        names = [n for n in re.findall(r"^(.+): test$", listed, re.M) if not args.filters or any(f in n for f in args.filters)]
        left = [n for n in names if n not in passed.get(exe, ())]
        total, before = total + len(names), before + len(names) - len(left)
        count = -(-len(left) // PART)
        parts += [(f"{exe.stem}-{i}", package, exe, left[i::count]) for i in range(count)]
    print(f"{total} tests, {before} passed under the guard, {len(parts)} parts for the rest", flush=True)
    sums, failures = [0, 0, 0], []
    with ThreadPoolExecutor(args.jobs) as pool:
        for tag, seconds, text, counts, failed in pool.map(run, parts):
            print(f"{tag:46}{seconds:5.0f} s  {counts[0]} passed, {counts[1]} failed, {counts[2]} ignored", flush=True)
            sums = [a + b for a, b in zip(sums, counts)]
            failures += failed
            if failed:
                print(text[max(text.find("\nfailures:"), 0):] if counts[1] else text[-3000:], flush=True)
    complete = total > 0 and before + sum(sums) == total
    print(f"{'FAILED' if failures or not complete else 'OK'}: {before + sums[0]} passed, {sums[1]} failed, "
          f"{sums[2]} ignored of {total} tests in {time.time() - start:.0f} s", *failures, sep="\n")
    if not failures:
        # Unlike rmtree, rd also takes the read-only files of a git folder.
        subprocess.run(["cmd", "/c", "rd", "/s", "/q", str(work)], stderr=subprocess.DEVNULL)
    lock.close()
    sys.exit(bool(failures) or not complete)


if __name__ == "__main__":
    main()
