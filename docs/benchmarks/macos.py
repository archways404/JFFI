"""Measure macOS file search outside JFFI. See README.md for the protocol."""

import argparse
import concurrent.futures
import json
import math
import os
import random
import secrets
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

APP = Path(__file__).resolve().parents[2] / "gpui/target/release/JFFI.app"
ENGINE = APP / "Contents/MacOS/jffi-engine"
PROFILE = Path.home() / "JFFI"
if not any((PROFILE / name).is_file() for name in
           ("index.sqlite", "config.json", "gpui-layout.json", "gpui-session.json")):
    previous = Path.home() / "pHiLr"
    if (previous / "index.sqlite").is_file():
        PROFILE = previous
DB = PROFILE / "index.sqlite"
SCOPE = Path("/System/Applications")
TERMS = (
    "Activity Monitor.app",
    "Calculator.app",
    "Photo Booth.app",
    "TextEdit.app",
    "Terminal.app",
    "System Settings.app",
    "Calendar.app",
    "Preview.app",
)


def engine(action, *args):
    return json.loads(subprocess.check_output([ENGINE, action, DB, *args], timeout=30))


def paths(entries):
    return sorted(
        Path("/").joinpath(*(part["name"] for part in e["trail"]), e["name"]) for e in entries
    )


def native_paths(output):
    return sorted(Path(os.fsdecode(value)) for value in output.split(b"\0") if value)


def spotlight(term, scope):
    return ["/usr/bin/mdfind", "-onlyin", scope, "-0", f'kMDItemFSName == "*{term}*"cd']


def search(root):
    fd = shutil.which("fd")
    if not fd:
        raise SystemExit("Install fd to run the four-tool comparison.")
    folder = engine("lookup-folder", SCOPE)
    if folder.get("rootId") != root or not folder.get("trail"):
        raise SystemExit("The startup drive index must include /System/Applications.")
    parent = str(folder["trail"][-1]["id"])
    randomizer = random.Random(926)
    samples = []
    different = 0
    for iteration in range(6):
        for term in randomizer.sample(TERMS, len(TERMS)):
            commands = {
                "JFFI": [
                    ENGINE,
                    "search",
                    DB,
                    term,
                    "--limit",
                    "101",
                    "--scope-root",
                    str(root),
                    "--scope-parent",
                    parent,
                ],
                "mdfind": spotlight(term, SCOPE),
                "fd": [
                    fd,
                    "--color",
                    "never",
                    "--hidden",
                    "--no-ignore",
                    "--fixed-strings",
                    "--ignore-case",
                    "-0",
                    "--absolute-path",
                    term,
                    SCOPE,
                ],
                "find": ["/usr/bin/find", SCOPE, "-iname", f"*{term}*", "-print0"],
            }
            times, results = {}, {}
            for name in randomizer.sample(list(commands), len(commands)):
                start = time.perf_counter_ns()
                proc = subprocess.run(commands[name], capture_output=True, check=True, timeout=30)
                results[name] = (
                    paths(json.loads(proc.stdout)) if name == "JFFI" else native_paths(proc.stdout)
                )
                times[name] = round((time.perf_counter_ns() - start) / 1e6, 3)
            if iteration == 0:
                continue
            reference = results["find"]
            if (
                not reference
                or len(reference) > 100
                or any(v != reference for v in results.values())
            ):
                different += 1
                continue
            samples.append({"term": term, **times})
    if not samples:
        raise SystemExit("No complete matching result sets.")
    summary = {}
    for name in ("JFFI", "mdfind", "fd", "find"):
        values = sorted(item[name] for item in samples)
        summary[name] = [statistics.median(values), values[math.ceil(0.95 * len(values)) - 1]]
    return {"median_p95_ms": summary, "excluded": different, "samples_ms": samples}


def sizes(root):
    """Compare the app's one-shot folder-sizes call with a native recursive walk."""
    folders = [SCOPE / "Utilities", Path("/System/Library/Fonts"), Path("/System/Library/Sounds")]
    ids = {}
    for path in folders:
        target = engine("lookup-folder", path)
        if target.get("rootId") != root or not target.get("trail"):
            raise SystemExit(f"Index {path} before running this test.")
        ids[path] = target["trail"][-1]["id"]

    def indexed(path):
        key = ids[path]
        start = time.perf_counter_ns()
        total = engine("folder-sizes", str(root), json.dumps([key]))[str(key)]
        return total, (time.perf_counter_ns() - start) // 1000

    def direct(path):
        out = subprocess.check_output([walker, path], timeout=30)
        total, micros = map(int, out.split())
        return total, micros

    results = {path.name: {"JFFI": [], "direct": []} for path in folders}
    with tempfile.TemporaryDirectory() as tmp:
        walker = Path(tmp) / "walk"
        subprocess.run(
            ["rustc", "-O", Path(__file__).with_name("walk.rs"), "-o", walker], check=True
        )
        for iteration in range(9):
            for position, path in enumerate(folders):
                if (position + iteration) % 2:
                    native, app = direct(path), indexed(path)
                else:
                    app, native = indexed(path), direct(path)
                if app[0] != native[0]:
                    raise SystemExit(f"File sizes differ for {path}. Check the index and retry.")
                if iteration:
                    results[path.name]["JFFI"].append(app[1])
                    results[path.name]["direct"].append(native[1])
    return {"sizes_us": results}


def coverage(root):
    token = "cedar" + secrets.token_hex(3)
    with tempfile.TemporaryDirectory(prefix="Search Sample ", dir=PROFILE) as folder:
        base = Path(folder)
        (base / ".gitignore").write_text("Exports/\n")
        groups = {
            "direct": "",
            "nested": "Projects/Spring",
            "hidden": ".Drafts",
            "ignored": "Exports",
        }
        targets = {}
        for group, subdir in groups.items():
            dest = base / subdir
            dest.mkdir(exist_ok=True, parents=True)
            for number in (1, 2):
                path = dest / f"{token}-{group}-{number}.txt"
                path.write_text("Search comparison sample.\n")
                targets[path] = group
        print(f"Search Finder and Raycast for {token} and count each pair.", file=sys.stderr)
        print(
            "Allow time for indexing. Press Return to measure and remove the test files.",
            file=sys.stderr,
        )
        input()
        readers = {
            "JFFI": paths(engine("search", token, "--scope-root", str(root), "--limit", "101")),
            "mdfind": native_paths(subprocess.check_output(spotlight(token, base))),
            "find": native_paths(
                subprocess.check_output(["/usr/bin/find", base, "-iname", f"*{token}*", "-print0"])
            ),
        }
        if shutil.which("fd"):
            readers["fd"] = native_paths(
                subprocess.check_output(["fd", "-0", "-i", "--absolute-path", token, base])
            )
        return {
            key: {
                g: sum(p in matches for p, label in targets.items() if label == g) for g in groups
            }
            for key, matches in readers.items()
        }


def observe(reader, expected, start):
    """Report the first complete result. A timeout is not a fast result."""
    while time.monotonic() - start < 12:
        last = time.monotonic()
        result = reader()
        elapsed = time.monotonic() - start
        if expected.issubset(result) and elapsed <= 12:
            return round(elapsed * 1000)
        time.sleep(max(0, 0.25 - (time.monotonic() - last)))
    return None


def sync(root):
    # The app's watcher must already be running. Do not start it or change preferences.
    token = "fresh" + secrets.token_hex(5)
    results = []
    with subprocess.Popen(
        [ENGINE, "search-server", DB], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as pipe:

        def jffi():
            query = {"scopeRoot": root, "term": token, "page": {"limit": 100}}
            pipe.stdin.write(json.dumps(query).encode() + b"\n")
            pipe.stdin.flush()
            return paths(json.loads(pipe.stdout.readline()))

        def native():
            return native_paths(subprocess.check_output(spotlight(token, PROFILE), timeout=12))

        try:
            if jffi() or native():
                raise SystemExit("Test prefix already exists. Try again.")
            print(f"Optional Raycast Search Files query: {token}", file=sys.stderr)
            print("Four batches start in 15 seconds, 16 seconds apart.", file=sys.stderr)
            epoch = time.monotonic() + 15
            with concurrent.futures.ThreadPoolExecutor(2) as pool:
                for batch in range(4):
                    time.sleep(max(0, epoch + 16 * batch - time.monotonic()))
                    created = {}
                    try:
                        for i in range(1, 9):
                            path = PROFILE / f"{token}-{batch + 1}-{i:02d}.txt"
                            with path.open("x") as f:
                                created[path] = os.fstat(f.fileno()).st_ino
                                f.write("Temporary file search benchmark.\n")
                        start = time.monotonic()
                        print(
                            f"Batch {batch + 1} closed at {time.time_ns() // 1_000_000} ms",
                            file=sys.stderr,
                        )
                        work = {
                            name: pool.submit(observe, reader, set(created), start)
                            for name, reader in (("JFFI", jffi), ("mdfind", native))
                        }
                        results.append({name: task.result() for name, task in work.items()})
                        time.sleep(max(0, 12 - (time.monotonic() - start)))
                    finally:
                        for path, inode in created.items():
                            if (
                                path.exists()
                                and path.lstat().st_ino == inode
                                and path.read_bytes() == b"Temporary file search benchmark.\n"
                            ):
                                path.unlink()
        finally:
            pipe.stdin.close()
    return {"first_complete_ms": results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    tests = {"search": search, "sync": sync, "coverage": coverage, "sizes": sizes}
    parser.add_argument("test", choices=tests)
    args = parser.parse_args()
    if sys.platform != "darwin" or not ENGINE.is_file() or not DB.is_file():
        raise SystemExit("Build JFFI and index the startup drive on macOS first.")
    root = next(
        (
            r["rootId"]
            for r in engine("roots")
            if r["path"] == "/" and not r["offline"] and not r["indexing"]
        ),
        None,
    )
    if root is None or Path(str(DB) + ".sync-checking").exists():
        raise SystemExit("Wait for the startup drive to finish indexing.")
    if args.test in ("sync", "coverage") and Path(str(DB) + ".sync-paused").exists():
        raise SystemExit("Resume JFFI sync before measuring new files.")
    result = tests[args.test](root)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
