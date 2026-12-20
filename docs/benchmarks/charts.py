"""Rebuild the README's self-contained SVGs from the published measurements."""

import argparse
import json
import math
from pathlib import Path
from statistics import median

from chart_common import (
    BLUE, GOLD, INK, MINT, MUTED, diamond, dot, improvements, interval, label, line,
    query_stats, search_chart, size_chart, svg, visibility_summary,
)
from overview import overview_charts
from comparison_chart import chart as comparison_chart
from windows_charts import windows_charts

HERE = Path(__file__).parent


def search(data, *, compact=False):
    rows = [sample for run in data["runs"] for sample in run]
    readers = [
        (name, query_stats(row[data["columns"].index(key)] for row in rows))
        for key, name in (("JFFI", "JFFI"), ("mdfind", "Spotlight"))
    ]
    return search_chart("macOS", len(rows), readers, digits=1, compact=compact)


def visibility(data):
    batches = data["batches"]
    high = max(max(row["JFFI"], row["mdfind"], row["Raycast"][1]) for row in batches)
    limit = math.ceil(high / 1000)

    def x(ms):
        return 119 + 464 * ms / (1000 * limit)

    parts = [
        label(
            836, 39, f"{data['files_per_batch']} files per batch  ·  Seconds", 16, MUTED, 500, "end"
        ),
        dot(35, 76),
        label(51, 82, "JFFI", 16, MINT, 600),
        diamond(135, 76),
        label(152, 82, "Spotlight", 16, BLUE, 600),
        interval(260, 288, 76),
        label(299, 82, "Raycast observation window", 16, GOLD, 600),
        label(836, 82, "Raycast range", 15, MUTED, 500, "end"),
        line(28, 99, 836, 99),
    ]
    bottom = 102 + len(batches) * 51
    for tick in range(limit + 1):
        tx = round(x(tick * 1000), 2)
        parts.extend(
            [
                line(tx, 110, tx, bottom),
                label(tx, bottom + 23, f"{tick}s", 15, MUTED, 450, "middle"),
            ]
        )
    desc = []
    for i, row in enumerate(batches):
        y = 129 + i * 51
        left, right = row["Raycast"]
        parts.extend(
            [
                label(28, y + 6, f"Batch {i + 1}", 16, INK, 550),
                dot(x(row["JFFI"]), y - 6),
                diamond(x(row["mdfind"]), y - 6),
                interval(x(left), x(right), y + 9),
                label(
                    836, y + 6, f"{left / 1000:.3f} – {right / 1000:.3f} s", 17, GOLD, 550, "end"
                ),
            ]
        )
        desc.append(
            f"Batch {i + 1} took JFFI {row['JFFI']} ms, Spotlight {row['mdfind']} ms, "
            f"Raycast between {left} and {right} ms."
        )
    summary, note = visibility_summary(batches, "Spotlight", "mdfind", data["poll_period_ms"], bottom + 80)
    desc.append(note)
    return svg("When new files become searchable", " ".join(desc), bottom + 107, parts + summary)


def sizes(data):
    rows = [
        (folder, median(pair["JFFI"]) / 1000, median(pair["direct"]) / 1000)
        for folder, pair in data.items()
    ]
    return size_chart(rows, "macOS")


def indexing(data):
    entries, seconds = data["items"], data["seconds"]
    ceiling = math.ceil(entries / 1e6)
    points = [
        (80 + 498 * t / seconds, 245 - 161 * n / (ceiling * 1e6))
        for t, n in data["progress_seconds_items"]
    ]
    coords = " ".join(f"{x:.2f},{y:.2f}" for x, y in points)
    parts = [
        label(836, 39, "Macintosh HD  ·  First scan", 16, MUTED, 500, "end"),
        (
            '<defs><linearGradient id="area" x2="0" y2="1">'
            f'<stop stop-color="{MINT}" stop-opacity=".26"/>'
            f'<stop offset="1" stop-color="{MINT}" stop-opacity=".02"/></linearGradient></defs>'
        ),
    ]
    for tick in range(ceiling + 1):
        y = round(245 - 161 * tick / ceiling, 2)
        parts.extend(
            [
                line(80, y, 578, y),
                label(64, y + 5, f"{tick}M" if tick else "0", 15, MUTED, 450, "end"),
            ]
        )
    for minute in range(math.ceil(seconds / 60)):
        x = round(80 + 498 * minute * 60 / seconds, 2)
        parts.append(label(x, 271, f"{minute}:00", 15, MUTED, 450, "middle"))
    duration = f"{round(seconds) // 60}:{round(seconds) % 60:02}"
    parts.extend(
        [
            label(578, 271, duration, 15, MINT, 600, "middle"),
            f'<polygon points="{coords} 578,245" fill="url(#area)"/>',
            f'<polyline points="{coords}" fill="none" stroke="{MINT}" stroke-width="3" stroke-linejoin="round"/>',
            dot(*points[-1]),
            line(622, 76, 622, 267),
        ]
    )
    stats = [
        (f"{entries:,}", "entries indexed"),
        (f"{entries / seconds:,.0f}", "entries per second"),
        (f"{data['db_bytes'] / 2**20:.0f} MiB", "index database"),
    ]
    for i, (value, caption) in enumerate(stats):
        y = 100 + 67 * i
        parts.extend(
            [
                label(653, y, value, 24, MINT if i == 0 else INK, 650),
                label(653, y + 23, caption, 16, MUTED),
            ]
        )
    desc = f"{entries:,} entries in {seconds} seconds. The scanner skipped {data['skips']} items."
    return svg("Indexing progress", desc, 300, parts)


def comparison(data):
    rows = [
        ("First scan of SDKs", "scan_ms"),
        ("Reindex unchanged SDKs", "reindex_ms"),
        ("Sort drive by folder size", "size_order_ms"),
        ("Home · “a” after 5,000 hits", "deep_ms"),
        ("Images · first page", "images_ms"),
        ("Home · “README”", "readme_ms"),
    ]
    samples = {s["build"]: s for s in data["samples"]}
    return improvements("macOS", [
        (title, median(samples["before"][key]), median(samples["after"][key]), "ms", 1)
        for title, key in rows
    ])


def macos_charts(data, current):
    return [
        ("search", search(current["search_ms"])),
        ("search-compact", search(current["search_ms"], compact=True)),
        ("visibility", visibility(data["visibility_ms"])),
        ("sizes", sizes(current["sizes_us"])),
        ("indexing", indexing(data["initial_scan"])),
        ("comparison", comparison(data["comparison"])),
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Fail if any chart is outdated.")
    args = parser.parse_args()
    data = json.loads((HERE / "results.json").read_text(encoding="utf-8"))
    current = json.loads((HERE / "macos-apfs.json").read_text(encoding="utf-8"))
    windows = json.loads((HERE / "windows.json").read_text(encoding="utf-8"))
    release = json.loads((HERE / "windows-release.json").read_text(encoding="utf-8"))
    overview = overview_charts(data, release, current)
    measurements = json.loads((HERE / "windows-navigation.json").read_text(encoding="utf-8"))
    overview += [
        ("windows-navigation", comparison_chart(measurements)),
        ("windows-navigation-compact", comparison_chart(measurements, compact=True)),
    ]
    for name, chart in overview + macos_charts(data, current) + windows_charts(windows):
        target = HERE / f"{name}.svg"
        if args.check:
            if not target.is_file() or target.read_text(encoding="utf-8") != chart:
                raise SystemExit(f"Regenerate {target.name} with charts.py")
        else:
            target.write_text(chart, encoding="utf-8")


if __name__ == "__main__":
    main()
