"""Measure displayed frames during the three release scrolling workloads on Windows."""

import argparse
import csv
import json
import math
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path

from windows import matching_engine, report_env

APP = Path(__file__).resolve().parents[2] / "gpui/target/release/jffi.exe"
MODES = ("wheel", "indexed", "search")
WARMUP = 1.5
SECONDS = 6


def displayed(rows, pid, executable=APP.name):
    """Count only displayed presents, by display time, in a fixed steady interval."""
    timestamps = []
    dropped = 0
    chain = None
    first = last = None
    for row in rows:
        if int(row["ProcessID"]) != pid or row["Application"].lower() != executable.lower():
            raise ValueError("Unexpected process in the PresentMon trace.")
        if chain is None:
            chain = row["SwapChainAddress"]
        if row["SwapChainAddress"] != chain or row["Runtime"] != "DXGI":
            raise ValueError("Expected one DXGI swap chain.")
        submitted = float(row["TimeInSeconds"])
        if not math.isfinite(submitted) or (last is not None and submitted < last):
            raise ValueError("Invalid presentation timestamp.")
        if first is None:
            first = submitted
        last = submitted
        if row["Dropped"] == "1":
            dropped += 1
            continue
        delay = float(row["msUntilDisplayed"])
        if row["Dropped"] != "0" or not 0 < delay < math.inf:
            raise ValueError("Missing display tracking.")
        timestamp = submitted + delay / 1000
        if timestamps and timestamp <= timestamps[-1]:
            raise ValueError("Display timestamps must be strictly increasing.")
        timestamps.append(timestamp)
    if first is None or not 8.5 <= last - first <= 10 or len(timestamps) < 2:
        raise ValueError("Incomplete scroll capture.")
    start = first + WARMUP
    stop = start + SECONDS
    if timestamps[0] > start or timestamps[-1] < stop:
        raise ValueError("The display trace must span the full measurement.")
    counts = [0] * SECONDS
    for timestamp in timestamps:
        if start <= timestamp < stop:
            counts[int(timestamp - start)] += 1
    return {
        "displayed_per_second": counts,
        "trace_displayed": len(timestamps),
        "trace_dropped": dropped,
        "trace_seconds": round(last - first, 4),
    }


def scroll_counts(result, mode):
    """Keep enough information to check how far each timed scroll actually got."""
    fixture = result["fixture_rows"]
    peak = result["peak_resident_rows"]
    final = result["rows"]
    visible = result["max_visible_rows"]
    stalled = result["stalled_wheel_steps"]
    pages = result["page_ms"]
    if (
        mode not in MODES or result["profile"] != "release" or result["mode"] != mode
        or not 7900 <= result["duration_ms"] <= 8200
        or not 36000 <= result["distance_px"] < math.inf
        or not all(type(n) is int for n in (visible, final, peak, fixture, stalled, result["frames"]))
        or not 0 < visible <= peak <= fixture or not 0 < final <= peak
        or stalled < 0 or result["frames"] <= 0
        or not isinstance(pages, list) or not all(type(ms) in (float, int) and 0 <= ms < math.inf for ms in pages)
        or fixture != (10000 if mode == "wheel" else 3000)
        or (mode == "wheel" and (pages or final != fixture))
        or (mode != "wheel" and not pages)
    ):
        raise ValueError("Expected a complete release scrolling run.")
    return {
        "mode": mode,
        "viewport": result["viewport"],
        "fixture_rows": fixture,
        "distance_px": round(result["distance_px"], 2),
        "max_visible_rows": visible,
        "peak_resident_rows": peak,
        "final_resident_rows": final,
        "page_ms": [round(ms, 4) for ms in pages],
        "stalled_steps": stalled,
        "callbacks": result["frames"],
        "duration_ms": round(result["duration_ms"], 4),
    }


def run(app, tool, mode):
    with tempfile.TemporaryDirectory(prefix="jffi-frames-") as temp:
        report = Path(temp) / "report.json"
        trace = Path(temp) / "frames.csv"
        env = report_env(app, report)
        with subprocess.Popen([app, "--benchmark-" + mode], env=env, stdout=subprocess.DEVNULL) as client:
            args = [
                tool, "--process_id", str(client.pid), "--session_name", "jffi-" + uuid.uuid4().hex,
                "--v1_metrics", "--no_track_input", "--no_track_gpu", "--no_console_stats",
                "--output_file", trace, "--terminate_on_proc_exit", "--timed", "15", "--terminate_after_timed",
            ]
            try:
                monitor = subprocess.run(
                    args, capture_output=True, timeout=30, creationflags=subprocess.CREATE_NO_WINDOW,
                )
                if client.wait(timeout=15):
                    raise RuntimeError("The JFFI benchmark failed.")
            finally:
                if client.poll() is None:
                    client.terminate()
            errors = monitor.stderr.decode(errors="replace")
            if monitor.returncode or "lost" in errors.lower():
                raise RuntimeError(f"PresentMon failed or lost events. {errors}")
            counts = scroll_counts(json.loads(report.read_bytes()), mode)
            with trace.open(encoding="utf-8-sig", newline="") as stream:
                frames = displayed(csv.DictReader(stream), client.pid, app.name)
            return {**counts, **frames}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("presentmon", type=Path, help="PresentMon 2.6 x64 console executable")
    parser.add_argument("--app", type=Path, default=APP)
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("This benchmark requires Windows.")
    app, tool = args.app.resolve(strict=True), args.presentmon.resolve(strict=True)
    if app.name.lower() not in ("jffi.exe", "phlr.exe") or not matching_engine(app).is_file():
        parser.error("Keep each release executable beside the engine built with it.")
    runs = []
    for i in range(len(MODES)):
        for mode in MODES[i:] + MODES[:i]:
            print(f"Round {i + 1}, {mode}", file=sys.stderr, flush=True)
            result = run(app, tool, mode)
            print(f'{sum(result["displayed_per_second"]) / SECONDS:.1f} displayed FPS', file=sys.stderr)
            runs.append(result)
    print(json.dumps({"warmup_seconds": WARMUP, "sample_seconds": SECONDS, "runs": runs}, indent=2))


if __name__ == "__main__":
    main()
