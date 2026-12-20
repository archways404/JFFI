"""Verify the published comparisons from their samples without a desktop."""

import json
import math
import unittest
import xml.etree.ElementTree as ET
from collections import Counter
from pathlib import Path
from statistics import median

from chart_common import improvements, time_change
from charts import macos_charts
import windows_charts as charts
import windows_changes
import windows_filtered as filtered
import windows_fixture as fixture
import windows_pages as pages

HERE = Path(__file__).resolve().parent
MAC = json.loads((HERE / "results.json").read_text(encoding="utf-8"))
MAC_UPDATE = json.loads((HERE / "macos-apfs.json").read_text(encoding="utf-8"))
DATA = json.loads((HERE / "windows.json").read_text(encoding="utf-8"))
METHOD = (HERE / "windows.md").read_text(encoding="utf-8")
DETAILS = (HERE / "details.md").read_text(encoding="utf-8")


def labels(name):
    root = ET.parse(HERE / f"{name}.svg")
    return [t.text for t in root.iter("{http://www.w3.org/2000/svg}text")]


class Publication(unittest.TestCase):
    def test_mac_tables_match_the_published_measurements(self):
        method = (HERE / "README.md").read_text(encoding="utf-8")
        for key in ("sdk", "frameworks"):
            builds = MAC_UPDATE["trees"][key]["samples"]
            for name in ("scan", "reindex"):
                times = [median(build[name + "_ms"]) for build in builds]
                peaks = [median(build[name + "_peak_mib"]) for build in builds]
                self.assertIn(f"| {times[0]:,.1f} ms | {times[1]:,.1f} ms | {1 - times[1] / times[0]:.0%} "
                              f"| {peaks[0]:.2f} MiB | {peaks[1]:.2f} MiB |", method)
        sdk = MAC_UPDATE["trees"]["sdk"]
        self.assertIn(f'{sdk["snapshot_entries"]:,} entries', method)
        for key, count in sdk["rows"].items():
            samples = [sorted(build[key + "_ms"]) for build in sdk["samples"]]
            self.assertEqual(list(map(len, samples)), [40, 40])
            values = [median(v) for v in samples] + [v[37] for v in samples]
            self.assertIn(f"| {count} | " + " | ".join(f"{v:.3f} ms" for v in values) + " |", method)
        groups = [sdk["sequence"][key] for key in ("before_ms", "after_ms")]
        for summary in (
            lambda runs: median(run[0] for run in runs),
            lambda runs: median(value for run in runs for value in run[1:]),
            lambda runs: median(sum(run) for run in runs),
        ):
            self.assertIn(f"| {summary(groups[0]):,.2f} ms | {summary(groups[1]):,.2f} ms |", method)
        search = MAC_UPDATE["search_ms"]
        for run in search["runs"]:
            self.assertEqual(sorted(Counter(row[0] for row in run).values()), [5] * 8)
        for col in range(1, len(search["columns"])):
            values = sorted(row[col] for run in search["runs"] for row in run)
            self.assertIn(f"| {median(values):.1f} ms | {values[75]:.1f} ms |", method)
        for name, pair in MAC_UPDATE["sizes_us"].items():
            row = next(line for line in method.splitlines() if f"/{name}`" in line and line.startswith("|"))
            times = [median(pair[key]) / 1000 for key in ("JFFI", "direct")]
            self.assertIn(f"| {times[0]:.2f} ms | {times[1]:.2f} ms |", row)

    def test_paired_extension_samples_cover_all_queries_and_reflect_tradeoffs(self):
        data = json.loads((HERE / "windows-filtered.json").read_text(encoding="utf-8"))
        self.assertEqual(set(data), {"date", "revisions", "entries", "skips", "columns", "seed",
                                    "first_page_columns", "db_bytes", "before_us", "after_us"})
        self.assertEqual(data["columns"], list(filtered.cases()))
        self.assertEqual(data["seed"], filtered.SEED)
        first = data["first_page_columns"]
        count = len(data["columns"])
        self.assertEqual(first, len(filtered.FIRST))
        self.assertTrue(all(q["page"]["offset"] == 0 for q in data["columns"][:first]))
        self.assertTrue(all(q["page"]["offset"] > 0 for q in data["columns"][first:]))
        self.assertEqual(len(data["revisions"]), 2)
        section = METHOD.split("### Names with an extension filter")[1].split("## Displayed frames")[0]
        self.assertIn(f'{data["entries"]:,} entries', section)
        self.assertIn(f'{data["skips"]:,} skips', section)
        medians = []
        for revision, label, size in zip(data["revisions"], ("before_us", "after_us"), data["db_bytes"]):
            samples = data[label]
            self.assertEqual(len(samples), filtered.ROUNDS)
            self.assertTrue(all(len(row) == count for row in samples))
            self.assertTrue(all(type(t) is int and t > 0 for row in samples for t in row))
            self.assertIn(f"{size / 2**20:.2f} MiB", section)
            medians.append(list(map(median, zip(*samples))))
            for title, part in (("First", slice(first)), ("Later, with bounds", slice(first, None)),
                                ("All", slice(None))):
                times = sorted(t for row in samples for t in row[part])
                stats = [median(times), times[math.ceil(len(times) * .95) - 1], times[-1]]
                values = " | ".join(f"{t/1000:.2f} ms" for t in stats)
                self.assertIn(f"| {title} | `{revision}` | {len(times)} | {values} |", section)
        deltas = [new - old for old, new in zip(*medians)]
        self.assertIn(f"{sum(d < 0 for d in deltas)} of {count}", section)
        self.assertIn(f"{max(deltas)/1000:.2f} ms", section)
        slow = data["columns"][deltas.index(max(deltas))]
        self.assertIn(f'{slow["term"]} ext:{slow["extension"]}', section)
        history = (HERE / "history.md").read_text(encoding="utf-8")
        self.assertIn(f"{len(times)} requests took **{stats[0]/1000:.2f} ms**", history)

    def test_paged_comparison_uses_complete_paired_runs_and_medians_of_whole_passes(self):
        data = json.loads((HERE / "windows-pages.json").read_text(encoding="utf-8"))
        self.assertEqual((data["entries"], data["page_width"], data["lookahead"], data["pages"]),
                         (pages.ENTRIES, pages.WIDTH, 1, pages.PAGES))
        self.assertEqual(list(data["sha256"]), list(pages.CASES))
        section = METHOD.split("### Scrolling through filtered and sorted results")[1].split("## Compare")[0]
        for revision in data["revisions"]:
            self.assertIn(f"`{revision}`", section)
        runs = data["runs"]
        self.assertEqual(len(runs), 2 * pages.PAIRS)
        self.assertEqual([r["build"] for r in runs], [1, 2, 2, 1, 2, 1, 1, 2] * 2)
        for run in runs:
            self.assertEqual(set(run["samples_us"]), set(pages.CASES))
            for samples in run["samples_us"].values():
                self.assertEqual(len(samples), pages.PAGES)
                self.assertTrue(all(isinstance(t, int) and t > 0 for t in samples))
        for name, digest in data["sha256"].items():
            self.assertRegex(digest, r"^[0-9a-f]{64}$")
            rows = [[r["samples_us"][name] for r in runs if r["build"] == build] for build in (1, 2)]
            totals = [median(map(sum, block)) for block in rows]
            times = [median(seq[i] for seq in block) for i in (0, 1) for block in rows]
            values = [f"{t / 1000:.2f}" for t in times + totals]
            values.append(f"{1 - totals[1] / totals[0]:.0%}")
            self.assertIn(f"| {name} | " + " | ".join(values) + " |", section)

    def test_graphs_match_samples_and_have_accessible_titles(self):
        graphs = dict(macos_charts(MAC, MAC_UPDATE) + charts.windows_charts(DATA))
        for name, svg in graphs.items():
            with self.subTest(name=name):
                path = f"{name}.svg"
                if name.endswith("-compact"):
                    full = name.removesuffix("-compact")
                    self.assertIn(f'srcset="{path}"', DETAILS)
                    self.assertIn(f'src="{full}.svg"', DETAILS)
                    for tag in ("title", "desc"):
                        key = "{http://www.w3.org/2000/svg}" + tag
                        self.assertEqual(ET.fromstring(svg).findtext(key), ET.fromstring(graphs[full]).findtext(key))
                elif f'src="{path}"' not in DETAILS:
                    self.assertIn(f"({path})", DETAILS)
                self.assertEqual((HERE / f"{name}.svg").read_text(encoding="utf-8"), svg)
                tree = ET.fromstring(svg)
                self.assertEqual(tree.get("role"), "img")
                for tag in ("title", "desc"):
                    self.assertTrue(tree.findtext("{http://www.w3.org/2000/svg}" + tag))

    def test_search_differences_use_unrounded_times_at_the_same_percentile(self):
        windows = DATA["directory_info"]["search"]
        mac = MAC_UPDATE["search_ms"]
        for name, columns, rows, reader, baseline, digits in (
            ("windows-search", windows["columns"], [s for r in windows["runs"] for s in r["samples_ms"]],
             "JFFI drive", "Windows Search prefix", 2),
            ("search", mac["columns"], [s for r in mac["runs"] for s in r], "JFFI", "mdfind", 1),
        ):
            values = [sorted(row[columns.index(k)] for row in rows) for k in (reader, baseline)]
            for stat in (median, lambda samples: samples[math.ceil(0.95 * len(samples)) - 1]):
                actual, reference = map(stat, values)
                direction = "less" if actual < reference else "more"
                delta = f"{abs(actual - reference) / reference:.0%} {direction} time"
                for variant in (name, f"{name}-compact"):
                    text = labels(variant)
                    for value in (actual, reference):
                        self.assertIn(f"{value:.{digits}f} ms", text)
                    self.assertIn(delta, " ".join(text))
            saved = median(values[1]) - median(values[0])
            decimals = 2 if name == "windows-search" else 0
            self.assertIn(f"**{saved:.{decimals}f} ms", DETAILS)

    def test_time_change_does_not_round_a_nonzero_time_to_zero(self):
        self.assertEqual(time_change(500, 1)[0], ">99% less time")
        self.assertEqual(time_change(5, 6)[0], "20% more time")
        self.assertEqual(time_change(1, 1)[0], "about the same time")
        for t in (0, -1, math.inf, math.nan):
            with self.assertRaises(ValueError):
                time_change(t, 1)
        for compact in (True, False):
            regression = improvements("Windows", [("Scan", 5, 6, "s", 1)], compact=compact)
            self.assertIn(">20% more time</text>", regression)
            self.assertNotIn(">0%</text>", regression)

    def test_build_comparisons_use_the_recorded_baselines(self):
        fresh = DATA["directory_info"]["scans"]
        earlier = DATA["windows_update"]["scans"]
        start, end = charts.page_summary(DATA["folders"])
        live = charts.refresh_summary(DATA["live"])
        rows = [
            (median(s["seconds"] for s in DATA["scans"]), median(s["seconds"] for s in fresh)),
            (median(s["reindex"]["seconds"] for s in earlier), median(s["reindex"]["seconds"] for s in fresh)),
            (median(live[0][0]), median(live[-1][0])),
            (start[2], end[2]),
        ]
        for graph in ("windows-improvements", "windows-improvements-compact"):
            self.assertEqual([t for t in labels(graph) if t.endswith("%")],
                             [f"{(a-b)/a:.0%}" for a, b in rows])
        minutes, seconds = divmod(round(rows[0][0] - rows[0][1]), 60)
        self.assertIn(f"{minutes} minute {seconds} seconds less", DETAILS)
        old, new = MAC["comparison"]["samples"]
        keys = ("scan_ms", "reindex_ms", "size_order_ms", "deep_ms", "images_ms", "readme_ms")
        gains = [1 - median(new[k]) / median(old[k]) for k in keys]
        self.assertEqual(
            [t for t in labels("comparison") if t.endswith("%")],
            [f"{g:.0%}" if g < 0.995 else ">99%" for g in gains],
        )

    def test_visibility_uses_poll_resolution_and_excludes_manual_checks(self):
        self.assertIn("Gap under one 250 ms poll", labels("windows-visibility"))
        batches = MAC["visibility_ms"]["batches"]
        times = [median(r[k] for r in batches) for k in ("JFFI", "mdfind")]
        self.assertIn(f"JFFI found all files {(times[1] - times[0]) / 1000:.1f} s sooner", labels("visibility"))

    def test_same_queries_and_observation_order_for_each_app(self):
        terms = list(fixture.TERMS[1:] + fixture.TERMS[:1])
        self.assertEqual(set(DATA["apps"]), set(charts.APPS))
        self.assertEqual(DATA["fixture"]["files"], sum(1 for _ in fixture.files()))
        self.assertEqual(DATA["fixture"]["files_per_term"], fixture.GROUPS)
        for app, observations in DATA["apps"].items():
            with self.subTest(app=app):
                self.assertEqual(observations["coverage"], [2, 2, 2, 2])
                for name in ("visual", "typing", "refresh"):
                    rows = observations[name]
                    expected = list(windows_changes.NAMES) if name == "refresh" else terms
                    self.assertEqual([r["term"] for r in rows], expected)
                    if name == "visual":
                        self.assertEqual([r["target_ms"] for r in rows], [300, 900] * 4)
                        for row in rows:
                            start, end = row["capture_ms"]
                            self.assertLessEqual(row["input_ms"], start)
                            self.assertLessEqual(start, end)
                            for key in ("matched", "popup_matched"):
                                self.assertIn(row.get(key, 0), (0, fixture.GROUPS))
                        continue
                    for row in rows:
                        last = row.get("input_ms", -math.inf)
                        for start, end, _ in row["steps"]:
                            self.assertLessEqual(last, start)
                            self.assertLessEqual(start, end)
                            last = end
                        self.assertIs(row["steps"][-1][2], True)
                    observed = median(r["steps"][-1][1] for r in rows)
                    self.assertIn(f"{observed:,.1f} ms", METHOD)

    def test_popup_transition_is_distinct_from_a_complete_or_previous_capture(self):
        self.assertEqual(charts.capture({"matched": 0, "popup_matched": 8}, 8), "changed")
        self.assertEqual(charts.capture({"matched": 8, "popup_matched": 8}, 8), "complete")
        self.assertEqual(charts.capture({"matched": 0}, 8), "incomplete")

    def test_folder_captures_match_each_batch_and_the_published_table(self):
        data = DATA["folder_visual"]
        self.assertEqual(data["jffi"], DATA["live"]["revisions"][-1])
        self.assertEqual(data["targets_ms"], [200, 850, 2150])
        self.assertEqual(data["files_per_batch"], 8)
        self.assertEqual(set(data["apps"]), set(charts.APPS))
        slow = []
        for app, rows in data["apps"].items():
            with self.subTest(app=app):
                self.assertEqual([r["batch"] for r in rows], list(range(1, len(windows_changes.NAMES) + 1)))
                for row in rows:
                    self.assertEqual(len(row["capture_ms"]), len(data["targets_ms"]))
                    self.assertEqual(len(row["matched"]), len(data["targets_ms"]))
                    prev = 0
                    for i, (start, end) in enumerate(row["capture_ms"]):
                        self.assertIn(row["matched"][i], range(data["files_per_batch"] + 1))
                        self.assertLessEqual(prev, start)
                        self.assertLess(start, end)
                        self.assertLessEqual(abs(start - data["targets_ms"][i]), 15)
                        if end - start > 500:
                            slow.append((app, row["batch"], i, end))
                        prev = end
                cols = zip(*(r["matched"] for r in rows))
                cells = [", ".join(map(str, column)) for column in cols]
                self.assertIn("| " + " | ".join([app, *cells]) + " |", METHOD)
        self.assertEqual(slow, [("Files 4.4", 2, 0, 784), ("Files 4.4", 4, 0, 821)])
        self.assertIn("784 and 821 ms", DETAILS)

    def test_reader_pairs_and_published_percentiles(self):
        update = DATA["windows_update"]
        self.check_queries(DATA["search"], [2, 3])
        self.check_queries(update["journal_search"], [1, 3])
        self.check_queries(update["search"], [1, 3])
        current = DATA["directory_info"]["search"]
        self.check_queries(current, [1, 3])
        _, stats = charts.search_summary(current)
        for reader in ("JFFI drive", "Windows Search prefix"):
            for value in stats[reader]:
                self.assertIn(f"**{value:.2f} ms**", DETAILS)

    def check_queries(self, search, scans):
        self.assertEqual([run["scan"] for run in search["runs"]], scans)
        self.assertEqual(len(set(search["columns"])), 6)
        for run in search["runs"]:
            rows = run["samples_ms"]
            self.assertEqual(Counter(row[0] for row in rows), Counter(fixture.TERMS * 10))
            for row in rows:
                self.assertEqual(len(row), len(search["columns"]))
                self.assertTrue(all(0 < t < math.inf for t in row[1:]))
        count, stats = charts.search_summary(search)
        self.assertEqual(count, 160)
        for i, reader in enumerate(search["columns"][1:], 1):
            values = sorted(row[i] for run in search["runs"] for row in run["samples_ms"])
            mid, tail = (values[79] + values[80]) / 2, values[151]
            self.assertEqual(stats[reader], (mid, tail))
            self.assertIn(f"| {mid:.2f} ms | {tail:.2f} ms |", METHOD)

    def test_visibility_uses_milliseconds_and_reports_all_batches(self):
        visibility = DATA["visibility"]
        self.assertEqual(visibility["poll_ms"], 1000 * windows_changes.INTERVAL)
        self.assertEqual(len(visibility["batches"]), len(windows_changes.NAMES))
        for name in ("JFFI", "Windows Search prefix"):
            times = [r[name] for r in visibility["batches"]]
            self.assertTrue(all(0 <= t <= visibility["timeout_ms"] for t in times))
            self.assertIn(f"{median(times) / 1000:.3f} s", METHOD)
            self.assertIn(f"{median(times) / 1000:.2f} s", DETAILS)

    def test_scans_include_both_endpoints_and_committed_counts(self):
        update = DATA["windows_update"]
        current = DATA["directory_info"]["scans"]
        earlier_repeats = [s["reindex"] for s in update["scans"]]
        repeats = [s["reindex"] for s in current]
        for group in [DATA["scans"], update["journal_scans"], update["scans"], earlier_repeats, current, repeats]:
            self.assertEqual(len(group), 3)
            for i, scan in enumerate(group, 1):
                self.check_drive_scan(scan)
                row = (
                    f'| {i} | {scan["items"]:,} | {scan["skips"]:,} | '
                    f'{scan["seconds"]:.3f} s | {scan["db_bytes"]/2**20:.0f} MiB |'
                )
                if group is not DATA["scans"]:
                    self.assertEqual(scan["readers"], 4)
                    self.assertGreater(scan["write_calls"], 0)
                    self.assertGreater(scan["peak_working_set"], 0)
                    written = scan["write_bytes"]
                    self.assertGreater(written, 0)
                    unit = f"{written/2**30:.2f} GiB" if written >= 2**30 else f"{written/2**20:.2f} MiB"
                    row += f' {scan["peak_working_set"]/2**20:.0f} MiB | {unit} |'
                self.assertIn(row, METHOD)
            if group in (DATA["scans"], current, repeats):
                self.assertIn(f'**{median(s["seconds"] for s in group):.2f} s**', DETAILS)
        self.assertTrue(all(s["batches"] == 1 for s in earlier_repeats + repeats))
        reference = update["reference"]
        self.check_drive_scan(reference)
        self.assertIn(f'{reference["seconds"]:.3f} s', METHOD)
        self.assertIn(f'{reference["items"]:,} entries', METHOD)

    def test_current_drive_claims_are_supported_by_every_run(self):
        current = DATA["directory_info"]
        scans = current["scans"]
        self.assertEqual(current["revision"], current["comparison"]["revisions"][-1])
        self.assertLess(max(s["seconds"] for s in scans), 60)
        skips = {walk["skips"] for s in scans for walk in (s, s["reindex"])}
        self.assertEqual(len(skips), 1)
        self.assertIn(f"{skips.pop():,} skips", DETAILS)
        section = METHOD.split("### Current drive results", 1)[1].split("## Scrolling", 1)[0]
        self.assertIn(f'`{current["revision"]}`', section)
        waits = [
            median(s["reindex"]["writer_wait_ms"] for s in release["scans"]) / 1000
            for release in (DATA["windows_update"], current)
        ]
        self.assertIn(f"**{waits[0]:.2f} s** to **{waits[1]:.2f} s**", section)

    def check_drive_scan(self, scan):
        points = scan["progress_seconds_items"]
        self.assertEqual(points[0], [0, 0])
        self.assertEqual(points[-1], [scan["seconds"], scan["items"]])
        self.assertEqual(scan["items"], scan["directory_entries"] + scan["mft_entries"])
        self.assertEqual(scan["mft_entries"], 0)
        self.assertEqual(scan["scanner"], "directory")
        self.assertTrue(scan["pipeline"])
        for (t, count), (next_t, next_count) in zip(points, points[1:]):
            self.assertLessEqual(t, next_t)
            self.assertLessEqual(count, next_count)

    def test_paired_folder_comparisons_and_memory_costs(self):
        update = DATA["windows_update"]
        counts = {"journal": 6, "batches": 12, "queue": 6, "combined": 12, "current": 12}
        comparisons = {**update["comparisons"], "current": DATA["directory_info"]["comparison"]}
        self.assertEqual(set(comparisons), set(counts))
        for key, comparison in comparisons.items():
            self.assertEqual(comparison["scan_entries"], 77802)
            rows = comparison["samples"]
            self.assertEqual([s["build"] for s in rows], ["before", "after"])
            self.assertEqual(len(comparison["revisions"]), 2)
            for revision, s in zip(comparison["revisions"], rows):
                for mode in ("scan", "reindex"):
                    for metric in ("ms", "peak_mib", "write_bytes"):
                        values = s[f"{mode}_{metric}"]
                        self.assertEqual(len(values), counts[key])
                        self.assertTrue(all(0 < v < math.inf for v in values))
                self.assertIn(
                    f'| `{revision}` | {median(s["scan_ms"]):,.2f} ms | {median(s["reindex_ms"]):,.2f} ms | '
                    f'{median(s["scan_peak_mib"]):.2f} MiB | {median(s["reindex_peak_mib"]):.2f} MiB | '
                    f'{median(s["scan_write_bytes"])/2**20:.2f} MiB |', METHOD,
                )

    def test_combined_comparison_describes_each_pair_and_its_cost(self):
        comparison = DATA["directory_info"]["comparison"]
        before, after = comparison["samples"]
        pairs = list(zip(before["scan_ms"], after["scan_ms"], before["reindex_ms"], after["reindex_ms"]))
        faster = sum(new < old and new_repeat < old_repeat for old, new, old_repeat, new_repeat in pairs)
        self.assertIn(f"finished both tasks sooner in {faster} of {len(pairs)} pairs", DETAILS)
        for row in (before, after):
            self.assertIn(f'**{median(row["scan_write_bytes"])/2**20:.2f} MiB**', DETAILS)
            self.assertIn(f'**{median(row["scan_peak_mib"]):.2f} MiB**', DETAILS)

    def test_indexed_refresh_pairs_match_the_published_builds_and_times(self):
        data = json.loads((HERE / "windows-sync.json").read_text(encoding="utf-8"))
        self.assertEqual(len(data["revisions"]), 2)
        self.assertEqual([r["build"] for r in data["runs"]], [1, 2, 2, 1])
        for run in data["runs"]:
            report = dict(data, profile="release", samples_ms=run["samples_ms"])
            self.assertEqual(windows_changes.validate_live(report, "sync"), run["samples_ms"])
        for revision, series in zip(data["revisions"], charts.refresh_summary(data)):
            row = next(line for line in METHOD.splitlines() if line.startswith(f"| `{revision}`"))
            times = []
            for column in series:
                self.assertEqual(len(column), 24)
                times.extend([median(column), sorted(column)[22]])
            self.assertTrue(row.endswith("".join(f" {t:,.1f} ms |" for t in times)))

    def test_live_refresh_has_three_balanced_rounds_and_paired_timings(self):
        data = DATA["live"]
        self.assertEqual(len(data["revisions"]), 3)
        self.assertEqual([r["build"] for r in data["runs"]], [1, 2, 3, 2, 3, 1, 3, 1, 2])
        for run in data["runs"]:
            report = dict(data, mode="live", profile="release", samples_ms=run["samples_ms"])
            self.assertEqual(windows_changes.validate_live(report), run["samples_ms"])
        for revision, series in zip(data["revisions"], charts.refresh_summary(data)):
            self.assertIn(revision, METHOD)
            self.assertEqual(len(series), 2)
            for column in series:
                self.assertEqual(len(column), 36)
                self.assertIn(f"| {median(column):.1f} ms | {sorted(column)[34]:.1f} ms |", METHOD)

    def test_first_pass_uses_fresh_readers_and_totals_within_each_pass(self):
        data = DATA["folders"]
        self.assertEqual(data["page"], 100)
        self.assertEqual([run["build"] for run in data["runs"]], [1, 2, 2, 1, 2, 1, 1, 2])
        for i, run in enumerate(data["runs"]):
            self.assertEqual(len(run.get("pages_us", [])), 24 if i >= 4 else 0)
            for pages in run.get("pages_us", []):
                self.assertEqual(len(pages), math.ceil(data["cases"][1]["files"] / data["page"]))
                self.assertTrue(all(0 < us < math.inf for us in pages))
        self.assertEqual(len(data["revisions"]), 2)
        for build, (count, times, total) in enumerate(charts.page_summary(data), 1):
            passes = [p for r in data["runs"] if r["build"] == build for p in r.get("pages_us", [])]
            self.assertEqual(count, 48)
            totals = sorted(sum(p) / 1000 for p in passes)
            self.assertAlmostEqual(total, (totals[23] + totals[24]) / 2)
            self.assertEqual(times, [median(p[i] for p in passes) / 1000 for i in range(82)])
            values = [*times[:3], total, totals[45]]
            row = " | ".join(f"{time:.2f} ms" for time in values)
            self.assertIn(f'| `{data["revisions"][build - 1]}` | {row} |', METHOD)
            self.assertIn(f"**{total:.2f} ms**", DETAILS)

    def test_repeat_reads_cover_all_layouts_and_have_matching_size_captions(self):
        data = DATA["folders"]
        self.assertEqual(data["columns"], ["first_page", "indexed", "live", "direct", "indexed_size", "walk_size"])
        self.assertEqual([(c["files"], c["subfolders"]) for c in data["cases"]], [(16, 0), (8192, 0), (8192, 64)])
        for run in data["runs"]:
            self.assertEqual(len(run["samples_us"]), 3)
            for case in run["samples_us"]:
                self.assertEqual(len(case), 24)
                for sample in case:
                    self.assertEqual(len(sample), len(data["columns"]))
                    self.assertTrue(all(0 < us < math.inf for us in sample))
        for i, case in enumerate(data["cases"]):
            self.assertEqual(case["bytes"], sum(j % 251 + 1 for j in range(case["files"])))
            for build, revision in enumerate(data["revisions"], 1):
                rows = [s for r in data["runs"] if r["build"] == build for s in r["samples_us"][i]]
                self.assertEqual(len(rows), 96)
                medians = [median(column) / 1000 for column in zip(*rows)]
                cells = " | ".join(f"{ms:.3f}" for ms in medians)
                self.assertIn(f"| `{revision}` | {cells} |", METHOD)
                if build == 2 and case["files"] > data["page"]:
                    for ms in medians[-2:]:
                        self.assertIn(f"{ms:.2f} ms", DETAILS)

    def test_callback_rates_are_derived_from_measured_intervals(self):
        scroll = DATA["scroll"]
        rows = [dict(zip(scroll["columns"], row)) for row in scroll["runs"]]
        for mode in ("wheel", "indexed", "search"):
            runs = [r for r in rows if r["mode"] == mode]
            self.assertEqual(len(runs), 3)
            for run in runs:
                rate = 1000 * run["frames"] / run["duration_ms"]
                self.assertAlmostEqual(rate, run["render_fps"], delta=0.0001)
                self.assertLessEqual(run["median_ms"], run["p95_ms"])
                self.assertLessEqual(run["p95_ms"], run["worst_ms"])
            fps, interval, cpu = (
                median(r[field] for r in runs)
                for field in ("render_fps", "p95_ms", "scene_p95_ms")
            )
            self.assertIn(f"| {fps:.1f} | {interval:.2f} ms | {cpu:.2f} ms |", METHOD)
