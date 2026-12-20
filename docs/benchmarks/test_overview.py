"""Cross-check the benchmark archive against the published raw measurements."""

import json
import math
import sqlite3
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path
from statistics import median
from unittest.mock import patch

import first_page
import overview
import windows_drive as drive
import windows_frames as frames
from test_publication import HERE, MAC, MAC_UPDATE, METHOD, labels

HISTORY = (HERE / "history.md").read_text(encoding="utf-8")
CAPTURE = json.loads((HERE / "windows-drive.json").read_text(encoding="utf-8"))
LATEST = json.loads((HERE / "windows-queries.json").read_text(encoding="utf-8"))
RELEASE = json.loads((HERE / "windows-release.json").read_text(encoding="utf-8"))


class Overview(unittest.TestCase):
    def test_responsive_graphs_with_equal_descriptions(self):
        graphs = dict(overview.overview_charts(MAC, RELEASE, MAC_UPDATE))
        self.assertEqual(len(graphs), 18)
        section = HISTORY.split("## Benchmarks\n")[1].split("\n## ")[0]
        self.assertEqual(section.count("<picture>"), 9)
        for name, svg in graphs.items():
            self.assertEqual((HERE / f"{name}.svg").read_text(encoding="utf-8"), svg)
            attr = "srcset" if name.endswith("-compact") else "src"
            self.assertIn(f'{attr}="{name}.svg"', HISTORY)
            root = ET.fromstring(svg)
            self.assertEqual(root.get("role"), "img")
            for tag in ("title", "desc"):
                key = "{http://www.w3.org/2000/svg}" + tag
                self.assertTrue(root.findtext(key))
                full = ET.fromstring(graphs[name.removesuffix("-compact")])
                self.assertEqual(root.findtext(key), full.findtext(key))

    def assert_columns(self, chart, panel, measurements, displays):
        for suffix in ("", "-compact"):
            tree = ET.parse(HERE / f"{chart}-overview{suffix}.svg")
            group = tree.find(f".//{{*}}g[@id='{panel}']")
            self.assertIsNotNone(group)
            text = [elem.text for elem in group.findall("{*}text")]
            bars = group.findall("{*}rect")
            self.assertEqual(len(bars), len(measurements))
            heights = [float(b.get("height")) for b in bars]
            self.assertEqual(len(set(b.get("width") for b in bars)), 1)
            self.assertTrue(all(b.get("width") for b in bars))
            baseline = float(bars[0].get("y")) + heights[0]
            for i, t in enumerate(measurements):
                self.assertIn(displays[i], text)
                self.assertAlmostEqual(float(bars[i].get("y")) + heights[i], baseline)
                self.assertAlmostEqual(heights[i] / max(heights), t / max(measurements), places=6)
                if i:
                    self.assertLess(float(bars[i-1].get("x")) + float(bars[i-1].get("width")),
                                    float(bars[i].get("x")))
            if chart == "refresh":
                self.assertEqual([b.get("fill") for b in bars], [overview.MINT, overview.BLUE] * 2)
            elif panel == "first-scans" or chart in ("mac-index", "mac-first", "mac-pages", "mac-sequence"):
                self.assertEqual([b.get("fill") for b in bars], [overview.BLUE, overview.MINT] * (len(bars) // 2))

    def test_first_pages_match_the_published_measurements(self):
        data = MAC_UPDATE["first_page"]
        method = (HERE / "README.md").read_text(encoding="utf-8")
        self.assertIn(f'{data["snapshot_entries"]:,} entries', method)
        self.assertEqual(tuple(data["columns"]), first_page.TERMS)
        self.assertEqual(data["results_per_query"], [101] * 16)
        runs = [data[key] for key in ("before_ms", "after_ms")]
        for group in runs:
            self.assertEqual(len(group), 20)
            for row in group:
                self.assertEqual(len(row), 16)
                self.assertTrue(all(v > 0 and math.isfinite(v) for v in row))
        for key, section in (("words", slice(8)), ("names", slice(8, None)), ("all", slice(None))):
            samples = [sorted(t for row in group for t in row[section]) for group in runs]
            times = [median(v) for v in samples] + [v[math.ceil(0.95 * len(v)) - 1] for v in samples]
            if key != "all":
                self.assert_columns("mac-first", key, times, [f"{t:.2f} ms" for t in times])
            self.assertIn(f"| {len(samples[0])} | {times[0]:.4f} ms | {times[1]:.4f} ms | "
                          f"{times[2]:.3f} ms | {times[3]:.3f} ms | {max(samples[0]):.3f} ms | "
                          f"{max(samples[1]):.3f} ms |", method)

    def test_adjacent_panels_share_the_scale_or_name_the_ranges(self):
        for name, _, panels, _ in overview.mac_panels(MAC_UPDATE):
            if name == "mac-pages":
                for panel in panels:
                    self.assertIn(f"0–{panel.ceiling:,} ms", panel.note)
            else:
                self.assertEqual(panels[0].ceiling, panels[1].ceiling)
                self.assertEqual(panels[0].ceiling, max(c.value for p in panels for c in p.columns))

    def test_mac_scan_and_search_charts_use_complete_paired_measurements(self):
        for key, tree in MAC_UPDATE["trees"].items():
            builds = tree["samples"]
            self.assertEqual([s["build"] for s in builds], ["before", "after"])
            for build in builds:
                for field in ("scan_ms", "reindex_ms", "scan_peak_mib", "reindex_peak_mib"):
                    self.assertEqual(len(build[field]), 8)
                    self.assertTrue(all(v > 0 and math.isfinite(v) for v in build[field]))
            times = [median(s[k]) / 1000 for k in ("scan_ms", "reindex_ms") for s in builds]
            self.assert_columns("mac-index", key, times, [f"{t:.2f} s" for t in times])
            self.assertIn(f'{tree["scan_entries"]:,} entries', HISTORY)
        sdk = MAC_UPDATE["trees"]["sdk"]
        for key in ("deep", "deep_18k"):
            self.assertEqual(sdk["rows"][key], 101)
            samples = [sorted(s[key + "_ms"]) for s in sdk["samples"]]
            self.assertEqual(list(map(len, samples)), [40, 40])
            times = [median(v) for v in samples] + [v[37] for v in samples]
            self.assert_columns("mac-pages", key, times, [f"{t:,.1f} ms" for t in times])
        sequence = sdk["sequence"]
        self.assertEqual(sequence["limit"], 101)
        self.assertEqual(sequence["offsets"], [100000, 100101, 100202, 100303, 100404])
        runs = [sequence[key] for key in ("before_ms", "after_ms")]
        self.assertEqual(list(map(len, runs)), [8, 8])
        for group in runs:
            for run in group:
                self.assertEqual(len(run), 5)
                self.assertTrue(all(v > 0 and math.isfinite(v) for v in run))
        for key, count in (("jump", 1), ("sequence", 5)):
            seconds = [median(sum(run[:count]) for run in group) / 1000 for group in runs]
            self.assert_columns("mac-sequence", key, seconds, [f"{t:.2f} s" for t in seconds])
        search = MAC_UPDATE["search_ms"]
        self.assertEqual(search["excluded"], [0, 0])
        self.assertEqual(list(map(len, search["runs"])), [40, 40])

    def test_mac_panels_refuse_a_short_page_or_unpaired_run(self):
        for case in ("missing", "short", "incomplete", "repeated", "first", "mismatched"):
            data = json.loads(json.dumps(MAC_UPDATE))
            if case == "first":
                data["first_page"]["results_per_query"][0] -= 1
            elif case == "mismatched":
                data["first_page"]["after_ms"][-1].pop()
            elif case == "missing":
                data["trees"]["frameworks"]["samples"][1]["scan_ms"].pop()
            elif case == "short":
                data["trees"]["sdk"]["rows"]["deep_18k"] = 0
            elif case == "incomplete":
                data["trees"]["sdk"]["sequence"]["before_ms"][0].pop()
            else:
                data["trees"]["sdk"]["sequence"]["offsets"][1] = 100000
            with self.assertRaises(ValueError):
                overview.mac_panels(data)

    def test_medians_coverage_and_scales(self):
        windows = RELEASE["search"]
        win_rows = [row for run in windows["runs"] for row in run["samples_ms"]]
        mac = MAC_UPDATE["search_ms"]
        mac_rows = [row for run in mac["runs"] for row in run]
        for platform, source, samples, columns, digits in (
            ("windows", windows, win_rows, ["JFFI drive", "Windows Search prefix", "Directory.EnumerateFiles"], 2),
            ("macos", mac, mac_rows, ["JFFI", "mdfind", "fd"], 1),
        ):
            times = [median(row[source["columns"].index(key)] for row in samples) for key in columns]
            self.assert_columns("search", f"{platform}-lookup", times, [f"{t:.{digits}f} ms" for t in times])
            self.assertIn(f"{1-times[0]/times[1]:.0%} less time", HISTORY)

        batches = [b for r in RELEASE["new_files"] for b in r["batches"]]
        self.assertEqual(len(batches), 12)
        times = [median(r[k] for r in batches) for k in ("JFFI", "Windows Search prefix")]
        self.assert_columns("search", "windows-new-files", times, [f"{t:,.0f} ms" for t in times])
        for t in times:
            self.assertIn(f"{t:,.0f} ms", METHOD)
        found = [sum(MAC["coverage"]["results"][a]) for a in ("JFFI", "Finder", "Raycast")]
        self.assert_columns("search", "macos-coverage", found, [f"{v} of 8" for v in found])
        for suffix in ("", "-compact"):
            text = " ".join(labels("search-overview" + suffix))
            self.assertIn("After saving · checked every 250 ms", text)
            self.assertIn(f"{len(win_rows)} searches per tool · excludes startup", text)
            self.assertIn(f"{len(mac_rows)} searches per tool · includes startup", text)

    def test_refresh_groups_cover_all_batches_on_one_scale(self):
        for name, mode in [("indexed", "sync"), ("unindexed", "live")]:
            times = []
            runs = RELEASE["refresh"][mode]
            self.assertEqual(list(map(len, runs)), [12] * 3)
            for action in (0, 1):
                values = sorted(row[action] for run in runs for row in run)
                self.assertTrue(all(0 < t < 8000 for t in values))
                times.extend([median(values), values[34]])
            self.assert_columns("refresh", name, times, [f"{t:.1f} ms" for t in times])
            self.assertIn("".join(f" {t:.1f} ms |" for t in times), METHOD)
        for suffix in ("", "-compact"):
            tree = ET.parse(HERE / f"refresh-overview{suffix}.svg")
            scales = []
            for name, mode in [("indexed", "sync"), ("unindexed", "live")]:
                first = tree.find(f".//{{*}}g[@id='{name}']/{{*}}rect")
                typical = median(r[0] for run in RELEASE["refresh"][mode] for r in run)
                scales.append(float(first.get("height")) / typical)
            self.assertAlmostEqual(*scales, places=6)

    def test_timeouts_or_short_runs_do_not_count_as_successful_file_updates(self):
        for invalid in (None, float("nan"), 12001, True):
            runs = json.loads(json.dumps(RELEASE["new_files"]))
            runs[0]["batches"][0]["JFFI"] = invalid
            with self.assertRaises(ValueError):
                overview.new_file_panel(runs)
        with self.assertRaises(ValueError):
            overview.new_file_panel(RELEASE["new_files"][:2])

    def test_scan_time_range_and_estimate(self):
        scans = RELEASE["scans"]
        self.assertEqual(len(scans), 3)
        times = []
        for scan in scans:
            self.assertGreater(scan["first_batch_ms"], 0)
            for r in (scan, scan["reindex"]):
                times.append(r["seconds"])
                self.assertEqual(r["progress_seconds_items"][-1], [r["seconds"], r["items"]])
                self.assertEqual(r["scanner"], "directory")
                self.assertEqual(r["directory_entries"], r["items"])
                self.assertEqual(r["mft_entries"], 0)
                self.assertIn(f'{r["seconds"]:.3f} s', METHOD)
                self.assertIn(f'{r["items"]:,}', METHOD)
        self.assert_columns("drive", "first-scans", times, [f"{t:.1f} s" for t in times])
        for suffix in ("", "-compact"):
            self.assertIn(f"{median(times[::2]):.0f} s", labels("drive-overview" + suffix))
        self.assertIn(f"**{median(times[::2]):.1f} s**", HISTORY)
        self.assertIn(f"**{median(times[1::2]):.1f} s**", HISTORY)
        estimates = [5e6 * s["seconds"] / s["items"] for s in scans]
        self.assertIn(f"{min(estimates):.0f}–{max(estimates):.0f} seconds", METHOD)
        elevated = RELEASE["elevated"]
        self.assertEqual(elevated["scanner"], "mft")
        self.assertEqual(elevated["items"], elevated["mft_entries"] + elevated["directory_entries"])
        for expected in [f'{elevated["items"]:,}', f'{elevated["seconds"]:.1f} s', f'{elevated["skips"]} skips']:
            self.assertIn(expected, HISTORY)
        mac = MAC["initial_scan"]
        minutes, seconds = divmod(round(mac["seconds"]), 60)
        self.assertIn(f'{mac["items"]/1e6:.2f} million entries in **{minutes} min {seconds} s**', HISTORY)

    def test_search_summary_pools_both_processes(self):
        data = CAPTURE["search"]
        self.assertEqual(data["columns"], list(drive.TERMS))
        self.assertEqual(data["results_per_query"], [8] * 8 + [101] * 8)
        self.assertEqual([len(run) for run in data["runs_ms"]], [10, 10])
        rows = [r for run in data["runs_ms"] for r in run]
        self.assertTrue(all(len(row) == len(drive.TERMS) for row in rows))
        for columns in (slice(8), slice(8, None), slice(None)):
            values = sorted(t for row in rows for t in row[columns])
            self.assertTrue(all(0 < t < math.inf for t in values))
            p95 = values[math.ceil(len(values) * .95) - 1]
            self.assertIn(f"| {len(values)} | {median(values):.2f} ms | {p95:.2f} ms | {max(values):.3f} ms |", METHOD)
        self.assertLess(max(values), 8)

    def test_paired_search_summary_reuses_the_scanned_database(self):
        pair = LATEST["drive"]
        self.assertEqual(LATEST["before"], CAPTURE["jffi"])
        self.assertEqual(pair["columns"], CAPTURE["search"]["columns"])
        self.assertEqual(pair["results_per_query"], CAPTURE["search"]["results_per_query"])
        for phase in ("before_ms", "runs_ms"):
            self.assertEqual([len(run) for run in pair[phase]], [10, 10])
            rows = [r for run in pair[phase] for r in run]
            self.assertTrue(all(len(row) == len(drive.TERMS) for row in rows))
            for columns in (slice(8), slice(8, None), slice(None)):
                values = sorted(t for row in rows for t in row[columns])
                self.assertTrue(all(0 < t < math.inf for t in values))
                p95 = values[math.ceil(len(values) * .95) - 1]
                self.assertIn(f"| {median(values):.2f} ms | {p95:.2f} ms | {max(values):.3f} ms |", METHOD)

    def test_current_lookup_on_the_third_reindexed_snapshot(self):
        drive_data = RELEASE["drive"]
        self.assertEqual(drive_data["scan"], 3)
        self.assertEqual(drive_data["columns"], list(drive.TERMS))
        self.assertEqual(drive_data["results_per_query"], [8] * 8 + [101] * 8)
        self.assertEqual(list(map(len, drive_data["runs_ms"])), [10, 10])
        rows = [r for run in drive_data["runs_ms"] for r in run]
        self.assertTrue(all(len(r) == 16 for r in rows))
        for selection in (slice(8), slice(8, None), slice(None)):
            values = sorted(v for r in rows for v in r[selection])
            self.assertTrue(all(0 < t < math.inf for t in values))
            p95 = values[math.ceil(0.95 * len(values)) - 1]
            self.assertIn(f"| {len(values)} | {median(values):.2f} ms | {p95:.2f} ms | {max(values):.2f} ms |", METHOD)
        times = [median(values), p95, max(values)]
        self.assert_columns("drive", "drive-search", times, [f"{t:.2f} ms" for t in times])
        for value in times:
            self.assertIn(f"{value:.2f} ms", HISTORY)

    def test_drive_charts_keep_elevation_separate_and_reject_truncated_runs(self):
        for key in ("elevation", "truncated"):
            release = json.loads(json.dumps(RELEASE))
            if key == "elevation":
                release["scans"][0] = release["elevated"]
            else:
                release["scans"][0]["reindex"]["progress_seconds_items"].pop()
            with self.assertRaises(ValueError):
                overview.drive_panels(release)
        with self.assertRaises(ValueError):
            overview.refresh_panel("indexed", "Folder", RELEASE["refresh"]["sync"][:-1])

    def test_input_summary_includes_every_edit_across_fresh_windows(self):
        data = RELEASE["input"]
        self.assertEqual(data["indexed_entries"], 8214)
        self.assertEqual(data["results_per_edit"], drive.fixture.GROUPS)
        self.assertEqual(data["columns"], list(drive.fixture.TERMS))
        self.assertEqual([len(run) for run in data["runs_ms"]], [10, 10, 10])
        rows = [r for run in data["runs_ms"] for r in run]
        self.assertTrue(all(len(r) == len(data["columns"]) for r in rows))
        values = sorted(t for row in rows for t in row)
        self.assertTrue(all(0 < t < 8000 for t in values))
        p95 = values[math.ceil(0.95 * len(values)) - 1]
        self.assertIn(f"| {len(values)} | {median(values):.2f} ms | {p95:.2f} ms | "
                      f"{max(values):.2f} ms | {sum(t < 10 for t in values)} |", METHOD)
        self.assertIn(f"**{median(values):.2f} ms**", HISTORY)
        self.assertIn(RELEASE["jffi"], METHOD)

    def test_current_folder_reader_results(self):
        reads = RELEASE["folder_reads"]
        self.assertEqual(reads["page"], 100)
        self.assertEqual([(c["files"], c["subfolders"]) for c in reads["cases"]],
                         [(16, 0), (8192, 0), (8192, 64)])
        for case in reads["cases"]:
            rows = case["samples_us"]
            self.assertEqual(len(rows), 24)
            self.assertTrue(all(len(r) == 6 and all(0 < t < math.inf for t in r) for r in rows))
            self.assertIn("".join(f" {median(c)/1000:.3f} |" for c in zip(*rows)), METHOD)
        pages = reads["cases"][1]["pages_us"]
        self.assertEqual(list(map(len, pages)), [82] * 24)
        totals = sorted(sum(p) for p in pages)
        for t in (median(p[0] for p in pages), median(totals), totals[22]):
            self.assertIn(f"**{t/1000:.2f} ms**", METHOD)

    def test_platform_lookup_repeats_and_labels(self):
        latest = RELEASE["search"]
        self.assertEqual([run["scan"] for run in latest["runs"]], [1, 2])
        for scan, run in zip(RELEASE["scans"], latest["runs"]):
            for record in (scan, scan["reindex"]):
                self.assertEqual(record["progress_seconds_items"][-1], [record["seconds"], record["items"]])
                self.assertIn(f'{record["seconds"]:.3f} s', METHOD)
            terms = [v[0] for v in run["samples_ms"]]
            self.assertEqual(sorted(terms), sorted(drive.fixture.TERMS * 10))
        for i in range(1, len(latest["columns"])):
            times = sorted(s[i] for run in latest["runs"] for s in run["samples_ms"])
            self.assertTrue(all(0 < t < math.inf for t in times))
            self.assertIn(f"| {median(times):.2f} ms | {times[151]:.2f} ms |", METHOD)

    def test_global_lookup_has_no_scope_and_checks_rank(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp).resolve() / "index.sqlite"
            connection = sqlite3.connect(path)
            try:
                connection.execute("CREATE TABLE entries (id INTEGER PRIMARY KEY, name TEXT)")
                connection.executemany("INSERT INTO entries VALUES (?,?)", [
                    (1, "infix-test"), (2, "TEST.txt"), (3, "test"), (4, "other"),
                ])
                connection.commit()
            finally:
                connection.close()
            self.assertEqual(drive.reference(path, ["test"]), {"test": [3, 2, 1]})
            rows = [{"id": 3, "name": "test", "trail": [{"name": "folder"}]}]
            with patch.object(drive.windows, "request", return_value=json.dumps(rows)) as send:
                self.assertEqual(drive.lookup(None, path.parent, "test"), ([3], [path.parent / "folder/test"]))
            self.assertEqual(json.loads(send.call_args.args[1]), {"term": "test", "page": {"offset": 0, "limit": 101}})


class DisplayedFrames(unittest.TestCase):
    def test_readme_scrolling_rates_match_the_recorded_builds(self):
        home = (HERE.parents[1] / "README.md").read_text(encoding="utf-8")
        home = home.split("### Scrolling above 300 FPS\n")[1].split("\n## ")[0]
        earlier = RELEASE["previous_ui"]["display"]
        later = RELEASE["display"]
        for key in ("tool", "gpu", "resolution", "refresh_hz", "sample_seconds"):
            self.assertEqual(earlier[key], later[key])
        self.assertIn(f'{earlier["refresh_hz"]} Hz', home)
        self.assertIn(earlier["gpu"].removeprefix("AMD "), home)
        for data, mode in ((earlier, "indexed"), (later, "indexed"), (later, "search")):
            runs = [r for r in data["runs"] if r["mode"] == mode]
            self.assertEqual(len(runs), 3)
            self.assertEqual({r["fixture_rows"] for r in runs}, {3000})
            self.assertEqual({len(r["displayed_per_second"]) for r in runs}, {data["sample_seconds"]})
            rates = [sum(r["displayed_per_second"]) / data["sample_seconds"] for r in runs]
            if data is earlier:
                self.assertGreater(min(rates), 300)
                self.assertIn(f"{rates[0]:.1f}, {rates[1]:.1f} and {rates[2]:.1f} displayed FPS", METHOD)
                self.assertIn(f"**{median(rates):.1f} FPS**", METHOD)
                self.assertIn(f"**{median(rates):.1f} displayed FPS**", home)
            else:
                self.assertIn(f"**{median(rates):.1f} FPS**", home)
                self.assertIn(f'at most {max(r["max_visible_rows"] for r in runs)} rows', home)
                self.assertIn(f'at most {max(r["peak_resident_rows"] for r in runs)} of the 3,000', home)

    def test_rates_from_one_second_counts(self):
        data = RELEASE["display"]
        self.assertEqual(data["sample_seconds"], frames.SECONDS)
        self.assertEqual(data["warmup_seconds"], frames.WARMUP)
        self.assertIn(f'{data["refresh_hz"]} Hz', HISTORY)
        modes = frames.MODES
        self.assertEqual([r["mode"] for r in data["runs"]],
                         [m for i in range(len(modes)) for m in modes[i:] + modes[:i]])
        for mode in modes:
            rates = []
            for run in data["runs"]:
                if run["mode"] != mode:
                    continue
                bins = run["displayed_per_second"]
                self.assertEqual(len(bins), frames.SECONDS)
                self.assertTrue(all(0 < n <= data["refresh_hz"] + 1 for n in bins))
                self.assertLess(sum(bins), run["trace_displayed"])
                self.assertEqual(run["stalled_steps"], 0)
                rates.append(sum(bins) / frames.SECONDS)
            self.assertIn("| " + " | ".join(f"{r:.1f}" for r in rates + [median(rates)]) + " |", METHOD)
            if mode == "search":
                self.assertIn(f"**{median(rates):.0f} FPS**", HISTORY)
                for suffix in ("", "-compact"):
                    self.assertIn(f"{median(rates):.0f} FPS", labels("drive-overview" + suffix))

    def test_published_scrolling_bounds_use_every_run_and_batch(self):
        data = RELEASE["display"]
        self.assertIn(data["jffi"], METHOD)
        self.assertEqual(data["jffi"], RELEASE["input"]["jffi"])
        self.assertEqual(data["jffi"], RELEASE["jffi"])
        for section in ("previous_ui", "elevated"):
            self.assertNotEqual(RELEASE[section]["jffi"], RELEASE["jffi"])
            self.assertIn(f"`{RELEASE[section]['jffi']}`", METHOD)
        for mode in ("indexed", "search"):
            runs = [r for r in data["runs"] if r["mode"] == mode]
            peak = max(r["peak_resident_rows"] for r in runs)
            visible = max(r["max_visible_rows"] for r in runs)
            self.assertLessEqual(peak, 900)
            final = sorted(set(r["final_resident_rows"] for r in runs))
            for r in runs:
                self.assertLessEqual(r["max_visible_rows"], r["final_resident_rows"])
                self.assertLessEqual(r["final_resident_rows"], r["peak_resident_rows"])
                self.assertGreater(r["distance_px"], 37480)
                self.assertEqual(len(r["page_ms"]), 12)
            pages = [t for run in runs for t in run["page_ms"]]
            self.assertIn(f"| {peak} | {'–'.join(map(str, final))} | "
                          f"{median(pages):.2f} ms | {max(pages):.2f} ms |", METHOD)
            if mode == "search":
                self.assertIn(f"up to {visible} rows", HISTORY)
                self.assertIn(f"at most {peak}", HISTORY)
                self.assertIn(f"**{median(pages):.2f} ms**", HISTORY)

    @staticmethod
    def scroll_report():
        return dict(mode="search", viewport="1120 × 716", profile="release", fixture_rows=3000,
                    rows=410, peak_resident_rows=600, max_visible_rows=23, distance_px=37123.254,
                    stalled_wheel_steps=0, frames=2100, duration_ms=8000, page_ms=[0.35, 1.2])

    def test_scrolling_counts_keep_visibility_distinct_from_the_buffer(self):
        report = self.scroll_report()
        rows = frames.scroll_counts(report, "search")
        self.assertEqual(rows["fixture_rows"], 3000)
        self.assertEqual(rows["max_visible_rows"], 23)
        self.assertEqual(rows["peak_resident_rows"], 600)
        self.assertEqual(rows["final_resident_rows"], 410)
        self.assertEqual(rows["page_ms"], [0.35, 1.2])
        self.assertEqual(rows["distance_px"], 37123.25)
        # Keep poor but valid runs in the sample.
        report.update(stalled_wheel_steps=1, peak_resident_rows=3000)
        self.assertEqual(frames.scroll_counts(report, "search")["stalled_steps"], 1)
        report.update(mode="wheel", fixture_rows=10000, peak_resident_rows=10000, rows=10000, page_ms=[])
        self.assertEqual(frames.scroll_counts(report, "wheel")["final_resident_rows"], 10000)

    def test_scrolling_rejects_missing_work_and_inconsistent_counts(self):
        for changed in ({"mode": "wheel"}, {"profile": "debug"}, {"duration_ms": 6000},
                        {"distance_px": float("nan")}, {"distance_px": 1200}, {"fixture_rows": 500},
                        {"rows": 701}, {"max_visible_rows": 0}, {"peak_resident_rows": 12},
                        {"stalled_wheel_steps": -1}, {"page_ms": []}, {"page_ms": [float("inf")]}):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                frames.scroll_counts({**self.scroll_report(), **changed}, "search")

    @staticmethod
    def trace():
        return [
            dict(ProcessID="5", Application="jffi.exe", SwapChainAddress="1", Runtime="DXGI",
                 TimeInSeconds=str(at), Dropped="0", msUntilDisplayed="250")
            for at in (0, 1.25, 1.75, 2.25, 7.24, 7.25, 9)
        ]

    def test_counts_display_time_in_half_open_window_and_skips_drops(self):
        trace = self.trace()
        trace[2].update(Dropped="1", msUntilDisplayed="NA")
        result = frames.displayed(trace, 5)
        self.assertEqual(result["displayed_per_second"], [1, 1, 0, 0, 0, 1])
        self.assertEqual((result["trace_displayed"], result["trace_dropped"]), (6, 1))

    def test_historical_frames_require_an_explicit_matching_executable(self):
        trace = self.trace()
        for row in trace:
            row["Application"] = "phlr.exe"
        with self.assertRaises(ValueError):
            frames.displayed(trace, 5)
        self.assertEqual(frames.displayed(trace, 5, "phlr.exe"), frames.displayed(self.trace(), 5))

    def test_rejects_mixed_incomplete_and_out_of_order_traces(self):
        for changed in ({"ProcessID": "7"}, {"Application": "another.exe"}, {"SwapChainAddress": "2"},
                        {"Runtime": "other"}, {"msUntilDisplayed": "nan"}, {"TimeInSeconds": "inf"},
                        {"msUntilDisplayed": "5000"}, {"Dropped": "unknown"}):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                trace = self.trace()
                trace[2].update(changed)
                frames.displayed(trace, 5)
        with self.assertRaises(ValueError):
            frames.displayed(self.trace()[:-1], 5)
