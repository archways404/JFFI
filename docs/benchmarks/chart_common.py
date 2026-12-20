"""Shared SVG styling for the README benchmark charts."""

import math
from statistics import median
from xml.sax.saxutils import escape

INK, MUTED, GRID = "#f4f7fc", "#aebcd0", "#2a384a"
MINT, BLUE, GOLD = "#5ee7ba", "#80baff", "#ffc268"
WIDTH = 864
TRACK = "#233042"


def label(x, y, text, size=16, color=INK, weight=450, align="start"):
    return (
        f'<text x="{x}" y="{y}" text-anchor="{align}" font-size="{size}" '
        f'font-weight="{weight}" fill="{color}">{escape(str(text))}</text>'
    )


def line(x1, y1, x2, y2, color=GRID, width=1):
    return (
        f'<line x1="{x1:g}" y1="{y1:g}" x2="{x2:g}" y2="{y2:g}" '
        f'stroke="{color}" stroke-width="{width}"/>'
    )


def dot(x, y, color=MINT):
    return f'<circle cx="{x:g}" cy="{y}" r="6" fill="{color}"/>'


def diamond(x, y):
    return f'<path d="M{x:g} {y - 7}l7 7-7 7-7-7Z" fill="{BLUE}"/>'


def interval(left, right, y):
    return (
        line(left, y, right, y, GOLD, 3)
        + line(left, y - 5, left, y + 5, GOLD, 2)
        + line(right, y - 5, right, y + 5, GOLD, 2)
    )


def bar(x, y, width, fraction, color, height=14):
    """Draw from zero. Never give a tiny measurement a minimum visible length."""
    if not 0 <= fraction <= 1:
        raise ValueError("Bar is outside its scale")
    return (
        f'<rect x="{x}" y="{y}" width="{width}" height="{height}" rx="4" fill="{TRACK}"/>'
        f'<rect x="{x}" y="{y}" width="{width * fraction:.3f}" height="{height}" rx="4" fill="{color}"/>'
    )


def time_change(baseline, measured):
    """Describe elapsed time relative to the named baseline, before rounding."""
    if not (math.isfinite(baseline) and baseline > 0 and math.isfinite(measured) and measured > 0):
        raise ValueError("Time comparisons need positive finite measurements")
    change = (baseline - measured) / baseline
    percent = abs(change) * 100
    if percent < 0.5:
        return "about the same time", MUTED
    value = ">99" if change > 0 and percent >= 99.5 else f"{percent:.0f}"
    if change > 0:
        return f"{value}% less time", MINT
    return f"{value}% more time", GOLD


def query_stats(times):
    values = sorted(times)
    return median(values), values[math.ceil(0.95 * len(values)) - 1]


def search_chart(platform, count, readers, digits, *, compact=False):
    """One linear millisecond scale across both percentiles and both readers."""
    (name, jffi), (other, reference) = readers
    limit = max(*jffi, *reference)
    scope = f"{count} searches per running reader" if platform == "Windows" else f"{count} searches per command"
    if compact:
        parts = [label(18, 61, scope, 16, MUTED)]
    else:
        parts = [
            label(836, 39, scope, 17, MUTED, 500, "end"),
            line(28, 62, 836, 62),
            label(28, 96, "Shorter is faster", 17, MUTED),
            line(28, 220, 836, 220),
            label(28, 256, "JFFI took", 18, INK, 550),
            label(28, 141, name, 19, MINT, 600),
            label(28, 190, other, 19, BLUE, 600),
        ]
    desc = [f"{scope}. Both comparisons use the same time scale."]
    for col, heading in enumerate(("Median", "95th percentile")):
        change, color = time_change(reference[col], jffi[col])
        if compact:
            top = 108 + 134 * col
            parts += [
                line(18, top - 30, 414, top - 30),
                label(18, top, heading, 17, INK, 600),
                label(414, top, f"JFFI took {change}", 16, color, 600, "end"),
            ]
        else:
            x = 254 + 306 * col
            parts += [
                label(x, 96, heading, 18, INK, 600),
                label(x, 258, change, 24, color, 650),
            ]
        for row, ((reader, times), ink) in enumerate(zip(readers, (MINT, BLUE))):
            value = f"{times[col]:.{digits}f} ms"
            if compact:
                y = top + 36 + 37 * row
                parts += [
                    label(18, y + 6, reader, 16, ink, 600),
                    bar(212, y - 7, 114, times[col] / limit, ink),
                    label(414, y + 6, value, 17, INK, 600, "end"),
                ]
            else:
                y = 134 + 49 * row
                parts += [
                    bar(x, y - 9, 170, times[col] / limit, ink, 18),
                    label(x + 276, y + 7, value, 20, INK, 600, "end"),
                ]
        desc.append(
            f"{heading} for {name} was {jffi[col]:.{digits}f} ms against "
            f"{reference[col]:.{digits}f} ms for {other}. JFFI took {change}."
        )
    return svg(f"Filename search on {platform}", " ".join(desc), 347 if compact else 287, parts, compact=compact)


def improvements(platform, rows, *, compact=False):
    """Show comparable units within a row and time saved on a common 0–100% axis."""
    parts = [
        label(18, 61, "Median time  ·  Earlier → Updated", 16, MUTED),
        label(414, 61, "Time saved", 16, MUTED, 500, "end"),
    ] if compact else [
        label(836, 39, "Median times", 17, MUTED, 500, "end"),
        line(28, 62, 836, 62),
        label(28, 96, "Task", 17, MUTED),
        label(408, 96, "Earlier", 17, BLUE, 600, "end"),
        label(548, 96, "Updated", 17, MINT, 600, "end"),
        label(590, 96, "Time saved", 17, MUTED),
    ]
    desc = []
    for i, (name, before, after, unit, digits) in enumerate(rows):
        change, color = time_change(before, after)
        old, new = (f"{v:,.{digits}f} {unit}" for v in (before, after))
        if compact:
            y = 105 + 78 * i
            parts += [
                line(18, y - 27, 414, y - 27),
                label(18, y, name, 18, INK, 600),
                label(18, y + 27, f"{old} → {new}", 16, MUTED, 500),
            ]
        else:
            y = 138 + 51 * i
            parts += [
                label(28, y + 6, name, 18, INK, 550),
                label(408, y + 6, old, 19, BLUE, 550, "end"),
                label(548, y + 6, new, 19, MINT, 650, "end"),
            ]
        # A slower result gets a direct label in place of a savings bar.
        if after > before:
            parts.append(label(414 if compact else 836, y if compact else y + 7, change, 17, color, 600, "end"))
        else:
            saved = 1 - after / before
            percent = ">99%" if saved >= 0.995 else f"{saved:.0%}"
            if compact:
                parts += [label(414, y, percent, 20, color, 650, "end"), bar(269, y + 14, 145, saved, MINT, 12)]
            else:
                parts += [bar(590, y - 7, 167, saved, MINT), label(836, y + 7, percent, 21, INK, 650, "end")]
        desc.append(f"{name} went from {old} to {new}. The updated build took {change}.")
    height = 88 + 78 * len(rows) if compact else 128 + 51 * len(rows)
    return svg(f"JFFI on {platform} · Before and after", " ".join(desc), height, parts, compact=compact)


def visibility_summary(batches, other, key, poll, y):
    """Keep sub-poll differences and incomplete batches out of speed claims."""
    if any(row[k] is None for row in batches for k in ("JFFI", key)):
        return [label(28, y, "Some checks timed out", 18, MUTED)], "Some checks timed out."
    current, reference = (median(r[k] for r in batches) for k in ("JFFI", key))
    gap = abs(current - reference)
    if gap < poll:
        note, color = f"Gap under one {poll} ms poll", MUTED
    else:
        direction = "sooner" if current < reference else "later"
        note = f"JFFI found all files {gap / 1000:.1f} s {direction}"
        color = MINT if current < reference else GOLD
    left, right = f"JFFI  {current/1000:.2f} s", f"{other}  {reference/1000:.2f} s"
    parts = [
        line(28, y - 34, 836, y - 34),
        label(28, y, "Median", 17, MUTED),
        label(136, y, left, 19, MINT, 600),
        label(312, y, right, 19, BLUE, 600),
        label(836, y, note, 18, color, 600, "end"),
    ]
    return parts, f"Medians were {left} and {right}. {note}."


def svg(title, description, height, elements, *, compact=False, transparent=False):
    width = 432 if compact else WIDTH
    background = [] if transparent else ['<rect width="100%" height="100%" rx="14" fill="#101722"/>']
    return "\n".join(
        [
            (
                f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
                f'viewBox="0 0 {width} {height}" role="img" aria-labelledby="title description">'
            ),
            f'<title id="title">{escape(title)}</title>',
            f'<desc id="description">{escape(description)}</desc>',
            *background,
            (
                '<g font-family="-apple-system, BlinkMacSystemFont, Segoe UI, sans-serif" '
                'style="font-variant-numeric:tabular-nums">'
            ),
            label(18, 33, title, 20, INK, 650) if compact else label(28, 40, title, 23, INK, 650),
            *elements,
            "</g>",
            "</svg>",
            "",
        ]
    )


def size_chart(rows, platform):
    limit = max(max(a, b) for _, a, b in rows)
    parts = [
        label(836, 39, f"{platform}  ·  Median time", 17, MUTED, 500, "end"),
        line(28, 62, 836, 62),
        label(28, 96, "Folder", 17, MUTED),
        label(196, 96, "Shorter is faster", 17, MUTED),
        label(534, 96, "JFFI", 17, MINT, 600, "end"),
        label(664, 96, "Direct walk", 17, BLUE, 600, "end"),
        label(836, 96, "JFFI took", 17, MUTED, 500, "end"),
    ]
    desc = []
    for i, (name, indexed, direct) in enumerate(rows):
        y = 138 + i * 58
        parts.append(label(28, y + 6, name, 18, INK, 550))
        for offset, elapsed, color, right in [(-13, indexed, MINT, 534), (3, direct, BLUE, 664)]:
            parts.extend([
                bar(196, y + offset, 222, elapsed / limit, color, 10),
                label(right, y + 6, f"{elapsed:.2f} ms", 18, color, 600, "end"),
            ])
        delta = abs(indexed - direct)
        if delta < 0.01:
            note, color = "About the same", MUTED
        elif indexed < direct:
            note, color = f"{delta:.1f} ms less", MINT
        else:
            note, color = f"{delta:.1f} ms more", GOLD
        parts.append(label(836, y + 6, note, 18, color, 600, "end"))
        desc.append(f"For {name}, the median was {indexed:.2f} ms with JFFI and {direct:.2f} ms by direct walk.")
    return svg("Time to calculate folder size", " ".join(desc), 119 + 58 * len(rows), parts)
