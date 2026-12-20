"""Check the Windows comparison harnesses without running apps on the CI worker."""

from collections import Counter
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import windows_everything as everything
import windows_listing as listing
import windows_navigation as nav


HERE = Path(__file__).parent


class Comparisons(unittest.TestCase):
    def test_schedule_balances_every_folder_and_avoids_adjacent_repeats(self):
        apps = list(nav.APPS)
        rows = list(nav.order(apps, 24))
        self.assertEqual(len(rows), 96)
        self.assertTrue(all(first[0] != second[0] for first, second in zip(rows, rows[1:])))
        for index in range(1, 5):
            for position in range(len(apps)):
                counts = Counter(seq[position] for size, seq in rows if size == index)
                self.assertEqual(counts, {name: 4 for name in apps})

    def test_navigation_checks_caption_process_and_focused_window(self):
        with patch.object(nav, "ui", create=True) as ui:
            ui.pid.return_value = 81
            ui.window_text.return_value = "Navigation — JFFI (Test profile)"
            ui.window_class.return_value = "Zed::Window"
            ui.user.IsIconic.return_value = False
            ui.focused_control.return_value = 44
            self.assertEqual(nav.check("indexed", 44, 81, "Navigation"), 44)
            with self.assertRaises(RuntimeError):
                nav.check("indexed", 44, 92, "Navigation")
            with self.assertRaises(RuntimeError):
                nav.check("indexed", 44, 81, "Notes")
            ui.window_text.return_value = "Navigation — JFFI"
            with self.assertRaises(RuntimeError):
                nav.check("indexed", 44, 81, "Navigation")
            ui.post.assert_not_called()

    def test_listing_rejects_an_undersized_fixture_before_launching_arke(self):
        with tempfile.TemporaryDirectory() as temp, patch("subprocess.run") as run:
            with self.assertRaises(ValueError):
                listing.arke(Path("arke.exe"), Path(temp))
            run.assert_not_called()

    def test_listing_validates_every_sample_and_swaps_the_first_app(self):
        report = {"items": 100000, "samples_us": [1.5] * 9}
        with patch("subprocess.run") as run:
            run.return_value.stdout = b"Live listing " + json.dumps(report).encode()
            self.assertEqual(listing.jffi("test", "."), [1.5] * 9)
            for bad in (dict(report, items=99999), dict(report, samples_us=[1] * 8),
                        dict(report, samples_us=[float("nan")] * 9)):
                run.return_value.stdout = b"Live listing " + json.dumps(bad).encode()
                with self.assertRaises(ValueError):
                    listing.jffi("test", ".")
        calls = []
        with (patch.object(listing, "jffi", side_effect=lambda *a: calls.append("j")),
              patch.object(listing, "arke", side_effect=lambda *a: calls.append("a"))):
            listing.compare(".", "test", "arke.exe", 4)
        self.assertEqual("".join(calls), "jaajjaaj")

    def test_everything_reply_requires_exact_count_sort_and_full_unicode_path(self):
        filename = "sample/Étude🌲.txt"
        data = filename.encode("utf-16-le")
        header = struct.pack("<8I", 1, 1, 0, 4, 1, 0, 28, len(data) // 2)
        reply = header + data + b"\0\0"
        self.assertEqual(everything.paths(reply, 101), (1, [Path(filename)]))
        for bad in (reply[:-1], struct.pack("<I", 8) + reply[4:],
                    reply[:16] + struct.pack("<I", 3) + reply[20:],
                    reply[:24] + b"\0" * 4 + reply[28:]):
            with self.assertRaises(ValueError):
                everything.paths(bad, 101)

    def test_indexed_queries_check_the_warmup_and_every_exact_path(self):
        expected = {"term": [Path("one.txt")]}
        reader = lambda term: (1, expected[term])
        for bad in ((0, expected["term"]), (1, [Path("two.txt")])):
            with self.assertRaises(RuntimeError):
                everything.paired([reader, lambda _: bad], expected, 2)
        rows = everything.paired([reader, reader], expected, 2)
        self.assertEqual([r[0] for r in rows], ["term", "term"])

class PublishedResults(unittest.TestCase):
    def setUp(self):
        self.home = (HERE.parents[1] / "README.md").read_text(encoding="utf-8")
        self.notes = (HERE / "comparison.md").read_text(encoding="utf-8")

    def read(self, name):
        return json.loads((HERE / f"windows-{name}.json").read_text(encoding="utf-8"))

    def test_both_window_experiments_use_the_complete_balanced_schedule(self):
        import comparison_chart as chart

        builds = []
        for suffix, rounds, focus in (("", 12, "foreground"), ("-background", 24, "background")):
            data = self.read("navigation" + suffix)
            self.assertEqual((data["focus"], data["rounds"], data["changed_at_0_95"]), (focus, rounds, 0))
            self.assertEqual(data["labels"], 8)
            builds.append([data[k] for k in ("jffi_exe_sha256", "jffi_engine_sha256", "arke_exe_sha256",
                                             "rustyfiles_zip_sha256", "explorer", "files")])
            stats = chart.statistics(data)
            for name in nav.APPS:
                row = "".join(f" | {v[name][0]:.1f} / {v[name][1]:.1f}" for v in stats.values()) + " |"
                self.assertIn(row, self.notes)
            for bad in (data["trials_ms"][:-1], data["trials_ms"][::-1]):
                with self.assertRaises(ValueError):
                    chart.statistics(dict(data, trials_ms=bad))
            data["trials_ms"][0][-1] = float("nan")
            with self.assertRaises(ValueError):
                chart.statistics(data)
        self.assertEqual(builds[0], builds[1])

    def test_navigation_charts_have_only_bar_rectangles_and_adapt_to_light_pages(self):
        import xml.etree.ElementTree as ET
        import comparison_chart as chart

        data = self.read("navigation")
        for compact in (True, False):
            root = ET.fromstring(chart.chart(data, compact=compact))
            self.assertEqual(len(root.findall(".//{*}rect")), 2 * len(nav.APPS))
            style = root.findtext(".//{*}style")
            self.assertIn("@media (prefers-color-scheme: light)", style)
            for attr in ("fill", "stroke"):
                colors = {node.get(attr) for node in root.iter() if attr in node.attrib}
                for color in colors:
                    self.assertIn(f'[{attr}="{color}"]', style)

    def test_readme_uses_unrounded_medians_and_bars_share_a_zero_baseline(self):
        import xml.etree.ElementTree as ET
        import comparison_chart as chart

        data = self.read("navigation")
        times = chart.statistics(data)[100000]
        indexed = times["indexed"][0]
        for app in ("explorer", "files", "arke"):
            self.assertIn(f"{times[app][0] / indexed:.1f}×", self.home)
        for compact in (True, False):
            file = "windows-navigation" + ("-compact" if compact else "") + ".svg"
            self.assertIn(f'"docs/benchmarks/{file}"', self.home)
            source = chart.chart(data, compact=compact)
            self.assertEqual((HERE / file).read_text(encoding="utf-8"), source)
            root = ET.fromstring(source)
            self.assertEqual(root.get("role"), "img")
            self.assertIn("foreground", root.findtext("{*}desc"))
            ratio = times["explorer"][0] / indexed
            self.assertIn(f"File Explorer took {ratio:.1f}× as long as indexed JFFI.",
                          [label.text for label in root.findall(".//{*}text")])
            baseline = set()
            scale = max(row[0] for row in times.values())
            for app, (mid, slow) in times.items():
                group = root.find(f".//{{*}}g[@id='open-{app}']")
                track, fill = group.findall("{*}rect")
                baseline.update((track.get("x"), fill.get("x")))
                ratio = float(fill.get("width")) / float(track.get("width"))
                self.assertAlmostEqual(ratio, mid / scale, delta=0.000002)
                self.assertIn(f"{mid:.1f} ms", self.home)
                self.assertIn(f"{slow:.1f} ms", "".join(group.itertext()))
            self.assertEqual(len(baseline), 1)

    def test_full_listing_uses_warm_group_medians(self):
        from statistics import median

        data = self.read("listing")
        self.assertEqual(data["items"], 100000)
        self.assertEqual([r["first"] for r in data["runs"]], ["jffi", "arke"] * 6)
        for row in data["runs"]:
            self.assertEqual(len(row["jffi_us"]), 9)
            self.assertTrue(all(0 < t < float("inf") for t in [*row["jffi_us"], row["arke_service_median_ms"]]))
        jffi = median(median(r["jffi_us"]) for r in data["runs"]) / 1000
        arke = median(r["arke_service_median_ms"] for r in data["runs"])
        self.assertIn(f"{jffi:.2f} ms in JFFI", self.notes)
        self.assertIn(f"{arke:.2f} ms in Arke", self.notes)

    def test_every_indexed_term_and_each_percentile(self):
        from statistics import median
        from windows_fixture import TERMS

        data = self.read("everything")
        self.assertEqual((data["limit"], data["paths_per_query"]), (101, 8))
        self.assertEqual([r["files"] for r in data["runs"]], [8201, 100000])
        for run in data["runs"]:
            self.assertEqual(run["columns"], ["term", "jffi_ns", "everything_ns"])
            samples = run["samples"]
            self.assertEqual(len(samples), 800)
            for i in range(0, 800, 16):
                self.assertCountEqual([row[0] for row in samples[i:i+16]], [*TERMS, *(t[2:] for t in TERMS)])
            for index, name in enumerate(("JFFI", "Everything"), 1):
                times = sorted(row[index] for row in samples)
                self.assertTrue(all(type(t) is int and t > 0 for t in times))
                values = " | ".join(f"{t/1e6:.3f} ms" for t in (median(times), times[759], times[791]))
                self.assertIn(f"| {run['files']:,} | {name} | 800 | {values} |", self.notes)
                if run["files"] == 100000:
                    self.assertIn(f"{median(times)/1e6:.3f} ms", self.home)
