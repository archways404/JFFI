"""One scale for all file managers, derived from the verified Windows captures."""

import math
from statistics import median

from chart_common import BLUE, GOLD, GRID, INK, MINT, MUTED, TRACK, bar, label, line, svg
from windows_folders import COMPARISON
from windows_navigation import APPS, order


NAMES = {
    "indexed": "JFFI · indexed",
    "live": "JFFI · no index",
    "explorer": "File Explorer",
    "files": "Files 4.4",
    "arke": "Arke 0.14",
    "rustyfiles": "rustyfiles 1.3.1",
}
COLORS = {
    "indexed": MINT, "live": "#a7e5d7", "explorer": BLUE,
    "files": "#b2b9e8", "arke": "#e9abdf", "rustyfiles": GOLD,
}
LIGHT_FILLS = {
    INK: "#1f2328", MUTED: "#52606d", TRACK: "#e5eaf0",
    MINT: "#007552", COLORS["live"]: "#236865", BLUE: "#0969da",
    COLORS["files"]: "#545a9e", COLORS["arke"]: "#953e85", GOLD: "#905600",
}


def light_theme():
    """Keep the original dark-theme colors as the fallback for static SVG viewers."""
    return "\n".join([
        "<style>",
        "@media (prefers-color-scheme: light) {",
        *(f'  [fill="{dark}"] {{ fill: {light}; }}' for dark, light in LIGHT_FILLS.items()),
        f'  [stroke="{GRID}"] {{ stroke: #d1d9e0; }}',
        "}",
        "</style>",
    ])


def statistics(data):
    apps = list(APPS)
    rounds = data["rounds"]
    if data["columns"] != apps or rounds <= 0 or rounds % len(apps) != 0:
        raise ValueError("Expected balanced Windows app trials")
    schedule = list(order(apps, rounds))
    if len(schedule) != len(data["trials_ms"]):
        raise ValueError("Incomplete run")
    groups = {n: {a: [] for a in apps} for _, n in COMPARISON[1:]}
    for (index, rotation), row in zip(schedule, data["trials_ms"]):
        size, first, *times = row
        if (size != COMPARISON[index][1] or first != rotation[0] or len(times) != len(apps)
                or not all(type(t) in (float, int) and 0 < t < math.inf for t in times)):
            raise ValueError("Unexpected workload, order or observation")
        for app, ms in zip(apps, times):
            groups[size][app].append(ms)
    return {size: {name: (median(ms), sorted(ms)[math.ceil(0.95 * len(ms)) - 1])
                   for name, ms in rows.items()} for size, rows in groups.items()}


def chart(data, *, compact=False):
    timings = statistics(data)[100000]
    fastest = sorted(timings, key=lambda a: timings[a][0])
    tail = "Max" if data["rounds"] <= 19 else "p95"
    focus = data["focus"]
    description = ["Median time from Enter to the first capture of eight filenames in a "
                   f"100,000-file folder. {data['rounds']} {focus} opens per Windows configuration."]
    title = "Opening a folder with 100,000 files"
    left, right = (18, 414) if compact else (28, 836)
    parts = [
        light_theme(),
        label(left, 61 if compact else 70, "Enter to eight visible names", 16, MUTED),
        label(right, 61 if compact else 70, "Lower is faster", 16, MUTED, 500, "end"),
        line(left, 80 if compact else 92, right, 80 if compact else 92),
    ]
    if not compact:
        parts.append(label(right, 39, f"Windows 11   /   {focus.title()}", 16, MUTED, 500, "end"))
    start = left if compact else 204
    span = right - left if compact else 390
    maximum = max(m for m, _ in timings.values())
    if not compact:
        parts += [
            label(710, 119, "Median", 15, MUTED, 500, "end"),
            label(right, 119, "Slowest" if tail == "Max" else "95th percentile", 15, MUTED, 500, "end"),
        ]
    for i, app in enumerate(fastest):
        mid, p95 = timings[app]
        color = COLORS[app]
        y = 110 + i * 64 if compact else 152 + i * 49
        parts += [
            f'<g id="open-{app}">',
            label(left, y, NAMES[app], 17 if compact else 19, color, 600),
            bar(start, y + 10 if compact else y - 13, span, mid / maximum, color),
            label(286 if compact else 710, y, f"{mid:.1f} ms", 17 if compact else 19, INK, 600, "end"),
            label(right, y, f"{tail + ' ' if compact else ''}{p95:.1f} ms", 15 if compact else 17,
                  MUTED, 500, "end"),
            "</g>",
        ]
        description.append(f"{NAMES[app]} took {mid:.1f} ms at the median and {p95:.1f} ms ({tail.lower()}).")
    foot = 478 if compact else 434
    parts.append(line(left, foot, right, foot))
    ratio = timings["explorer"][0] / timings["indexed"][0]
    comparison = f"File Explorer took {ratio:.1f}× as long as indexed JFFI."
    description.append(comparison)
    parts.append(label(left, foot + 30, comparison, 16 if compact else 19, MINT, 600))
    note = f"Median of {data['rounds']} {focus} opens · Warm caches"
    parts.append(label(left if compact else right, foot + (56 if compact else 30),
                       note, 15, MUTED, 500, "start" if compact else "end"))
    return svg(title, " ".join(description), foot + (76 if compact else 52), parts,
               compact=compact, transparent=True)
