"""Time unscoped filename searches after restarting the Windows index reader."""

import argparse
import json
import random
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path

import windows
import windows_filtered
import windows_fixture as fixture
from first_page import COMMON, PAGE, reference

TERMS = fixture.TERMS + COMMON


def lookup(reader, root, term):
    request = {"term": term, "page": {"offset": 0, "limit": PAGE}}
    rows = json.loads(windows.request(reader, json.dumps(request).encode()))
    if not isinstance(rows, list) or len(rows) > PAGE:
        raise RuntimeError("Unexpected search response.")
    ids = [row["id"] for row in rows]
    paths = sorted(root.joinpath(*(f["name"] for f in r["trail"]), r["name"]) for r in rows)
    return ids, paths


def benchmark(engine, db, root, folder, before=None):
    updated = windows.reader_snapshot(engine, db) if before else db
    expected = {term: fixture.expected(folder, term) for term in fixture.TERMS}
    ids = reference(db, COMMON)
    rng = random.Random(926)
    runs, previous = [], []
    for _ in range(2):
        samples, baseline = [], []
        with ExitStack() as stack:
            readers = [stack.enter_context(windows.worker([engine, "search-server", updated]))]
            if before:
                readers.append(stack.enter_context(windows.worker([before, "search-server", db])))
            for i in range(11):
                times = [{} for _ in readers]
                for term in rng.sample(TERMS, len(TERMS)):
                    first = None
                    for j in (range(len(readers)) if i % 2 else reversed(range(len(readers)))):
                        rows, times[j][term] = windows.measure(lambda t: lookup(readers[j], root, t), term)
                        found, paths = rows
                        if term in expected and paths != expected[term]:
                            raise RuntimeError("Fixture results differ. Check for other copies on this drive.")
                        if term in ids and found != ids[term]:
                            raise RuntimeError("Search order differs from the direct table scan.")
                        if first is not None and first != rows:
                            raise RuntimeError("Compared engines disagree on the order or paths.")
                        first = rows
                if i:
                    samples.append([times[0][t] for t in TERMS])
                    if before:
                        baseline.append([times[1][t] for t in TERMS])
        runs.append(samples)
        if before:
            previous.append(baseline)
    return {
        "columns": TERMS,
        "results_per_query": [len(v) for v in expected.values()] + [len(v) for v in ids.values()],
        "runs_ms": runs,
        **({"before_ms": previous} if before else {}),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="Local drive containing the system temporary directory.")
    parser.add_argument("--before", type=Path, help="Compare a previous release against the same snapshot.")
    parser.add_argument("--filtered", action="store_true", help="Compare extension queries, including later pages.")
    args = parser.parse_args()
    if args.filtered and not args.before:
        parser.error("--filtered needs a --before engine for the comparison.")
    if sys.platform != "win32":
        parser.error("This benchmark requires Windows.")
    engine = windows.ENGINE
    drives = json.loads(subprocess.check_output([engine, "drives"], timeout=30))
    drive = next((d for d in drives if Path(d["path"]) == args.root), None)
    if drive is None:
        parser.error("Choose a drive root listed by the engine.")
    with tempfile.TemporaryDirectory(prefix="jffi-measure-") as directory:
        temp = Path(directory).resolve()
        if args.root not in temp.parents:
            parser.error("The temporary directory must be on the selected drive.")
        db, folder = temp / "data/index.sqlite", temp / "testfiles"
        db.parent.mkdir()
        fixture.create(folder)
        scan, _ = windows.timed_scan(db, [
            args.before or engine, "scan-drive", db, drive["path"], drive["identity"] or "", "--progress",
        ])
        report = {"scan_build": "before" if args.before else "current", "scan": scan}
        if args.filtered:
            report["filtered"] = windows_filtered.compare(args.before, engine, db)
        else:
            report["search"] = benchmark(engine, db, args.root, folder, args.before)
        print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
