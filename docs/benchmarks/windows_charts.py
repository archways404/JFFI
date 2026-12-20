"""Windows application observations, reader benchmarks and fresh drive scans."""

import math
from statistics import median

from chart_common import (
    BLUE, GOLD, INK, MINT, MUTED, diamond, dot, improvements, label, line,
    query_stats, search_chart, size_chart, svg, visibility_summary,
)

APPS = ("JFFI", "Files 4.4", "File Explorer")


def mark(x, y, state):
    if state == "complete":
        return (
            f'<rect x="{x-13}" y="{y-13}" width="26" height="26" rx="7" fill="{MINT}"/>'
            f'<path d="M{x-6} {y}l4 4 8-9" fill="none" stroke="#101722" stroke-width="2.6" '
            'stroke-linecap="round" stroke-linejoin="round"/>'
        )
    if state == "changed":
        return (
            f'<rect x="{x-12}" y="{y-12}" width="24" height="24" rx="6" fill="none" '
            f'stroke="{GOLD}" stroke-width="2"/>'
            f'<path d="M{x} {y-12}h6q6 0 6 6v12q0 6-6 6h-6Z" fill="{GOLD}"/>'
        )
    return (
        f'<rect x="{x-13}" y="{y-13}" width="26" height="26" rx="7" fill="#303f53"/>'
        + line(x-6, y, x+6, y, MUTED, 2.5)
    )


def capture(row, matches):
    if row["matched"] != row.get("popup_matched", row["matched"]):
        return "changed"
    return "complete" if row["matched"] == matches else "incomplete"


def applications(data):
    n = data["fixture"]["files_per_term"]
    parts = [
        label(836, 39, f'{data["fixture"]["files"]:,} files  ·  {n} matches per query', 16, MUTED, 500, "end"),
        label(28, 83, "Windows app", 16, MUTED),
        label(296, 83, "Requested at 300 ms", 16, MUTED, 500, "middle"),
        label(544, 83, "Requested at 900 ms", 16, MUTED, 500, "middle"),
        label(836, 83, "Settled queries", 16, MUTED, 500, "end"),
        line(28, 97, 836, 97),
        line(420, 108, 420, 243),
        line(681, 108, 681, 243),
    ]
    desc = []
    for i, app in enumerate(APPS):
        rows = data["apps"][app]
        y = 124 + i * 50
        parts.append(label(28, y + 6, app, 18, INK, 600))
        for column, target in enumerate((300, 900)):
            checks = [capture(r, n) for r in rows["visual"] if r["target_ms"] == target]
            if len(checks) != 4:
                raise ValueError(f"{app} requires four captures per checkpoint.")
            for j, state in enumerate(checks):
                parts.append(mark(230 + 248 * column + 44 * j, y, state))
            desc.append(
                f"{app} at the {target} ms checkpoint had {checks.count('complete')} complete, "
                f"{checks.count('changed')} changing and {checks.count('incomplete')} still showing the previous query."
            )
        settled = sum(row["steps"][-1][2] is True for row in rows["typing"])
        parts.append(label(836, y + 6, f"{settled} of {len(rows['typing'])}", 18, INK, 600, "end"))
    parts.extend([
        line(28, 254, 836, 254),
        mark(42, 285, "complete"),
        label(65, 291, f"All {n} names", 16, MUTED),
        mark(236, 285, "changed"),
        label(260, 291, "Changed during capture", 16, MUTED),
        mark(508, 285, "incomplete"),
        label(532, 291, "Previous results", 16, MUTED),
    ])
    return svg("Search as you type", " ".join(desc), 317, parts)


def folder_visual(data):
    n = data["files_per_batch"]
    targets = data["targets_ms"]
    if len(targets) != 3 or any(len(data["apps"][app]) != 4 for app in APPS):
        raise ValueError("Expected three checkpoints for each of four batches.")
    parts = [
        label(836, 39, f"4 batches  ·  {n} files each", 16, MUTED, 500, "end"),
        label(28, 83, "Windows app", 16, MUTED),
        line(28, 97, 836, 97),
        line(398, 108, 398, 243),
        line(622, 108, 622, 243),
    ]
    desc = []
    for col, target in enumerate(targets):
        center = 286 + col * 224
        parts.append(label(center, 83, f"Requested at {target:,} ms", 16, MUTED, 500, "middle"))
        for i, app in enumerate(APPS):
            rows = data["apps"][app]
            y = 124 + i * 50
            if col == 0:
                parts.append(label(28, y + 6, app, 18, INK, 600))
            counts = []
            for j, row in enumerate(rows):
                x = center - 66 + j * 44
                count = row["matched"][col]
                start, end = row["capture_ms"][col]
                suffix = "*" if end - start > 500 else ""
                color = MINT if count == n else GOLD if count else "#303f53"
                parts.extend([
                    f'<rect x="{x-17}" y="{y-15}" width="34" height="30" rx="7" fill="{color}"/>',
                    label(x, y + 6, f"{count}{suffix}", 18, "#101722" if count else INK, 650, "middle"),
                ])
                counts.append(f"{count} (long capture)" if suffix else str(count))
            desc.append(f'{app}, captures requested at {target:,} ms. Batches showed {", ".join(counts)} names, respectively.')
    parts.extend([
        line(28, 254, 836, 254),
        label(28, 285, "Each square shows the number of new filenames visible.", 16, MUTED),
        label(836, 285, "* Capture took over 500 ms", 16, MUTED, 500, "end"),
    ])
    desc.append("An asterisk marks a capture that took over 500 ms.")
    return svg("New files in an open folder", " ".join(desc), 309, parts)


def search_summary(data):
    rows = [row for run in data["runs"] for row in run["samples_ms"]]
    result = {}
    for i, key in enumerate(data["columns"][1:], 1):
        result[key] = query_stats(row[i] for row in rows)
    return len(rows), result


def search(data, *, compact=False):
    count, results = search_summary(data)
    readers = [
        ("JFFI · drive index", results["JFFI drive"]),
        ("Windows Search · prefix", results["Windows Search prefix"]),
    ]
    return search_chart("Windows", count, readers, digits=2, compact=compact)


def visibility(data):
    batch = data["batches"]
    high = max(t for b in batch for t in b.values() if t is not None)
    poll = data["poll_ms"]
    ticks = math.ceil(high / poll)
    bottom = 102 + len(batch) * 50

    def x(ms):
        return round(140 + 430 * ms / (ticks * poll), 2)

    parts = [
        label(836, 39, f'Poll every {poll} ms  ·  {data["files_per_batch"]} files per batch',
              16, MUTED, 500, "end"),
        label(28, 83, "New files", 16, MUTED),
        label(355, 83, "First complete response in seconds", 15, MUTED, 450, "middle"),
        dot(615, 77),
        label(675, 83, "JFFI", 16, MINT, 550, "end"),
        diamond(700, 77),
        label(836, 83, "Windows Search", 16, BLUE, 550, "end"),
        line(28, 97, 836, 97),
    ]
    for tick in range(ticks + 1):
        tx = x(tick * poll)
        parts += [
            line(tx, 104, tx, bottom),
            label(tx, bottom + 22, f"{tick * poll / 1000:g}", 15, MUTED, 450, "middle"),
        ]
    desc = []
    for i, row in enumerate(batch):
        y = 126 + i * 50
        parts.append(label(28, y + 6, f"Batch {i + 1}", 17))
        for name, pos, color, offset, shape in [
            ("JFFI", 675, MINT, -7, dot),
            ("Windows Search prefix", 836, BLUE, 7, diamond),
        ]:
            ms = row[name]
            text = "Timeout" if ms is None else f"{ms/1000:.3f} s"
            if ms is not None:
                parts.append(shape(x(ms), y + offset))
            parts.append(label(pos, y + 6, text, 17, color, 600, "end"))
            desc.append(f"Batch {i + 1}, {name} {text}.")
    summary, note = visibility_summary(batch, "Windows Search", "Windows Search prefix", poll, bottom + 80)
    desc.append(note)
    return svg("When new files become searchable", " ".join(desc), bottom + 107, parts + summary)


def indexing(before, after):
    if len(before) != 3 or len(after) != 3:
        raise ValueError("The drive graph expects two groups of three scans.")
    repeated = [run["reindex"] for run in after]
    scans = [*before, *after, *repeated]
    longest = math.ceil(max(s["seconds"] for s in scans) / 30) * 30
    ceiling = math.ceil(max(s["items"] for s in scans) / 500000)

    def xy(t, count):
        return round(76 + 354 * t / longest, 2), round(264 - 176 * count / (500000 * ceiling), 2)

    def duration(seconds):
        minutes, tenths = divmod(round(seconds * 10), 600)
        return f"{minutes}:{tenths / 10:04.1f}"

    def square(x, y):
        return f'<rect x="{x-5.5}" y="{y-5.5}" width="11" height="11" rx="1" fill="{GOLD}"/>'

    parts = [
        label(836, 39, "NTFS  ·  Standard permissions", 16, MUTED, 500, "end"),
        line(456, 71, 456, 288),
        label(478, 92, "Run", 16, MUTED),
        diamond(534, 86),
        label(606, 92, "Earlier", 16, BLUE, 600, "end"),
        dot(634, 86),
        label(716, 92, "Updated", 16, MINT, 600, "end"),
        square(756, 86),
        label(836, 92, "Reindex", 16, GOLD, 600, "end"),
        line(478, 106, 836, 106),
        line(478, 233, 836, 233),
        label(478, 264, "Median", 16, INK, 600),
    ]
    for j in range(ceiling + 1):
        _, y = xy(0, j * 500000)
        parts += [
            line(76, y, 430, y),
            label(61, y + 5, f"{j/2:g}M" if j else "0", 14, MUTED, 450, "end"),
        ]
    for t in range(0, longest + 1, 30):
        x, _ = xy(t, 0)
        parts.append(label(x, 286, f"{t//60}:{t%60:02}", 15, MUTED, 450, "middle"))
    desc = []
    for group, color, right, name, marker in [
        (before, BLUE, 606, "Earlier", diamond),
        (after, MINT, 716, "Updated", dot),
        (repeated, GOLD, 836, "Reindex", square),
    ]:
        for i, run in enumerate(group):
            points = [xy(t, n) for t, n in run["progress_seconds_items"]]
            coords = " ".join(f"{x},{y}" for x, y in points)
            parts += [
                f'<polyline points="{coords}" fill="none" stroke="{color}" stroke-width="2.4" '
                'stroke-opacity="0.8" stroke-linejoin="round"/>',
                marker(*points[-1]),
                label(right, 135 + i * 40, duration(run["seconds"]), 18, color, 550, "end"),
            ]
            if group is before:
                parts.append(label(478, 135 + i * 40, i + 1, 17))
            desc.append(
                f'{name} run {i + 1} processed {run["items"]:,} entries in {run["seconds"]:.3f} seconds '
                f'and recorded {run["skips"]:,} skips.'
            )
        mid = median(s["seconds"] for s in group)
        parts.append(label(right, 265, duration(mid), 18, color, 650, "end"))
    parts.extend([
        line(28, 308, 836, 308),
        label(28, 337, "Indexed entries over time  ·  Minutes and seconds", 16, MUTED),
        label(836, 337, "Reindex uses the updated database", 16, MUTED, 450, "end"),
    ])
    return svg("Indexing the Windows drive", " ".join(desc), 360, parts)


def paired_scans(data):
    before, after = data["samples"]
    groups = [("scan", "First scan"), ("reindex", "Unchanged reindex")]
    count = len(before["scan_ms"])
    if not count or any(len(s[f"{mode}_ms"]) != count for mode, _ in groups for s in (before, after)):
        raise ValueError("Both builds need a time for every scan and reindex.")
    times = [ms for mode, _ in groups for s in (before, after) for ms in s[f"{mode}_ms"]]
    # The same horizontal scale makes both panels directly comparable.
    step = max(100, 100 * math.ceil((max(times) - min(times)) / 500))
    low = math.floor(min(times) / step) * step
    high = max(low + step, math.ceil(max(times) / step) * step)
    bottom = 115 + count * 15
    parts = [
        label(836, 39, f'{data["scan_entries"]:,} entries  ·  {count} pairs of runs', 16, MUTED, 500, "end"),
        line(431, 70, 431, bottom + 32),
    ]
    desc = []
    for i, (mode, title) in enumerate(groups):
        left = 28 + i * 424
        right = left + 384

        def x(ms):
            return round(left + 18 + 348 * (ms - low) / (high - low), 2)

        parts.extend([
            label(left, 84, title, 18, INK, 600),
            label(right, 84, "Seconds", 16, MUTED, 450, "end"),
        ])
        for tick in range(low, high + 1, step):
            parts.extend([
                line(x(tick), 103, x(tick), bottom - 2),
                label(x(tick), bottom + 20, f"{tick/1000:.1f}", 14, MUTED, 450, "middle"),
            ])
        a, b = before[f"{mode}_ms"], after[f"{mode}_ms"]
        for j, (first, last) in enumerate(zip(a, b)):
            y = 110 + j * 15
            x1, x2 = x(first), x(last)
            parts.extend([
                line(x1, y, x2, y, "#526681", 1.8),
                f'<path d="M{x1} {y-5}l5 5-5 5-5-5Z" fill="{BLUE}"/>',
                f'<circle cx="{x2}" cy="{y}" r="4.3" fill="{MINT}"/>',
            ])
        parts.extend([
            line(left, bottom + 40, right, bottom + 40),
            label(left, bottom + 68, "Medians", 16, MUTED),
            diamond(right - 205, bottom + 62),
            label(right - 129, bottom + 68, "Earlier", 16, BLUE, 600, "end"),
            dot(right - 93, bottom + 62),
            label(right, bottom + 68, "Updated", 16, MINT, 600, "end"),
        ])
        for j, name in enumerate(("Time", "Peak memory", "Process writes")):
            parts.append(label(left, bottom + 100 + 31 * j, name, 16, INK, 500))
        for s, name, color, pos in [(before, "Earlier", BLUE, right - 129), (after, "Updated", MINT, right)]:
            ms = median(s[f"{mode}_ms"])
            peak = median(s[f"{mode}_peak_mib"])
            written = median(s[f"{mode}_write_bytes"])
            size = f"{written/2**20:.2f} MiB" if written >= 2**20 else f"{written/1024:.2f} KiB"
            cells = (f"{ms/1000:.3f} s", f"{peak:.2f} MiB", size)
            for j, text in enumerate(cells):
                parts.append(label(pos, bottom + 100 + 31 * j, text, 17, color, 550, "end"))
            desc.append(f"{title}, {name}. Median time {cells[0]}, peak working set {cells[1]}, writes {size}.")
    return svg("Indexing the same folder", " ".join(desc), bottom + 189, parts)


def refresh_summary(data):
    groups = []
    for build in range(1, len(data["revisions"]) + 1):
        samples = [s for run in data["runs"] if run["build"] == build for s in run["samples_ms"]]
        groups.append(tuple(zip(*samples)))
    return groups


def refresh(data):
    groups = refresh_summary(data)
    count = len(groups[0][0])
    ceiling = math.ceil(max(max(pair) for group in groups for pair in group) / 100) * 100
    names = ("400 ms polling", "Windows notifications", "Notifications + reuse")
    parts = [
        label(836, 39, f"JFFI on Windows  ·  {count} batches per build", 16, MUTED, 500, "end"),
        label(28, 83, "Change in open folder", 16, MUTED),
        label(428, 83, "Time to GPUI paint  ·  Milliseconds", 15, MUTED, 500, "middle"),
        dot(644, 77),
        label(714, 83, "Median", 16, MINT, 550, "end"),
        diamond(749, 77),
        label(836, 83, "95th pct.", 16, BLUE, 550, "end"),
        line(28, 97, 836, 97),
    ]

    def x(ms):
        return round(252 + 352 * ms / ceiling, 2)

    for t in range(0, ceiling + 1, 100):
        parts += [
            line(x(t), 108, x(t), 415),
            label(x(t), 438, t, 14, MUTED, 450, "middle"),
        ]
    desc = []
    for i, operation in enumerate(("added", "removed")):
        top = 125 + 161 * i
        parts.append(label(28, top, f'{data["files_per_batch"]} files {operation}', 16, MUTED, 550))
        for j, name in enumerate(names):
            times = sorted(groups[j][i])
            mid = median(times)
            tail = times[math.ceil(0.95 * len(times)) - 1]
            y = top + 29 + j * 40
            # A small offset separates repeated observations at a similar time.
            parts += [
                f'<circle cx="{x(ms)}" cy="{y+(k%5-2)*3}" r="2.8" fill="{MUTED}" opacity="0.5"/>'
                for k, ms in enumerate(times)
            ]
            offset = 7 if x(tail) - x(mid) < 14 else 0
            parts += [
                label(28, y + 6, name, 17, INK, 500),
                dot(x(mid), y - offset),
                diamond(x(tail), y + offset),
                label(714, y + 6, f"{mid:.1f}", 18, MINT, 600, "end"),
                label(836, y + 6, f"{tail:.1f}", 18, BLUE, 550, "end"),
            ]
            desc.append(f"Files {operation}, {name}. Median {mid:.1f} ms, 95th percentile {tail:.1f} ms.")
    parts.append(line(28, 258, 836, 258))
    return svg("Live folder refresh", " ".join(desc), 457, parts)


def page_summary(data):
    groups = []
    for build in (1, 2):
        passes = [p for r in data["runs"] if r["build"] == build for p in r.get("pages_us", [])]
        times = [median(column) / 1000 for column in zip(*passes)]
        # Sum each pass before taking the median. Page medians need not add up.
        total = median(sum(p) for p in passes) / 1000
        groups.append((len(passes), times, total))
    return groups


def paging(data):
    before, after = page_summary(data)
    count, pages = before[0], len(before[1])
    files = data["cases"][1]["files"]
    if count != after[0] or len(after[1]) != pages or pages != math.ceil(files / data["page"]):
        raise ValueError("Both builds need the same number of passes and pages.")
    high = math.ceil(max(max(before[1]), max(after[1])))
    parts = [
        label(836, 39, f'{data["page"]} rows per page  ·  {count} passes per build', 16, MUTED, 500, "end"),
        label(28, 79, "Median time per page in milliseconds", 16, MUTED),
        line(494, 65, 494, 286),
        label(516, 79, "Median (ms)", 16, MUTED),
        diamond(665, 73),
        label(734, 79, "Before", 16, BLUE, 600, "end"),
        dot(773, 73),
        label(836, 79, "After", 16, MINT, 600, "end"),
        line(516, 92, 836, 92),
    ]

    def x(page):
        return round(54 + 406 * (page - 1) / (pages - 1), 2)

    def y(ms):
        return round(247 - 142 * ms / high, 2)

    for tick in range(high + 1):
        parts.extend([line(54, y(tick), 460, y(tick)), label(40, y(tick) + 5, tick, 14, MUTED, 450, "end")])
    for page in (1, 20, 40, 60, pages):
        parts.append(label(x(page), 269, page, 14, MUTED, 450, "middle"))
    parts.append(label(257, 292, "Page number", 15, MUTED, 450, "middle"))
    for (_, times, _), color, marker in ((before, BLUE, diamond), (after, MINT, dot)):
        coords = " ".join(f"{x(page)},{y(ms)}" for page, ms in enumerate(times, 1))
        parts += [
            f'<polyline points="{coords}" fill="none" stroke="{color}" stroke-width="2.5" stroke-linejoin="round"/>',
            marker(x(pages), y(times[-1])),
        ]
    desc = []
    for i, index in enumerate((0, 1, 2, pages - 1, None)):
        top = 120 + 36 * i
        if index is None:
            name, left, right = f"All {pages} pages", before[2], after[2]
            parts.append(line(516, top - 22, 836, top - 22))
        else:
            name, left, right = f"Page {index + 1}", before[1][index], after[1][index]
        parts += [
            label(516, top + 5, name, 17, INK, 600 if index is None else 450),
            label(734, top + 5, f"{left:.2f}", 18, BLUE, 600, "end"),
            label(836, top + 5, f"{right:.2f}", 18, MINT, 600, "end"),
        ]
        desc.append(f"{name} took {left:.2f} ms before and {right:.2f} ms after.")
    return svg(f"Paging through {files:,} files", " ".join(desc), 312, parts)


def sizes(data):
    rows = []
    runs = [r for r in data["runs"] if r["build"] == len(data["revisions"])]
    for i, case in enumerate(data["cases"]):
        samples = [s for run in runs for s in run["samples_us"][i]]
        indexed, direct = (
            median(row[data["columns"].index(key)] for row in samples) / 1000
            for key in ("indexed_size", "walk_size")
        )
        files, folders = case["files"], case["subfolders"]
        name = f"{folders} × {files // folders} files" if folders else f"{files:,} files"
        rows.append((name, indexed, direct))
    return size_chart(rows, "Windows")


def speedups(data, *, compact=False):
    # The first full reindex measurements arrived after the first fresh scans.
    current = data["directory_info"]["scans"]
    previous = data["windows_update"]["scans"]
    live = refresh_summary(data["live"])
    pages = page_summary(data["folders"])
    return improvements("Windows", [
        ("Index the drive", median(s["seconds"] for s in data["scans"]),
         median(s["seconds"] for s in current), "s", 2),
        ("Reindex the drive", median(s["reindex"]["seconds"] for s in previous),
         median(s["reindex"]["seconds"] for s in current), "s", 2),
        (f'Refresh after {data["live"]["files_per_batch"]} new files', median(live[0][0]), median(live[-1][0]), "ms", 1),
        (f'Read {data["folders"]["cases"][1]["files"]:,} filenames', pages[0][2], pages[1][2], "ms", 2),
    ], compact=compact)


def windows_charts(data):
    current = data["directory_info"]
    return [
        ("windows-improvements", speedups(data)),
        ("windows-improvements-compact", speedups(data, compact=True)),
        ("windows-apps", applications(data)),
        ("windows-folders", folder_visual(data["folder_visual"])),
        ("windows-search", search(current["search"])),
        ("windows-search-compact", search(current["search"], compact=True)),
        ("windows-visibility", visibility(data["visibility"])),
        ("windows-indexing", indexing(data["scans"], current["scans"])),
        ("windows-comparison", paired_scans(current["comparison"])),
        ("windows-refresh", refresh(data["live"])),
        ("windows-paging", paging(data["folders"])),
        ("windows-sizes", sizes(data["folders"])),
    ]
