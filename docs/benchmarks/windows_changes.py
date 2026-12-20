"""Measure when new Windows files become searchable or appear in an open folder."""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

from windows import ENGINE, app_report, compile_reader, engine, jffi, matching_engine, native, worker

BODY = b"Temporary file for a visibility test.\n"
NAMES = ("birchglow", "evergreen", "fieldstone", "harborwind")
INTERVAL = 0.250
TIMEOUT = 12


@contextmanager
def batch(folder, token):
    created = {}
    try:
        for i in range(1, 9):
            path = folder / f"{token}-{i:02}.txt"
            with path.open("xb") as file:
                created[path] = os.fstat(file.fileno()).st_ino
                file.write(BODY)
        yield list(created)
    finally:
        for path, inode in created.items():
            try:
                status = path.lstat()
                if status.st_ino == inode and status.st_size == len(BODY) and path.read_bytes() == BODY:
                    path.unlink()
            except FileNotFoundError:
                pass


@contextmanager
def sync_worker(db):
    # This database has just one synthetic root. Do not discover new drives.
    Path(str(db) + ".manual-index-drives").touch(exist_ok=False)
    with subprocess.Popen([ENGINE, "sync", db], stdin=subprocess.DEVNULL) as process:
        try:
            yield process
        finally:
            Path(str(db) + ".sync-paused").touch()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.terminate()
                process.wait(timeout=5)


def observe(reader, term, expected, start):
    """Include the polling delay and retrieval of all eight paths."""
    while time.monotonic() - start < TIMEOUT:
        check = time.monotonic()
        paths = reader(term)
        elapsed = time.monotonic() - start
        if paths == expected and elapsed <= TIMEOUT:
            return round(elapsed * 1000, 3)
        time.sleep(max(0, INTERVAL - (time.monotonic() - check)))
    return None


def measure(folder, readers, sync):
    # Prove both watchers are running on the new directory before timing.
    with batch(folder, "welcomecheck") as expected:
        deadline = time.monotonic() + 180
        while not all(reader("welcomecheck") == expected for reader in readers.values()):
            if time.monotonic() >= deadline or sync.poll() is not None:
                raise RuntimeError("Both search indexes must cover the temporary directory.")
            time.sleep(1)
    results = []
    with ThreadPoolExecutor(len(readers)) as pool:
        first = time.monotonic() + 4
        for i, term in enumerate(NAMES):
            time.sleep(max(0, first + 16 * i - time.monotonic()))
            if sync.poll() is not None or any(reader(term) for reader in readers.values()):
                raise RuntimeError("Check the temporary sync worker and the test folder.")
            with batch(folder, term) as expected:
                start = time.monotonic()
                jobs = {
                    name: pool.submit(observe, reader, term, expected, start)
                    for name, reader in readers.items()
                }
                row = {name: job.result() for name, job in jobs.items()}
                print(f"Batch {i + 1}  {row}", file=sys.stderr, flush=True)
                results.append(row)
                time.sleep(max(0, TIMEOUT - (time.monotonic() - start)))
        if sync.poll() is not None:
            raise RuntimeError("The temporary sync worker stopped during the run.")
    return {
        "files_per_batch": 8,
        "poll_ms": int(INTERVAL * 1000),
        "timeout_ms": TIMEOUT * 1000,
        "batches": results,
    }


def visibility(parent):
    with tempfile.TemporaryDirectory(prefix="jffi-watch-") as tmp:
        temp = Path(tmp)
        db = temp / "index.sqlite"
        reader = compile_reader(temp)
        folder = Path(tempfile.mkdtemp(prefix="JFFI-Changes-", dir=parent))
        try:
            scan = engine(db, "scan", folder)
            if scan["rootId"] != 1 or scan["skipped"] or scan["entries"]:
                raise RuntimeError("Expected an empty, readable folder.")
            with sync_worker(db) as sync, worker([ENGINE, "search-server", db]) as index:
                with worker([reader, "prefix", folder]) as system:
                    readers = {
                        "JFFI": lambda term: jffi(index, folder, term),
                        "Windows Search prefix": lambda term: native(system, term),
                    }
                    return measure(folder, readers, sync)
        finally:
            # Do not recursively remove a user-visible directory.
            folder.rmdir()


def refresh(folder, number, delay):
    """For an independent UI observer. Never direct or inspect a desktop app."""
    if any(folder.iterdir()):
        raise ValueError("Choose an empty test directory.")
    time.sleep(delay)
    with batch(folder, NAMES[number - 1]):
        closed = time.time_ns() // 1_000_000
        print(f"Batch {number} closed at {closed} ms", file=sys.stderr, flush=True)
        time.sleep(6)
    return {"batch": number, "closed_ms": closed}


def validate_live(report, mode="live"):
    """Reject partial, debug or failed runs before pooling observations."""
    if (
        "error" in report
        or mode not in ("live", "sync")
        or report.get("mode") != mode
        or report.get("profile") != "release"
        or report.get("files_per_batch") != 8
        or report.get("columns") != ["added_ms", "removed_ms"]
    ):
        raise ValueError(report.get("error", f"Expected a complete --benchmark-{mode} release report."))
    rows = report.get("samples_ms")
    if not isinstance(rows, list) or len(rows) != 12 or not all(
        isinstance(row, list) and len(row) == 2
        and all(type(t) in (float, int) and 0 < t < 8000 for t in row)
        for row in rows
    ):
        raise ValueError("Expected 12 complete pairs of add and remove timings.")
    return [[round(t, 4) for t in row] for row in rows]


def live_run(app, mode="live"):
    return validate_live(app_report(app, f"--benchmark-{mode}"), mode)


def compare_live(apps, mode="live"):
    """Rotate the starting build so each occupies every position once."""
    for app in apps:
        if not app.is_file() or not matching_engine(app).is_file():
            raise ValueError(f"Keep {app.name} beside its matching {matching_engine(app).name}.")
    runs = []
    for first in range(len(apps)):
        for position in range(len(apps)):
            index = (first + position) % len(apps)
            print(f"Round {first + 1}, build {index + 1}", file=sys.stderr, flush=True)
            runs.append({"build": index + 1, "samples_ms": live_run(apps[index], mode)})
    return {"mode": mode, "files_per_batch": 8, "columns": ["added_ms", "removed_ms"], "runs": runs}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    sync = commands.add_parser("sync", help="Compare persistent readers in a new directory.")
    sync.add_argument("parent", type=Path, help="Local folder covered by Windows Search.")
    for name, mode in [("live", "live"), ("indexed", "sync")]:
        compare = commands.add_parser(name, help=f"Compare builds supporting --benchmark-{mode}.")
        compare.set_defaults(mode=mode)
        compare.add_argument("apps", type=Path, nargs="+", help="Each jffi.exe with its matching engine.")
    live = commands.add_parser("refresh", help="Create eight files for six seconds.")
    live.add_argument("folder", type=Path, help="Empty folder already open in the app.")
    live.add_argument("number", type=int, choices=range(1, 5))
    live.add_argument(
        "--at-ms", type=int, help="Unix timestamp in ms. Defaults to five seconds from now."
    )
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("Run these benchmarks on Windows.")
    if args.command == "sync":
        result = visibility(args.parent.resolve(strict=True))
    elif args.command in ("live", "indexed"):
        result = compare_live([app.resolve(strict=True) for app in args.apps], args.mode)
    else:
        delay = 5 if args.at_ms is None else args.at_ms / 1000 - time.time()
        if delay < 0:
            parser.error("The requested start time has passed.")
        result = refresh(args.folder.resolve(strict=True), args.number, delay)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
