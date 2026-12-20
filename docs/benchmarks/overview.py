"""Generate the README charts from the published measurement files."""

from dataclasses import dataclass, replace
from math import ceil, isfinite
from statistics import median

from chart_common import BLUE, INK, MINT, MUTED, label, line, query_stats, svg
import daily_chart
import first_page
from windows_charts import search_summary


@dataclass(frozen=True)
class Column:
    name: str
    value: float
    display: str
    color: str = BLUE


@dataclass(frozen=True)
class Panel:
    key: str
    title: str
    note: str
    columns: list[Column]
    groups: tuple[str, ...] = ()
    ceiling: float = 0

    def description(self):
        names = []
        for i, column in enumerate(self.columns):
            group = self.groups[i // 2] + ", " if self.groups else ""
            name = " ".join(column.name.splitlines())
            names.append(f"{group}{name} {column.display}")
        return f"{self.title}. {self.note}. " + ", ".join(names) + "."

    def render(self, x, top, width):
        # Use raw values with one linear scale per panel. Labels round independently.
        limit = self.ceiling or max(c.value for c in self.columns)
        baseline = top + 176
        parts = [
            f'<g id="{self.key}">',
            label(x, top, self.title, 19, INK, 650),
            label(x, top + 24, self.note, 16, MUTED),
        ]
        for y in (baseline - 70, baseline - 35, baseline):
            parts.append(line(x, y, x + width, y))
        size = len(self.columns)
        step = width / size
        bar_width = round(step * 0.53)
        for i, column in enumerate(self.columns):
            if not 0 <= column.value <= limit or not limit:
                raise ValueError(f"{self.key} is outside its scale")
            center = x + (i + 0.5) * step
            if self.groups:
                center += 6 if i % 2 == 0 else -6
            center = round(center)
            height = 105 * column.value / limit
            color = MINT if column.color == MINT else INK
            parts.extend([
                f'<rect x="{center - bar_width / 2:g}" y="{baseline - height:.6f}" '
                f'width="{bar_width}" height="{height:.6f}" rx="3" fill="{column.color}"/>',
                label(center, round(baseline - height) - 10, column.display,
                      16 if size > 3 else 18, color, 650, "middle"),
            ])
            if self.groups:
                if i % 2 == 0:
                    center = round(x + (i + 1) * step)
                    parts.append(label(center, baseline + 26, self.groups[i // 2], 17, INK, 550, "middle"))
            else:
                for j, text in enumerate(column.name.splitlines()):
                    parts.append(label(center, baseline + 25 + j * 19, text,
                                       16 if size > 3 or j else 17,
                                       MUTED if j else color, 450 if j else 550, "middle"))
        return parts + ["</g>"]


def chart(title, panels, *, compact, metrics=(), legend=()):
    """Stack the same measured series on phones. Keep each bar and label together."""
    margin, width, top = (18, 432, 54) if compact else (28, 864, 62)
    parts = []
    if legend:
        x = margin if compact else 519
        y = 64 if compact else 38
        top += 30 if compact else 0
        for i, (name, color) in enumerate(legend):
            left = x + 172 * i
            parts.extend([
                f'<rect x="{left}" y="{y - 12}" width="12" height="12" rx="3" fill="{color}"/>',
                label(left + 20, y, name, 16, INK, 500),
            ])
    desc = [p.description() for p in panels]
    columns = 1 if compact else 2
    for i in range(0, len(panels), columns):
        row = panels[i:i + columns]
        two_lines = any("\n" in c.name for p in row for c in p.columns)
        height = 279 if two_lines else 258
        parts.append(line(margin, top, width - margin, top))
        if not compact:
            parts.append(line(432, top + 22, 432, top + height - 22))
        for index, panel in enumerate(row):
            parts.extend(panel.render(margin + index * 432, top + 36, 396 if compact else 376))
        top += height
    if metrics:
        parts.append(line(margin, top, width - margin, top))
        for i, (value, name) in enumerate(metrics):
            x = round(margin + (width - 2 * margin) * (i + 0.5) / len(metrics))
            parts.extend([
                label(x, top + 37, value, 21 if compact else 24, MINT, 650, "middle"),
                label(x, top + 61, name, 15 if compact else 16, MUTED, 500, "middle"),
            ])
            desc.append(f"{name}, {value}.")
        top += 83
    return svg(title, " ".join(desc), top, parts, compact=compact)


def timed(series, digits):
    return [Column(name, t, f"{t:,.{digits}f} ms", MINT if name == "JFFI" else BLUE)
            for name, t in series]


def new_file_panel(runs):
    """Only compare complete readings at the same polling interval."""
    if len(runs) != 3 or any(
        r["files_per_batch"] != 8 or r["poll_ms"] != 250 or r["timeout_ms"] != 12000
        or len(r["batches"]) != 4 for r in runs
    ):
        raise ValueError("Expected three runs of four new-file batches")
    rows = [r for run in runs for r in run["batches"]]
    series = []
    for key, name in (("JFFI", "JFFI"), ("Windows Search prefix", "Windows\nSearch")):
        values = [r[key] for r in rows]
        if any(type(t) not in (int, float) or not isfinite(t) or not 0 < t <= 12000 for t in values):
            raise ValueError("A timeout cannot be displayed as a successful lookup")
        series.append((name, median(values)))
    return Panel("windows-new-files", "Windows 11 · Find 8 new files",
                 "After saving · checked every 250 ms", timed(series, 0))


def search_panels(coverage, queries, latest):
    n, windows = search_summary(latest["search"])
    rows = [sample for run in queries["runs"] for sample in run]
    total = coverage["files_per_group"] * len(coverage["columns"])
    matches = [(name, sum(coverage["results"][name])) for name in ("JFFI", "Finder", "Raycast")]
    return [
        Panel("windows-lookup", "Windows 11 · Median filename lookup",
              f"{n} searches per tool · excludes startup", timed([
                  ("JFFI", windows["JFFI drive"][0]),
                  ("Windows\nSearch", windows["Windows Search prefix"][0]),
                  ("Folder walk", windows["Directory.EnumerateFiles"][0]),
              ], 2)),
        Panel("macos-lookup", "macOS · Median filename lookup",
              f"{len(rows)} searches per tool · includes startup", timed([
                  (name, median(row[queries["columns"].index(key)] for row in rows))
                  for key, name in (("JFFI", "JFFI"), ("mdfind", "Spotlight\n(mdfind)"), ("fd", "fd"))
              ], 1)),
        new_file_panel(latest["new_files"]),
        Panel("macos-coverage", "macOS · Files found",
              "Includes hidden and ignored folders", [
                  Column(name, count, f"{count} of {total}", MINT if name == "JFFI" else BLUE)
                  for name, count in matches
              ], ceiling=total),
    ]


def drive_panels(latest):
    scans = latest["scans"]
    if len(scans) != 3 or any(s["scanner"] != "directory" or s["mft_entries"] for s in scans):
        raise ValueError("Expected three standard-permission directory scans")
    pairs = []
    for scan in scans:
        for label, color, sample in (("First scan", BLUE, scan), ("Reindex", MINT, scan["reindex"])):
            elapsed = sample["seconds"]
            if elapsed <= 0 or sample["progress_seconds_items"][-1] != [elapsed, sample["items"]]:
                raise ValueError("Incomplete drive scan")
            pairs.append(Column(label, elapsed, f"{elapsed:.1f} s", color))
    times = [t for run in latest["drive"]["runs_ms"] for row in run for t in row]
    typical, p95 = query_stats(times)
    entries = median(s["items"] for s in scans)
    panels = [
        Panel("first-scans", "Time to index the drive", f"{entries / 1e6:.1f} million entries · standard permissions",
              pairs, tuple(f"Run {i}" for i in range(1, len(scans) + 1))),
        Panel("drive-search", "Whole-drive lookup", f"{len(times)} warm searches · saved index", [
            Column(name, t, f"{t:.2f} ms", MINT if name == "Median" else BLUE)
            for name, t in (("Median", typical), ("95th percentile", p95), ("Slowest", max(times)))
        ]),
    ]
    display = latest["display"]
    fps = median(sum(run["displayed_per_second"]) / display["sample_seconds"]
                 for run in display["runs"] if run["mode"] == "search")
    metrics = [
        (f'{median(s["seconds"] for s in scans):.0f} s', "Median scan"),
        (f"{typical:.2f} ms", "Median lookup"),
        (f"{fps:.0f} FPS", "While scrolling"),
    ]
    return panels, metrics


REFRESH_LEGEND = (("Median", MINT), ("95th percentile", BLUE))


def refresh_panel(key, title, runs):
    if len(runs) != 3 or any(len(run) != 12 for run in runs):
        raise ValueError("Expected three complete folder refresh runs")
    rows = [row for run in runs for row in run]
    columns = []
    for action in (0, 1):
        stats = query_stats(row[action] for row in rows)
        for (name, color), t in zip(REFRESH_LEGEND, stats):
            columns.append(Column(name, t, f"{t:.1f} ms", color))
    return Panel(key, title, f"{len(rows)} batches · file change to first paint",
                 columns, ("8 added", "8 removed"))


def same_scale(panels):
    ceiling = max(column.value for panel in panels for column in panel.columns)
    return [replace(panel, ceiling=ceiling) for panel in panels]


def mac_panels(data):
    legend = (("Previous build", BLUE), ("Optimized", MINT))
    scans, pages = [], []
    for key, name in (("sdk", "Command Line Tools SDKs"), ("frameworks", "System frameworks")):
        tree = data["trees"][key]
        before, after = tree["samples"]
        count = len(before["scan_ms"])
        if [before["build"], after["build"]] != ["before", "after"] or not count:
            raise ValueError("Missing or reversed comparison builds")
        columns = []
        for field in ("scan_ms", "reindex_ms"):
            for (label, color), source in zip(legend, (before, after)):
                if len(source[field]) != count:
                    raise ValueError("Unpaired indexing samples")
                seconds = median(source[field]) / 1000
                columns.append(Column(label, seconds, f"{seconds:.2f} s", color))
        scans.append(Panel(key, name, f'{tree["scan_entries"]:,} entries · median of {count} runs',
                           columns, ("First scan", "Reindex")))
    sdk = data["trees"]["sdk"]
    before, after = sdk["samples"]
    first = data["first_page"]
    runs = [first[key] for key in ("before_ms", "after_ms")]
    if (tuple(first["columns"]) != first_page.TERMS
            or first["results_per_query"] != [first_page.PAGE] * len(first_page.TERMS)
            or not runs[0] or len(runs[0]) != len(runs[1])
            or any(len(row) != len(first_page.TERMS) for group in runs for row in group)):
        raise ValueError("First pages require paired, complete rows for each test term")
    lookups = []
    split = len(first_page.COMMON)
    for key, name, section in (("words", "Common words", slice(split)),
                               ("names", "Filenames", slice(split, None))):
        samples = [[t for row in group for t in row[section]] for group in runs]
        columns = []
        for pair in zip(*(query_stats(values) for values in samples)):
            for (label, color), value in zip(legend, pair):
                columns.append(Column(label, value, f"{value:.2f} ms", color))
        note = f'{len(first["columns"][section])} terms · {len(samples[0])} searches per build'
        lookups.append(Panel(key, name, note, columns, ("Median", "95th percentile")))
    # A shared scale would compress every 5,000-offset result into a pixel.
    # Give these panels explicit ranges so the difference stays legible.
    for key, offset, step in (("deep", 5000, 5), ("deep_18k", 18000, 100)):
        series = [build[key + "_ms"] for build in (before, after)]
        if not series[0] or len(series[0]) != len(series[1]) or sdk["rows"][key] != 101:
            raise ValueError("Deep page comparison requires paired, full result pages")
        columns = []
        for pair in zip(*(query_stats(values) for values in series)):
            for (label, color), value in zip(legend, pair):
                columns.append(Column(label, value, f"{value:,.1f} ms", color))
        ceiling = ceil(max(c.value for c in columns) / step) * step
        note = f"101 results · {len(series[0])} runs · 0–{ceiling:,} ms scale"
        pages.append(Panel(key, f"After {offset:,} matches", note,
                           columns, ("Median", "95th percentile"), ceiling))
    sequence = sdk["sequence"]
    limit = sequence["limit"]
    offsets = sequence["offsets"]
    runs = [sequence[key] for key in ("before_ms", "after_ms")]
    if (limit != 101 or offsets != [100_000 + i * limit for i in range(5)]
            or not runs[0] or len(runs[0]) != len(runs[1])
            or any(len(run) != len(offsets) for group in runs for run in group)):
        raise ValueError("Deep paging needs paired runs of five consecutive pages")
    jumps = []
    for key, title, count in (("jump", "First page after 100,000 matches", 1),
                              ("sequence", "Five pages including the jump", len(offsets))):
        columns = []
        for (label, color), group in zip(legend, runs):
            seconds = median(sum(run[:count]) for run in group) / 1000
            columns.append(Column(label, seconds, f"{seconds:.2f} s", color))
        jumps.append(Panel(key, title, f"{count * limit} results · median of {len(runs[0])} runs", columns))
    return [
        ("mac-index", "Indexing on macOS · APFS", same_scale(scans), {"legend": legend}),
        ("mac-first", "First 101 results on macOS", same_scale(lookups), {"legend": legend}),
        ("mac-pages", "Search within a folder · macOS", pages, {"legend": legend}),
        ("mac-sequence", "Paging through a large search · macOS", same_scale(jumps), {}),
    ]


def overview_charts(mac, latest, mac_update):
    drive, metrics = drive_panels(latest)
    graphs = [
        *mac_panels(mac_update),
        ("search", "File search on Windows and macOS",
         search_panels(mac["coverage"], mac_update["search_ms"], latest), {}),
        ("drive", "Drive performance on Windows 11", drive, {
            "metrics": metrics, "legend": (("First scan", BLUE), ("Reindex", MINT)),
        }),
        ("refresh", "Folder updates on Windows 11", same_scale([
            refresh_panel("indexed", "Indexed folder", latest["refresh"]["sync"]),
            refresh_panel("unindexed", "Unindexed folder", latest["refresh"]["live"]),
        ]), {"legend": REFRESH_LEGEND}),
    ]
    return [
        ("filename-search", daily_chart.search_comparison(latest["daily"])),
        ("filename-search-compact", daily_chart.search_comparison(latest["daily"], compact=True)),
        ("daily-overview", daily_chart.chart(latest["daily"], compact=False)),
        ("daily-overview-compact", daily_chart.chart(latest["daily"], compact=True)),
    ] + [
        (f"{name}-overview{suffix}", chart(title, panels, compact=compact, **options))
        for name, title, panels, options in graphs
        for compact, suffix in [(False, ""), (True, "-compact")]
    ]
