"""Validate the everyday comparisons against the published callback times."""

import copy
import json
import math
from pathlib import Path
from statistics import median
import unittest
import xml.etree.ElementTree as ET

import daily_chart
from chart_common import BLUE, GOLD, MINT
from windows_fixture import TERMS


HERE = Path(__file__).parent
HISTORY = (HERE / "history.md").read_text(encoding="utf-8")
METHOD = (HERE / "windows.md").read_text(encoding="utf-8")
RELEASE = json.loads((HERE / "windows-release.json").read_text(encoding="utf-8"))


class DailyTasks(unittest.TestCase):
    def setUp(self):
        self.data = RELEASE["daily"]

    def test_equal_coverage_per_round(self):
        self.assertEqual(self.data["apps"], ["JFFI", "File Explorer", "Files 4.4"])
        self.assertEqual(self.data["labels"], 8)
        self.assertEqual(self.data["window_px"], [1236, 893])
        self.assertEqual(self.data["search_files"], 8201)
        self.assertEqual(len(self.data["rounds"]), 3)
        for i, block in enumerate(self.data["rounds"], 1):
            order = self.data["apps"]
            self.assertEqual(block["order"], order[i:] + order[:i])
            self.assertCountEqual([row[0] for row in block["search_ms"]], TERMS)
            sizes = [row[0] for row in block["folder_ms"]]
            self.assertEqual(len(sizes), 24)
            for start in range(0, 24, 3):
                self.assertCountEqual(sizes[start:start + 3], (100, 10000, 50000))
            self.assertTrue(all(a != b for a, b in zip(sizes, sizes[1:])))
            for row in block["search_ms"] + block["folder_ms"]:
                self.assertEqual(len(row), 4)
                self.assertTrue(all(0 < t < math.inf for t in row[1:]))

    def test_unindexed_control_repeats_the_same_folder_sequence(self):
        runs = self.data["unindexed_ms"]
        self.assertEqual(list(map(len, runs)), [24] * 3)
        for size in (100, 10000, 50000):
            times = sorted(t for block, samples in zip(self.data["rounds"], runs)
                           for row, t in zip(block["folder_ms"], samples) if row[0] == size)
            self.assertEqual(len(times), 24)
            self.assertTrue(all(0 < t < math.inf for t in times))
            self.assertIn(f"{median(times):,.1f} / {times[22]:,.1f}", METHOD)
            if size == 50000:
                self.assertIn(f"{median(times):,.1f} ms", HISTORY)

    def test_archive_uses_unrounded_medians(self):
        times = daily_chart.task_medians(self.data)
        small, large = times[100], times[50000]
        self.assertIn(f"{large[0] - small[0]:.2f} ms", HISTORY)
        for latency in large[:2]:
            self.assertIn(f"{large[2] / latency:.1f}× as long", HISTORY)

    def test_unindexed_control_must_be_complete_and_finite(self):
        for case in ("round", "missing", "extra", "zero", "infinite"):
            with self.subTest(case=case):
                data = copy.deepcopy(self.data)
                controls = data["unindexed_ms"]
                if case == "round":
                    controls.pop()
                elif case == "missing":
                    controls[0].pop()
                elif case == "extra":
                    controls[0].append(1)
                else:
                    controls[0][0] = 0 if case == "zero" else math.inf
                with self.assertRaises(ValueError):
                    daily_chart.chart(data)

    def test_time_saved_includes_all_measured_actions(self):
        rows = [r[1:] for run in self.data["rounds"] for r in run["search_ms"] + run["folder_ms"]]
        self.assertEqual(len(rows), 96)
        for times in zip(*rows):
            self.assertIn(f"{sum(times)/1000:.2f} s", METHOD)

    def test_incomplete_or_unpaired_runs_cannot_be_charted(self):
        for case in ("round", "app", "word", "count", "zero", "missing", "infinite"):
            with self.subTest(case=case):
                data = copy.deepcopy(self.data)
                run = data["rounds"][0]
                if case == "round":
                    data["rounds"].pop()
                elif case == "app":
                    run["order"].reverse()
                elif case == "word":
                    run["search_ms"][0][0] = run["search_ms"][1][0]
                elif case == "count":
                    run["folder_ms"].pop()
                elif case == "missing":
                    run["folder_ms"][0].pop()
                else:
                    run["search_ms"][0][1] = 0 if case == "zero" else math.inf
                with self.assertRaises(ValueError):
                    daily_chart.chart(data)
                with self.assertRaises(ValueError):
                    daily_chart.search_comparison(data)

    def test_search_chart_uses_each_capture_and_the_same_log_ruler(self):
        searches = [row[1:] for run in self.data["rounds"] for row in run["search_ms"]]
        columns = list(zip(*searches))
        typical, explorer, _ = map(median, columns)
        self.assertIn(f"{explorer / typical:.1f}× as long", HISTORY)
        for compact in (True, False):
            root = ET.fromstring(daily_chart.search_comparison(self.data, compact=compact))
            text = " ".join(node.text for node in root.iterfind(".//{*}text"))
            self.assertIn(f"{explorer - typical:.0f} ms", text)
            self.assertIn("Log", text)
            ticks = {int(t.text.replace(",", "")): float(t.get("x"))
                     for t in root.iterfind(".//{*}text[@text-anchor='middle']")}
            self.assertEqual(sorted(ticks), [20, 50, 100, 200, 500, 1000])

            def position(value):
                return ticks[20] + (ticks[1000] - ticks[20]) * math.log(value / 20, 50)

            for value, x in ticks.items():
                self.assertAlmostEqual(x, position(value), delta=0.001)
            for i, times in enumerate(columns):
                group = root.find(f".//{{*}}g[@id='search-{i}']")
                marks = group.findall(".//{*}path")
                self.assertEqual(len(marks), 24)
                for mark, time in zip(marks, times):
                    self.assertAlmostEqual(float(mark.get("d").split()[0][1:]), position(time), delta=0.001)
                dot = group.find("{*}circle")
                self.assertAlmostEqual(float(dot.get("cx")), position(median(times)), delta=0.001)
                for value in (median(times), sorted(times)[22]):
                    self.assertIn(f"{value:.1f} ms", [t.text for t in group.findall("{*}text")])
                    self.assertIn(f"{value:.1f}", HISTORY)

    def test_search_chart_handles_a_tie_or_a_faster_explorer(self):
        data = copy.deepcopy(self.data)
        for elapsed, summary in ((100, "within 1 ms"), (140, "40 ms more")):
            for run in data["rounds"]:
                for row in run["search_ms"]:
                    row[1:] = [elapsed, 100, 100]
            for compact in (True, False):
                chart = ET.fromstring(daily_chart.search_comparison(data, compact=compact))
                self.assertIn(summary, chart.find("{*}desc").text)
                self.assertNotIn("less", "".join(chart.itertext()))

    def test_one_zero_based_scale_across_tasks_with_correct_labels(self):
        for compact, width in ((True, 432), (False, 864)):
            svg = ET.fromstring(daily_chart.chart(self.data, compact=compact))
            self.assertEqual(svg.get("width"), str(width))
            maximum = max(max(times) for times in daily_chart.task_medians(self.data).values())
            for task in ("search", 100, 10000, 50000):
                key = "search_ms" if task == "search" else "folder_ms"
                rows = [r[1:] for block in self.data["rounds"] for r in block[key]
                        if task == "search" or r[0] == task]
                self.assertEqual(len(rows), 24)
                stats = [sorted(c) for c in zip(*rows)]
                values = list(map(median, stats))
                panel = svg.find(f".//{{*}}g[@id='task-{task}']")
                text = [t.text for t in panel.findall("{*}text")]
                rects = panel.findall("{*}rect")
                colors = [MINT, BLUE, GOLD]
                ratio = values[1] / values[0]
                self.assertIn(f"Explorer took {ratio:.1f}× as long", text)
                if task != "search":
                    control = [t for block, samples in zip(self.data["rounds"], self.data["unindexed_ms"])
                               for row, t in zip(block["folder_ms"], samples) if row[0] == task]
                    values.insert(1, median(control))
                    colors.insert(1, daily_chart.UNINDEXED)
                    self.assertIn("JFFI (no index)", text)
                self.assertEqual(len(rects), 2 * len(values))
                tracks, bars = rects[::2], rects[1::2]
                self.assertEqual(len({r.get("x") for r in rects}), 1)
                self.assertEqual(len({r.get("width") for r in tracks}), 1)
                self.assertEqual([r.get("fill") for r in bars], colors)
                span = float(tracks[0].get("width"))
                for bar, value in zip(bars, values):
                    self.assertAlmostEqual(float(bar.get("width")), value / maximum * span,
                                           delta=0.00051)
                    self.assertIn(f"{value:,.1f} ms", text)
                self.assertIn("Files suggestions" if task == "search" else "Files 4.4", text)
                self.assertIn(" | ".join(f"{median(col):,.1f} / {col[22]:,.1f}" for col in stats), METHOD)
                if task in ("search", 50000):
                    for value in values:
                        self.assertIn(f"{value:,.1f} ms", HISTORY)


if __name__ == "__main__":
    unittest.main()
