"""Compare equivalent Windows actions using the first eight captured names."""

import math
from statistics import median

from chart_common import BLUE, GOLD, INK, MINT, MUTED, bar, label, line, query_stats, svg
from windows_fixture import TERMS
from windows_folders import FOLDERS


APPS = ("JFFI", "File Explorer", "Files 4.4")
COLORS = (MINT, BLUE, GOLD)
UNINDEXED = "#c5afff"


def samples(data):
    """Keep the per-task comparisons paired. A missing result invalidates a run."""
    if (data["apps"] != list(APPS) or data["labels"] != 8 or data["search_files"] != 8201
            or len(data["rounds"]) != len(APPS)):
        raise ValueError("Unexpected Windows comparison setup")
    counts = [count for _, count in FOLDERS]
    tasks = {case: [] for case in ("search", *counts)}
    for i, run in enumerate(data["rounds"], 1):
        if run["order"] != list(APPS[i:] + APPS[:i]):
            raise ValueError("Each app must run first once")
        for key, expected in (("search_ms", TERMS), ("folder_ms", counts * len(TERMS))):
            if sorted(row[0] for row in run[key]) != sorted(expected):
                raise ValueError("Incomplete set of Windows tasks")
            for case, *times in run[key]:
                if len(times) != len(APPS) or any(
                    type(v) not in (int, float) or not 0 < v < math.inf for v in times
                ):
                    raise ValueError("Expected one positive elapsed time per app")
                tasks["search" if key == "search_ms" else case].append(times)
    return tasks


def search_comparison(data, *, compact=False):
    """Plot each capture on the same log axis. Keep the exact summaries beside it."""
    searches = samples(data)["search"]
    names = ("JFFI (indexed)", "File Explorer", "Files suggestions")
    series = []
    for name, shade, times in zip(names, COLORS, zip(*searches)):
        typical, p95 = query_stats(times)
        series.append((typical, p95, name, shade, times))

    left, right = (18, 414) if compact else (28, 836)
    start, end = (left + 8, right - 18) if compact else (206, 582)
    mid = right - (104 if compact else 135)
    first, step = (215, 86) if compact else (176, 67)
    last = first + 2 * step
    title = "Time to show eight matches"
    setup = f'Windows 11  ·  {data["search_files"]:,} files  ·  {len(searches)} searches per app'
    desc = [setup + ". Time until a window capture shows all eight names."]
    # Keep the ruler on readable 1, 2, 5 steps, including the slowest outlier.
    low, high = min(map(min, searches)), max(map(max, searches))
    ticks = [m * 10 ** k for k in range(math.floor(math.log10(low)), math.ceil(math.log10(high)) + 1)
             for m in (1, 2, 5)]
    lo = max(t for t in ticks if t <= low)
    hi = min(t for t in ticks if t >= high and t > lo)

    def x(ms):
        return start + (end - start) * math.log(ms / lo) / math.log(hi / lo)

    header = 148 if compact else 125
    difference = series[1][0] - series[0][0]
    delta = "less" if difference > 0 else "more"
    comparison = f"JFFI took {abs(difference):,.0f} ms {delta} than File Explorer"
    if abs(difference) < 1:
        comparison = "JFFI and File Explorer finished within 1 ms"
    desc.append(comparison + ".")
    parts = [
        label(left, 62 if compact else 70, setup, 16 if compact else 17, MUTED),
        line(left, header - 28, right, header - 28),
        label(left, header, "App", 16, MUTED),
        label(mid, header, "Median", 16, MUTED, 500, "end"),
        label(right, header, "95th pct." if compact else "95th percentile", 16, MUTED, 500, "end"),
    ]
    tint = MINT if difference >= 1 else INK
    if compact:
        parts.append(label(left, 98, comparison, 17, tint, 600))
    elif abs(difference) < 1:
        parts.append(label(right, 53, comparison, 17, INK, 600, "end"))
    else:
        parts.extend([
            label(636, 61, f"{abs(difference):,.0f} ms", 36, tint, 700, "end"),
            label(652, 44, f"{delta} per search in JFFI", 16, INK, 550),
            label(652, 68, "vs. File Explorer", 16, MUTED),
        ])
    if not compact:
        parts.append(label(start, header, "Time in ms  ·  Lower is faster", 16, MUTED))
    for tick in ticks:
        if lo <= tick <= hi:
            parts.append(label(round(x(tick), 3), last + 41, f"{tick:,}", 15, MUTED, 500, "middle"))
            if not compact:
                parts.append(line(x(tick), first - 26, x(tick), last + 20))

    for i, (typical, p95, name, shade, times) in enumerate(sorted(series)):
        y = first + i * step
        baseline = y - 28 if compact else y + 6
        desc.append(f"{name} median {typical:,.1f} ms, 95th percentile {p95:,.1f} ms.")
        parts.extend([
            f'<g id="search-{names.index(name)}">',
            label(left, baseline, name, 17 if compact else 18, shade, 600),
            label(mid, baseline, f"{typical:,.1f} ms", 18 if compact else 20, INK, 650, "end"),
            label(right, baseline, f"{p95:,.1f} ms", 16 if compact else 17, MUTED, 500, "end"),
            line(start, y, end, y, width=2),
            f'<g stroke="{shade}" stroke-width="1.5" stroke-linecap="round">',
        ])
        for t in times:
            parts.append(f'<path d="M{x(t):.3f} {y + 10}v7" opacity=".6"/>')
        parts.extend([
            "</g>",
            f'<circle cx="{x(typical):.3f}" cy="{y}" r="11" fill="{shade}" opacity=".18"/>',
            f'<circle cx="{x(typical):.3f}" cy="{y}" r="6.5" fill="{shade}"/>',
            "</g>",
        ])
    parts.extend([
        line(left, last + 62, right, last + 62),
        label(left, last + 93, "Dots show medians. Ticks show individual searches.", 16, MUTED),
        label(left if compact else right, last + (119 if compact else 93),
              "Log scale in ms  ·  Lower is faster" if compact else "Logarithmic scale",
              16, MUTED, 500, "start" if compact else "end"),
    ])
    return svg(title, " ".join(desc), last + (142 if compact else 118), parts, compact=compact)


def task_medians(data):
    """Match the separate unindexed control to the folder order in each round."""
    tasks = samples(data)
    medians = {task: list(map(median, zip(*rows))) for task, rows in tasks.items()}
    controls = data["unindexed_ms"]
    if len(controls) != len(data["rounds"]):
        raise ValueError("Expected one unindexed run per round")
    by_size = {size: [] for _, size in FOLDERS}
    for run, times in zip(data["rounds"], controls):
        if len(times) != len(run["folder_ms"]):
            raise ValueError("Missing or extra unindexed folder times")
        for row, elapsed in zip(run["folder_ms"], times):
            if type(elapsed) not in (int, float) or not 0 < elapsed < math.inf:
                raise ValueError("Expected a positive unindexed folder time")
            by_size[row[0]].append(elapsed)
    for size, times in by_size.items():
        medians[size].insert(1, median(times))
    return medians


def chart(data, *, compact=False):
    medians = task_medians(data)
    count = len(TERMS) * len(data["rounds"])
    limit = max(max(times) for times in medians.values())
    margin, edge = (18, 414) if compact else (28, 836)
    title = "Time to the first eight filenames"
    parts = [
        label(margin, 62 if compact else 71, f"Windows 11  ·  Median of {count} trials per task",
              16 if compact else 17, MUTED),
    ]
    desc = [f"Median time to eight names in a window capture. {count} trials per app and task."]
    columns = 1 if compact else 2
    first, step = (82 if compact else 94), 186
    for index, (task, times) in enumerate(medians.items()):
        # Stack all four panels on phones, use two columns on wider screens.
        row, col = divmod(index, columns)
        top = first + row * step
        left = margin + col * 424
        right = left + (396 if compact else 384)
        start, end = left + 144, right - 84
        if task == "search":
            name = "Filename search"
            names = ("JFFI (indexed)", APPS[1], "Files suggestions")
            colors = COLORS
        else:
            name = f"{task:,}-file folder"
            names = ("JFFI (indexed)", "JFFI (no index)", APPS[1], APPS[2])
            colors = (MINT, UNINDEXED, BLUE, GOLD)
        ratio = times[names.index(APPS[1])] / times[0]
        parts.extend([
            f'<g id="task-{task}">',
            line(left, top, right, top),
            label(left, top + 32, name, 18, INK, 650),
            label(right, top + 32, f"Explorer took {ratio:.1f}× as long", 16, MUTED, 500, "end"),
        ])
        desc.append(name + ". " + ", ".join(f"{n} {v:,.1f} ms" for n, v in zip(names, times)) + ".")
        for i, (app, value, shade) in enumerate(zip(names, times, colors)):
            y = top + 63 + i * 31
            parts.extend([
                label(left, y + 5, app, 16, shade, 600 if not i else 500),
                bar(start, y - 6, end - start, value / limit, shade, 12),
                label(right, y + 5, f"{value:,.1f} ms", 16, INK, 600, "end"),
            ])
        if task == "search":
            parts.append(label(left, top + 161, "JFFI needs an index for filename search.", 15, MUTED))
        parts.append("</g>")
    bottom = first + math.ceil(len(medians) / columns) * step
    parts.extend([
        line(margin, bottom, edge, bottom),
        label(margin, bottom + 29, "Same scale throughout. Shorter is faster.", 16, MUTED),
        label(margin if compact else edge, bottom + (55 if compact else 29),
              "Ratios compare Explorer with indexed JFFI.", 16, MUTED, 450, "start" if compact else "end"),
    ])
    return svg(title, " ".join(desc), bottom + (76 if compact else 50), parts, compact=compact)
