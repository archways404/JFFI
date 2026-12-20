"""Time two release engines against identical inputs. Report counts and timings without filenames."""

import argparse
import contextlib
import hashlib
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

if sys.platform == "win32":
    from windows import ENGINE
else:
    from macos import ENGINE


def readonly(path):
    return contextlib.closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True))


def fingerprint(database):
    # Concurrent readers can discover sibling trees in a different order.
    # Compare paths and metadata across fresh indexes, and also require
    # stable IDs across a reindex of the same database. No paths leave here.
    ids = hashlib.sha256()
    parents = {None: bytes(32)}
    records = []
    with readonly(database) as db:
        rows = db.execute(
            "SELECT id, root_id, parent_id, name, kind, size, modified_ms, extension, "
            "file_type, category FROM entries ORDER BY id"
        )
        for row in rows:
            ids.update(repr(row).encode())
            entry, root, parent, name, kind, *_ = row
            if parent not in parents:
                raise SystemExit("Missing parent in fresh index.")
            path = hashlib.sha256(parents[parent] + name).digest()
            if kind == "directory":
                parents[entry] = path
            records.append(hashlib.sha256(path + repr((root, *row[4:])).encode()).digest())
    canonical = hashlib.sha256()
    records.sort()
    for record in records:
        canonical.update(record)
    return len(records), canonical.digest(), ids.digest()


def windows_index(engine, mode, database, target):
    from windows import process_counters

    env = {k: v for k, v in os.environ.items() if not k.startswith(("JFFI_", "PHLR_"))}
    started = time.perf_counter_ns()
    with subprocess.Popen(
        [engine, mode, database, target, "--progress"],
        env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ) as proc:
        try:
            stdout, _ = proc.communicate(timeout=600)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.communicate()
            raise
        elapsed = (time.perf_counter_ns() - started) / 1e6
        if proc.returncode:
            raise SystemExit(f"{mode} failed (exit {proc.returncode}).")
        counters = process_counters(proc)
    return json.loads(stdout), elapsed, counters["peak_working_set"], counters["write_bytes"]


def macos_index(engine, mode, database, target):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("JFFI_", "PHLR_"))}
    start = time.perf_counter_ns()
    run = subprocess.run(
        ["/usr/bin/time", "-l", engine, mode, database, target, "--progress"],
        check=True, capture_output=True, timeout=600, env=env,
    )
    elapsed = (time.perf_counter_ns() - start) / 1e6
    peak = re.search(rb"(\d+)\s+maximum resident set size", run.stderr)
    return json.loads(run.stdout), elapsed, int(peak[1]), None


def index(engine, folder, samples):
    with tempfile.TemporaryDirectory() as tmp:
        database = Path(tmp) / "index.sqlite"
        target = folder
        previous = None
        if folder in database.resolve().parents:
            raise SystemExit("Choose a stable folder that does not contain the temporary database.")
        measure = windows_index if sys.platform == "win32" else macos_index
        for mode in ("scan", "reindex"):
            result, elapsed, peak, written = measure(engine, mode, database, target)
            if result["skipped"]:
                raise SystemExit("Some entries were skipped. Use a readable, stable test folder.")
            samples[mode + "_ms"].append(round(elapsed, 3))
            samples[mode + "_peak_mib"].append(round(peak / 2**20, 2))
            if written is not None:
                samples.setdefault(mode + "_write_bytes", []).append(written)
            target = str(result["rootId"])
            current = fingerprint(database)
            if current[0] != result["entries"]:
                raise SystemExit("Incorrect entry count. Discarding the comparison.")
            if previous is not None and current != previous:
                raise SystemExit("Contents changed on reindex. Discarding the comparison.")
            previous = current
        return previous[:2]


def query(worker, request):
    line = json.dumps(request).encode() + b"\n"
    start = time.perf_counter_ns()
    worker.stdin.write(line)
    worker.stdin.flush()
    response = worker.stdout.readline()
    elapsed = (time.perf_counter_ns() - start) / 1e6
    if not response or not isinstance(json.loads(response), list):
        raise SystemExit("A reader failed. Discarding the comparison.")
    return round(elapsed, 3), response


def readers(stack, engines, snapshot):
    return [
        stack.enter_context(subprocess.Popen(
            [engine, "search-server", snapshot], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        ))
        for engine in engines
    ]


def page_sequence(engines, snapshot, scope, rounds):
    # Each pair starts with fresh readers. Warm the first page, jump well
    # past the prefix probe, then request four *different* adjacent pages.
    limit = 101
    offsets = [100_000 + i * limit for i in range(5)]
    samples = {"offsets": offsets, "limit": limit, "before_ms": [], "after_ms": []}
    for i in range(rounds):
        with contextlib.ExitStack() as stack:
            workers = readers(stack, engines, snapshot)
            runs = [[], []]
            for offset in [0, *offsets]:
                request = {**scope, "term": "a", "page": {"limit": limit, "offset": offset}}
                replies = []
                for side in ((0, 1) if i % 2 == 0 else (1, 0)):
                    elapsed, response = query(workers[side], request)
                    replies.append(response)
                    if offset:
                        runs[side].append(elapsed)
                if replies[0] != replies[1] or len(json.loads(replies[0])) != limit:
                    raise SystemExit("Deep paging needs 100,505 matching rows in the home folder and identical pages.")
            samples["before_ms"].append(runs[0])
            samples["after_ms"].append(runs[1])
    return samples


def compare_reads(source, engines, rounds, results, page_rounds=0):
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
        snapshot = Path(tmp) / "index.sqlite"
        with readonly(source) as source_db, contextlib.closing(sqlite3.connect(snapshot)) as db:
            source_db.backup(db)
            results["snapshot_entries"] = db.execute("SELECT count(*) FROM entries").fetchone()[0]
        home = json.loads(subprocess.check_output([engines[0], "lookup-folder", snapshot, Path.home()]))
        if not home or not home.get("trail"):
            raise SystemExit("Supply an index with the home folder under the startup drive.")
        root = home["rootId"]
        scope = {"scopeRoot": root, "scopeParent": home["trail"][-1]["id"]}
        requests = {
            "images_ms": {"term": "", "page": {"limit": 101, "category": "images"}},
            "readme_ms": {**scope, "term": "README", "page": {"limit": 101}},
            "deep_ms": {**scope, "term": "a", "page": {"limit": 101, "offset": 5000}},
            "deep_18k_ms": {**scope, "term": "a", "page": {"limit": 101, "offset": 18000}},
            "size_order_ms": {
                "root": root, "page": {"limit": 101, "sort": {"column": "size", "direction": "desc"}},
            },
        }
        if page_rounds:
            results["sequence"] = page_sequence(engines, snapshot, scope, page_rounds)
        workers = readers(stack, engines, snapshot)
        results["rows"] = {}
        for i in range(-1, rounds):
            for j, (name, request) in enumerate(requests.items()):
                responses = []
                for side in ((0, 1) if (i + j) % 2 == 0 else (1, 0)):
                    elapsed, response = query(workers[side], request)
                    responses.append(response)
                    if i >= 0:
                        results["samples"][side].setdefault(name, []).append(elapsed)
                if responses[0] != responses[1]:
                    raise SystemExit(f"Results differ for {name}. Discarding the comparison.")
                results["rows"][name.removesuffix("_ms")] = len(json.loads(responses[0]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path, required=True, help="Original jffi-engine")
    parser.add_argument("--after", type=Path, default=ENGINE, help="Updated jffi-engine")
    parser.add_argument(
        "--folder", type=Path, required=sys.platform == "win32",
        default=Path("/Library/Developer/CommandLineTools/SDKs"),
    )
    parser.add_argument("--database", type=Path, help="Also test reads on a temporary backup of this index")
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--read-rounds", type=int, help="Paired reads per query, defaults to --rounds")
    parser.add_argument("--deep-pages", action="store_true",
                        help="Also test five pages after 100,000 home-folder matches for 'a', once per scan round")
    args = parser.parse_args()
    if args.rounds < 1 or (args.read_rounds is not None and args.read_rounds < 1):
        parser.error("Round counts must be positive")
    if (args.read_rounds is not None or args.deep_pages) and not args.database:
        parser.error("--read-rounds and --deep-pages require --database")
    engines = [args.before.resolve(strict=True), args.after.resolve(strict=True)]
    samples = [
        {"build": build, "scan_ms": [], "reindex_ms": [], "scan_peak_mib": [], "reindex_peak_mib": []}
        for build in ("before", "after")
    ]
    expected = None
    for i in range(args.rounds):
        for side in ((0, 1) if i % 2 == 0 else (1, 0)):
            current = index(engines[side], args.folder.resolve(strict=True), samples[side])
            if expected is not None and current != expected:
                raise SystemExit("Indexed entries differ. Discarding the comparison.")
            expected = current
    results = {"scan_entries": expected[0], "samples": samples}
    if args.database:
        compare_reads(args.database, engines, args.read_rounds or args.rounds, results,
                      args.rounds if args.deep_pages else 0)
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
