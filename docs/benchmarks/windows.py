"""Reproduce the Windows measurements with the release engine and disposable data."""

import argparse
import json
import os
import random
import re
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack, closing, contextmanager
from pathlib import Path

import windows_fixture as fixture

HERE = Path(__file__).resolve().parent
ENGINE = HERE.parents[1] / "gpui/target/release/jffi-engine.exe"
COUNTERS = ("prepare_ms", "writer_wait_ms", "readers", "batches", "search_insert_ms", "commit_ms",
            "cache_pages_written")


def scan_stats(line):
    allowed = {"scanner", "pipeline", "mft_entries", "directory_entries", *COUNTERS}
    return {
        key: value
        for key, value in re.findall(r"\b([a-z_]+)=([a-z0-9]+)\b", line.decode("ascii", "ignore"))
        if key in allowed
    }


def process_counters(proc):
    """Read the finished engine's own I/O totals while Popen still holds its handle."""
    import ctypes as ct
    from ctypes import wintypes

    class Memory(ct.Structure):
        _fields_ = [
            ("size", wintypes.DWORD), ("faults", wintypes.DWORD),
            ("peak", ct.c_size_t), ("working_set", ct.c_size_t),
            ("quota_and_pagefile", ct.c_size_t * 6),
        ]

    class Counters(ct.Structure):
        _fields_ = [(name, ct.c_uint64) for name in (
            "reads", "writes", "other", "read_bytes", "write_bytes", "other_bytes"
        )]

    api = ct.WinDLL("kernel32", use_last_error=True)
    # Use CPython's existing process handle. Opening a PID after exit can
    # fail or refer to a different process. Popen owns and closes the handle.
    handle = wintypes.HANDLE(int(proc._handle))
    io, memory = Counters(), Memory()
    memory.size = ct.sizeof(memory)
    if not api.GetProcessIoCounters(handle, ct.byref(io)):
        raise ct.WinError(ct.get_last_error())
    if not api.K32GetProcessMemoryInfo(handle, ct.byref(memory), memory.size):
        raise ct.WinError(ct.get_last_error())
    return {"write_bytes": io.write_bytes, "write_calls": io.writes, "peak_working_set": memory.peak}


def timed_scan(db, cmd):
    """Time one engine invocation and verify the resulting snapshot outside the timer."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("JFFI_")}
    env["JFFI_SCAN_STATS"] = "1"
    samples, stats = [[0, 0]], {}
    first_batch_ms = None
    started = time.perf_counter()
    with subprocess.Popen(cmd, stderr=subprocess.PIPE, stdout=subprocess.PIPE, env=env) as proc:
        for line in proc.stderr:
            elapsed = time.perf_counter() - started
            if line.startswith(b"{"):
                row = json.loads(line)
                # The engine forces a progress message immediately after
                # publishing the first 128 searchable rows. A reindex only
                # commits at the end, even if it reports the same count.
                if (first_batch_ms is None and cmd[1] in ("scan", "scan-drive")
                        and row["entries"] == 128 and not row.get("finishing")):
                    first_batch_ms = round(elapsed * 1000, 3)
                elapsed = round(elapsed, 3)
                if elapsed >= samples[-1][0] + 2:
                    samples.append([elapsed, row["entries"]])
                    message = f'{cmd[1]}   {elapsed:.1f} s   {row["entries"]:,} entries'
                    print(message, file=sys.stderr, flush=True)
            else:
                stats.update(scan_stats(line))
        if proc.wait() != 0:
            raise RuntimeError(f"{cmd[1]} failed (exit {proc.returncode}).")
        seconds = round(time.perf_counter() - started, 3)
        process = process_counters(proc)
        summary = json.load(proc.stdout)
    entries = summary["entries"]
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as connection:
        count = connection.execute(
            "SELECT count(*) FROM entries WHERE root_id = ?", (summary["rootId"],)
        ).fetchone()[0]
        if count != entries:
            raise RuntimeError(f"Scan reported {entries} entries but committed {count}")
    samples.append([seconds, entries])
    result = {
        "items": entries,
        "seconds": seconds,
        "skips": summary["skipped"],
        "db_bytes": db.stat().st_size,
        **process,
        "scanner": stats["scanner"],
        "pipeline": stats["pipeline"] == "true",
        "mft_entries": int(stats["mft_entries"]),
        "directory_entries": int(stats["directory_entries"]),
        "progress_seconds_items": samples,
    }
    for key in COUNTERS:
        if key in stats:
            result[key] = int(stats[key])
    if first_batch_ms is not None:
        result["first_batch_ms"] = first_batch_ms
    return result, summary["rootId"]


def reader_snapshot(engine, db):
    """Keep the original fixture openable by the earlier release.

    Both paths live inside the caller's disposable benchmark directory.
    Compare the same file when possible, and migrate a backup otherwise.
    """
    updated = db.with_name("reader.sqlite")
    if updated.exists() or updated == db:
        raise FileExistsError("Use a fresh benchmark directory.")

    def initialize():
        subprocess.run([engine, "init", updated], check=True, stdout=subprocess.DEVNULL, timeout=300)

    def version(connection):
        return connection.execute("PRAGMA user_version").fetchone()[0]

    initialize()
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as source, \
            closing(sqlite3.connect(updated)) as target:
        old, new = version(source), version(target)
        if new < old:
            raise ValueError("The baseline engine needs to build the older schema.")
        if new == old:
            return db
        source.backup(target)
    initialize()
    with closing(sqlite3.connect(updated)) as connection:
        if version(connection) != new:
            raise RuntimeError("The snapshot upgrade did not finish.")
    return updated


def drive_scan(path, search_in=None, reindex=False, *, whole_drive=False):
    """Match the setup command. Keep file names, volume IDs and trace logs out of the report."""
    drives = json.loads(subprocess.check_output([ENGINE, "drives"], timeout=30))
    drive = next((d for d in drives if Path(d["path"]) == path), None)
    if drive is None:
        raise ValueError("Choose a drive root listed by the engine.")
    if search_in and path not in search_in.parents:
        raise ValueError("The benchmark fixture must be on the selected drive.")
    if whole_drive:
        if not search_in:
            raise ValueError("Whole-drive queries need a generated fixture on this drive.")
        check_fixture(search_in)
    with tempfile.TemporaryDirectory(prefix="jffi-drive-") as temp:
        db = Path(temp) / "index.sqlite"
        cmd = [ENGINE, "scan-drive", db, drive["path"], drive["identity"] or "", "--progress"]
        result, root_id = timed_scan(db, cmd)
        if reindex:
            refreshed, repeated_id = timed_scan(db, [ENGINE, "reindex", db, str(root_id), "--progress"])
            if repeated_id != root_id:
                raise RuntimeError("Reindex returned a different root.")
            result["reindex"] = refreshed
        if whole_drive:
            from windows_drive import benchmark
            result["drive"] = benchmark(ENGINE, db, path, search_in)
        elif search_in:
            result["search"] = search(search_in, (path, db))
        return result


def engine(db, command, *args):
    return json.loads(subprocess.check_output([ENGINE, command, db, *args], timeout=120))


def compile_reader(temp):
    compiler = Path(os.environ["SystemRoot"]) / "Microsoft.NET/Framework64/v4.0.30319/csc.exe"
    reader = temp / "WindowsReader.exe"
    subprocess.run(
        [compiler, "/nologo", "/optimize+", f"/out:{reader}", HERE / "WindowsReader.cs"],
        stdout=sys.stderr,
        check=True,
        timeout=30,
    )
    return reader


@contextmanager
def worker(args):
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
        try:
            yield process
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.terminate()
                process.wait(timeout=5)


def request(process, line):
    process.stdin.write(line + b"\n")
    process.stdin.flush()
    reply = process.stdout.readline()
    if not reply.endswith(b"\n"):
        raise RuntimeError("The benchmark reader stopped.")
    return reply.rstrip(b"\r\n")


def jffi(process, folder, term, parent=None):
    payload = {"term": term, "scopeRoot": 1, "page": {"limit": 101, "offset": 0}}
    if parent is not None:
        payload["scopeParent"] = parent
    rows = json.loads(request(process, json.dumps(payload).encode()))
    if not isinstance(rows, list) or len(rows) > 100:
        raise RuntimeError("Unexpected search response or too many results.")
    return sorted(folder.joinpath(*(f["name"] for f in r["trail"]), r["name"]) for r in rows)


def native(process, term):
    response = request(process, term.encode("ascii"))
    return sorted(Path(p) for p in response.decode("utf-8").split("\0") if p)


@contextmanager
def readers(folder, temp, db, drive=None):
    with ExitStack() as stack:
        tool = compile_reader(temp)
        index = stack.enter_context(worker([ENGINE, "search-server", db]))
        system = stack.enter_context(worker([tool, "index", folder]))
        prefix = stack.enter_context(worker([tool, "prefix", folder]))
        walk = stack.enter_context(worker([tool, "walk", folder]))
        queries = {
            "JFFI": lambda term: jffi(index, folder, term),
            "Windows Search": lambda term: native(system, term),
            "Windows Search prefix": lambda term: native(prefix, term),
            "Directory.EnumerateFiles": lambda term: native(walk, term),
        }
        if drive:
            root, whole = drive
            match = engine(whole, "lookup-folder", folder)
            if not match or match.get("rootId") != 1 or not match.get("trail"):
                raise RuntimeError("The drive scan did not include the test folder.")
            parent = match["trail"][-1]["id"]
            full = stack.enter_context(worker([ENGINE, "search-server", whole]))
            queries["JFFI drive"] = lambda term: jffi(full, root, term, parent)
        yield queries


def measure(reader, term):
    start = time.perf_counter_ns()
    rows = reader(term)
    return rows, round((time.perf_counter_ns() - start) / 1e6, 4)


def check_fixture(folder):
    wanted = dict(fixture.files())
    directories = {d for p in wanted for d in p.parents if d != Path(".")}
    count = len(wanted) + len(directories)
    invalid = "The folder must match the generated Windows benchmark fixture."
    # Check every component before descending. An extra empty directory, hidden
    # attribute change or same-length replacement also changes the workload.
    pending = [folder]
    while pending:
        for path in pending.pop().iterdir():
            relative = path.relative_to(folder)
            info = path.lstat()
            attributes = getattr(info, "st_file_attributes", 0)
            if attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
                raise ValueError("The generated fixture cannot contain reparse points.")
            if sys.platform == "win32" and bool(attributes & stat.FILE_ATTRIBUTE_HIDDEN) != (
                relative == Path("Coverage/Hidden")
            ):
                raise ValueError(invalid)
            if relative in directories and stat.S_ISDIR(info.st_mode):
                directories.remove(relative)
                pending.append(path)
            elif relative in wanted and stat.S_ISREG(info.st_mode):
                body = wanted.pop(relative)
                if info.st_size != len(body) or path.read_bytes() != body:
                    raise ValueError(invalid)
            else:
                raise ValueError(invalid)
    if wanted or directories:
        raise ValueError(invalid)
    return count


def matching_engine(app):
    """Historical builds still load the sidecar named at their original revision."""
    return app.with_name("phlr-engine.exe" if app.name.lower() == "phlr.exe" else ENGINE.name)


def report_env(app, report):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("JFFI_", "PHLR_"))}
    env.update(TEMP=str(report.parent), TMP=str(report.parent))
    prefix = "PHLR" if app.name.lower() == "phlr.exe" else "JFFI"
    env[prefix + "_BENCHMARK_REPORT"] = str(report)
    return env


def app_report(app, *args):
    """Run a window benchmark with an isolated profile and a fresh output file."""
    with tempfile.TemporaryDirectory(prefix="jffi-window-") as temp:
        report = Path(temp) / "report.json"
        subprocess.run(
            [app, *args], stdout=subprocess.DEVNULL, env=report_env(app, report), timeout=90, check=True
        )
        return json.loads(report.read_text(encoding="utf-8"))


def input_samples(report, mode="input"):
    """Only publish complete foreground runs of the generated search workload."""
    rows = report.get("samples_ms")
    if (
        "error" in report
        or report.get("mode") != mode
        or report.get("profile") != "release"
        or report.get("results_per_edit") != fixture.GROUPS
        or report.get("columns") != list(fixture.TERMS)
        or not isinstance(rows, list)
        or len(rows) != 10
        or not all(
            isinstance(row, list)
            and len(row) == len(fixture.TERMS)
            and all(type(t) in (float, int) and 0 < t < 8000 for t in row)
            for row in rows
        )
    ):
        raise ValueError(report.get("error", f"Expected a complete --benchmark-{mode} release report."))
    return [[round(t, 4) for t in row] for row in rows]


def search_paint(folder, *, burst=False):
    entries = check_fixture(folder)
    app = ENGINE.with_name("jffi.exe")
    mode = "input-burst" if burst else "input"
    runs = []
    for i in range(3):
        print(f"Search window {i + 1} of 3. Keep it in the foreground.", file=sys.stderr, flush=True)
        runs.append(input_samples(app_report(app, f"--benchmark-{mode}", folder), mode))
    return {
        **({"mode": mode} if burst else {}),
        "indexed_entries": entries, "columns": list(fixture.TERMS),
        "results_per_edit": fixture.GROUPS, "runs_ms": runs,
    }


def search(folder, drive=None):
    entries = check_fixture(folder)
    terms = fixture.TERMS
    expected = {term: fixture.expected(folder, term) for term in (*terms, fixture.COVERAGE_TERM)}
    with tempfile.TemporaryDirectory(prefix="jffi-search-") as tmp:
        temp = Path(tmp)
        db = temp / "index.sqlite"
        scan = engine(db, "scan", folder)
        if scan["rootId"] != 1 or scan["skipped"] or scan["entries"] != entries:
            raise RuntimeError("The test folder did not index completely.")
        with readers(folder, temp, db, drive) as queries:
            # Wait for the operating system, then warm every reader once per term.
            deadline = time.monotonic() + 300
            while not all(
                queries[reader](term) == expected[term]
                for reader in ("Windows Search", "Windows Search prefix")
                for term in terms
            ):
                if time.monotonic() >= deadline:
                    raise RuntimeError("Windows Search did not cover this folder within five minutes.")
                time.sleep(2)
            rng = random.Random(926)
            samples = []
            for run in range(11):
                for term in rng.sample(terms, len(terms)):
                    row = {"term": term}
                    for name in rng.sample(list(queries), len(queries)):
                        paths, row[name] = measure(queries[name], term)
                        if paths != expected[term]:
                            raise RuntimeError(f"Different paths for {name}. Discard this run.")
                    if run:
                        samples.append(row)
            term = fixture.COVERAGE_TERM
            coverage = {}
            for name, reader in queries.items():
                found = reader(term)
                if len(set(found)) != len(found) or not set(found).issubset(expected[term]):
                    raise RuntimeError("Unexpected coverage results.")
                coverage[name] = [
                    sum(p.parent == folder / "Coverage" / sub for p in found)
                    for sub in fixture.LOCATIONS
                ]
            return {"indexed_entries": scan["entries"], "coverage": coverage, "samples_ms": samples}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    drive = commands.add_parser("drive", help="Scan one drive into a fresh temporary database.")
    drive.add_argument("root", type=Path)
    drive.add_argument("--reindex", action="store_true", help="Repeat the walk in the same disposable index.")
    queries = drive.add_mutually_exclusive_group()
    queries.add_argument("--search-in", type=Path, help="Search the fixture after the last drive scan.")
    queries.add_argument("--whole-drive", type=Path, metavar="FIXTURE",
                         help="Search the entire saved index and verify the generated paths in FIXTURE.")
    for test, help_text in [
        ("fixture", "Create a new folder containing 8,201 small test files."),
        ("search", "Compare matching filename queries in the generated folder."),
        ("input", "Measure search box edits through the first correct GPUI paint."),
        ("input-burst", "Measure the final search box edit while another search is pending."),
    ]:
        commands.add_parser(test, help=help_text).add_argument("folder", type=Path)
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("Run these benchmarks on Windows.")
    if args.command == "drive":
        target = args.search_in or args.whole_drive
        folder = target.resolve(strict=True) if target else None
        print(json.dumps(drive_scan(args.root, folder, args.reindex, whole_drive=bool(args.whole_drive)), indent=2))
    elif args.command == "fixture":
        fixture.create(args.folder.resolve())
    elif args.command == "search":
        print(json.dumps(search(args.folder.resolve(strict=True)), indent=2))
    elif args.command in ("input", "input-burst"):
        print(json.dumps(search_paint(args.folder.resolve(strict=True), burst=args.command == "input-burst"), indent=2))


if __name__ == "__main__":
    main()
