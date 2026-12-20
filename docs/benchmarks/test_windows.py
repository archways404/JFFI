"""Exercise the Windows benchmark guards on disposable data only."""

import json
import os
import sqlite3
import sys
import tempfile
import unittest
from contextlib import closing
from io import BytesIO
from pathlib import Path
from unittest.mock import Mock, patch

import compare
import windows
import windows_changes as changes
import windows_filtered as filtered
import windows_fixture as fixture
import windows_pages as pages

if "JFFI_TEST_ENGINE" in os.environ:
    windows.ENGINE = Path(os.environ["JFFI_TEST_ENGINE"]).resolve(strict=True)


class Benchmarks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.temp = Path(tmp.name)

    def test_filtered_reference_applies_bounds_before_paging(self):
        db = self.temp / "drive.sqlite"
        with closing(sqlite3.connect(db)) as connection:
            connection.executescript("""
                CREATE TABLE roots(online INTEGER);
                INSERT INTO roots VALUES(1);
                CREATE TABLE entries(id INTEGER PRIMARY KEY, name TEXT, extension TEXT,
                                     kind TEXT, size INTEGER, modified_ms INTEGER);
                INSERT INTO entries VALUES
                    (1,'prefix-report.txt','txt','file',128,15),
                    (2,'REPORT.txt','txt','file',128,16),
                    (3,'report.txt','txt','file',500,15),
                    (4,'REPORT.txt','txt','file',127,20),
                    (5,'report.txt','txt','file',129,14),
                    (6,'report.txt','txt','directory',129,17),
                    (7,'report.txt.bak','bak','file',129,17);
            """)
        query = {"term": "report", "extension": "txt", "minSize": 128,
                 "maxSize": 500, "modifiedFrom": 15}
        queries = [dict(query, page={"offset": i, "limit": 1}) for i in range(3)]
        self.assertEqual(filtered.reference(db, queries), [[2], [1], []])

    def test_filtered_pairs_require_matching_rows_and_publish_only_predefined_terms(self):
        query = next(filtered.cases())
        db = self.temp / "drive.sqlite"
        db.touch()
        answer = b'[{"id":42,"name":"private"}]'
        with patch.object(windows, "reader_snapshot", return_value=db), \
                patch.object(filtered, "cases", return_value=[query]), \
                patch.object(filtered, "reference", return_value=[[42]]), \
                patch.object(windows, "worker"), patch.object(windows, "request") as send:
            send.return_value = answer
            report = filtered.compare("before", "after", db)
            self.assertEqual(send.call_count, (filtered.ROUNDS + 1) * 2)
            self.assertEqual(report["columns"], [query])
            self.assertNotIn("private", json.dumps(report))
            for label in ("before_us", "after_us"):
                self.assertEqual([len(s) for s in report[label]], [1] * filtered.ROUNDS)
            for wrong in (b'[]', b'[{"id":42,"name":"different"}]', b'{"error":"failure"}'):
                send.side_effect = [answer, wrong]
                with self.assertRaises(RuntimeError):
                    filtered.compare("before", "after", db)

    def test_comparison_upgrades_only_the_copy_and_includes_pending_wal_pages(self):
        db = self.temp / "baseline.sqlite"

        def initialize(command, **kwargs):
            self.assertEqual(command[:2], ["current", "init"])
            with closing(sqlite3.connect(command[2])) as connection:
                connection.execute("PRAGMA user_version=11")

        with closing(sqlite3.connect(db, isolation_level=None)) as source, \
                patch.object(windows.subprocess, "run", side_effect=initialize):
            source.executescript("""
                PRAGMA journal_mode=WAL;
                PRAGMA user_version=10;
                CREATE TABLE entries(id INTEGER PRIMARY KEY);
                INSERT INTO entries VALUES (42);
            """)
            copy = windows.reader_snapshot("current", db)
            self.assertNotEqual(copy, db)
            self.assertEqual(source.execute("PRAGMA user_version").fetchone(), (10,))
            with closing(sqlite3.connect(copy)) as target:
                self.assertEqual(target.execute("PRAGMA user_version").fetchone(), (11,))
                self.assertEqual(target.execute("SELECT id FROM entries").fetchall(), [(42,)])
            with self.assertRaises(FileExistsError):
                windows.reader_snapshot("current", db)

    def test_comparison_reuses_the_snapshot_only_when_versions_match(self):
        def initialize(command, **kwargs):
            with closing(sqlite3.connect(command[2])) as connection:
                connection.execute("PRAGMA user_version=10")

        with patch.object(windows.subprocess, "run", side_effect=initialize):
            for version in (10, 11):
                db = self.temp / str(version) / "baseline.sqlite"
                db.parent.mkdir()
                with closing(sqlite3.connect(db)) as source:
                    source.execute(f"PRAGMA user_version={version}")
                if version == 10:
                    self.assertEqual(windows.reader_snapshot("current", db), db)
                else:
                    with self.assertRaises(ValueError):
                        windows.reader_snapshot("current", db)

    def test_consecutive_pages_require_a_matching_lookahead_and_no_repeats(self):
        def replies(*groups):
            return [json.dumps([{"id": item} for item in group]).encode() for group in groups]

        with patch.object(pages, "WIDTH", 2), patch.object(pages, "PAGES", 2):
            good = replies([1, 2, 3], [3, 4, 5])
            self.assertNotEqual(pages.validate(good), pages.validate(replies([1, 2, 3], [3, 6, 5])))
            for bad in [good[:1], replies([1, 2], [3, 4, 5]), replies([1, 2, 3], [4, 5, 6]),
                        replies([1, 2, 3], [3, 2, 4]), replies([1, 2, 3], [3, 4, 1])]:
                with self.assertRaises(ValueError):
                    pages.validate(bad)

    def test_page_requests_preserve_filters_and_sort_without_mutating_the_case(self):
        case = pages.CASES["JPEGs by size"]
        row = json.loads(pages.encode(case, 7))
        self.assertEqual(row["extension"], "jpg")
        self.assertEqual(row["minSize"], 8000)
        self.assertEqual(row["page"], {"limit": 101, "offset": 700,
                                      "sort": {"column": "size", "direction": "desc"}})
        self.assertNotIn("offset", case["page"])

    def test_scan_report_keeps_only_known_counters(self):
        stats = windows.scan_stats(
            b"batches=13 search_insert_ms=89 commit_ms=7 cache_pages_written=4021 extra=999"
        )
        self.assertEqual(stats, {
            "batches": "13", "search_insert_ms": "89", "commit_ms": "7", "cache_pages_written": "4021",
        })
        self.assertEqual(windows.scan_stats(b"scanner=directory pipeline=true extra=42"),
                         {"scanner": "directory", "pipeline": "true"})

    def test_scan_timer_distinguishes_first_publication_from_reindex_progress(self):
        db = self.temp / "scan.sqlite"
        with closing(sqlite3.connect(db)) as conn:
            conn.execute("CREATE TABLE entries(root_id)")
            conn.executemany("INSERT INTO entries VALUES (1)", [()] * 128)
            conn.commit()
        for action in ("scan-drive", "reindex"):
            proc = Mock()
            proc.wait.return_value = 0
            proc.stderr = BytesIO(
                b'{"entries":0}\nscanner=mft prepare_ms=21\n{"entries":128}\n'
                b'{"entries":128,"finishing":true}\npipeline=false mft_entries=128 directory_entries=0\n'
            )
            proc.stdout = BytesIO(b'{"entries":128,"rootId":1,"skipped":0}')
            with patch.object(windows.subprocess, "Popen") as start, \
                    patch.object(windows, "process_counters", return_value={}), \
                    patch.object(windows.time, "perf_counter", side_effect=[0, .001, .025, .0495, .05, .06, .07]):
                start.return_value.__enter__.return_value = proc
                report, _ = windows.timed_scan(db, [windows.ENGINE, action])
            self.assertEqual(report["prepare_ms"], 21)
            self.assertEqual(report.get("first_batch_ms"), 49.5 if action == "scan-drive" else None)

    def test_unscoped_queries_check_the_fixture_and_use_the_finished_reindex(self):
        base = Path(self.temp.anchor)
        drive = {"path": str(base), "identity": "drive-id"}
        with patch.object(windows.subprocess, "check_output", return_value=json.dumps([drive])), \
                patch.object(windows, "check_fixture") as check, \
                patch.object(windows, "timed_scan", side_effect=[({}, 1), ({"items": 99}, 1)]) as scan, \
                patch("windows_drive.benchmark", return_value={"runs_ms": []}) as lookup:
            with self.assertRaises(ValueError):
                windows.drive_scan(base, whole_drive=True)
            data = windows.drive_scan(base, self.temp, reindex=True, whole_drive=True)
        check.assert_called_once_with(self.temp)
        database = scan.call_args_list[1].args[0]
        lookup.assert_called_once_with(windows.ENGINE, database, base, self.temp)
        self.assertEqual(data, {"reindex": {"items": 99}, "drive": {"runs_ms": []}})
        self.assertFalse(database.exists())

    def test_drive_repeat_uses_the_same_disposable_database_then_searches_it(self):
        base = Path(self.temp.anchor)
        drive = {"path": str(base), "identity": "drive-id"}
        results = [({"items": 5}, 42), ({"items": 6}, 42)]
        with patch.object(windows.subprocess, "check_output", return_value=json.dumps([drive])):
            with patch.object(windows, "timed_scan", side_effect=results) as scan:
                with patch.object(windows, "search", return_value={"indexed_entries": 6}) as query:
                    data = windows.drive_scan(base, self.temp, reindex=True)
        self.assertEqual(data, {"items": 5, "reindex": {"items": 6}, "search": {"indexed_entries": 6}})
        initial, repeated = scan.call_args_list
        db = initial.args[0]
        self.assertEqual(initial.args[1], [windows.ENGINE, "scan-drive", db, str(base), "drive-id", "--progress"])
        self.assertEqual(repeated.args, (db, [windows.ENGINE, "reindex", db, "42", "--progress"]))
        query.assert_called_once_with(self.temp, (base, db))
        self.assertFalse(db.parent.exists())

    @unittest.skipUnless(sys.platform == "win32" and windows.ENGINE.exists(), "Windows release")
    def test_scan_timer_verifies_reindex_after_files_change(self):
        folder = self.temp / "generated"
        folder.mkdir()
        (folder / "first").write_bytes(b"fixture")
        db = self.temp / "scan.sqlite"
        first, root = windows.timed_scan(db, [windows.ENGINE, "scan", db, folder, "--progress"])
        (folder / "second").write_bytes(b"fixture")
        last, check = windows.timed_scan(db, [windows.ENGINE, "reindex", db, str(root), "--progress"])
        self.assertEqual(root, check)
        for data, count in [(first, 1), (last, 2)]:
            self.assertEqual(data["items"], count)
            self.assertEqual(data["skips"], 0)
            self.assertEqual(data["progress_seconds_items"][-1], [data["seconds"], count])
            self.assertTrue(data["pipeline"])
            self.assertGreater(data["db_bytes"], 0)
            self.assertNotIn(folder.name, json.dumps(data))
        self.assertEqual(last["batches"], 1)

    def test_paired_scan_rejects_an_index_inside_the_scanned_tree(self):
        with self.assertRaisesRegex(SystemExit, "temporary database"):
            compare.index(windows.ENGINE, Path(tempfile.gettempdir()).resolve(), {})

    def test_paired_deep_pages_are_distinct_and_start_with_fresh_readers(self):
        requests = []

        def send(side, request):
            page = request["page"]
            requests.append((side, page["offset"]))
            return side + 1, json.dumps(list(range(page["offset"], page["offset"] + page["limit"])))

        with patch.object(compare, "readers", return_value=[0, 1]) as opened, \
                patch.object(compare, "query", side_effect=send):
            result = compare.page_sequence([], self.temp, {"scopeParent": 7}, 2)
        self.assertEqual(opened.call_count, 2)
        self.assertEqual(result["offsets"], [100000, 100101, 100202, 100303, 100404])
        self.assertEqual(result["before_ms"], [[1] * 5] * 2)
        self.assertEqual(result["after_ms"], [[2] * 5] * 2)
        self.assertEqual(requests, [(s, off) for order in ((0, 1), (1, 0))
                                    for off in [0, *result["offsets"]] for s in order])
        for last in ([1] * 100, [2] * 101):
            pair = [(1, json.dumps([1] * 101)), (1, json.dumps(last))]
            with patch.object(compare, "readers", return_value=[0, 1]), \
                    patch.object(compare, "query", side_effect=pair), self.assertRaises(SystemExit):
                compare.page_sequence([], self.temp, {}, 1)

    def test_paired_scan_compares_paths_across_builds_and_ids_within_each_build(self):
        db = self.temp / "index.sqlite"
        with closing(sqlite3.connect(db)) as conn:
            conn.executescript("""
                CREATE TABLE entries(id, root_id, parent_id, name, kind, size,
                                     modified_ms, extension, file_type, category);
                INSERT INTO entries VALUES (1,1,NULL,x'61','directory',5,0,NULL,NULL,'other'),
                                           (2,1,NULL,x'62','directory',0,0,NULL,NULL,'other'),
                                           (3,1,1,x'63','file',5,0,NULL,NULL,'other');
            """)
            first = compare.fingerprint(db)
            conn.execute("UPDATE entries SET id=3-id WHERE id<3")
            conn.execute("UPDATE entries SET parent_id=2 WHERE id=3")
            conn.commit()
            reordered = compare.fingerprint(db)
            self.assertEqual(first[:2], reordered[:2])
            self.assertNotEqual(first[2], reordered[2])
            conn.execute("UPDATE entries SET parent_id=1 WHERE id=3")
            conn.commit()
            self.assertNotEqual(first[1], compare.fingerprint(db)[1])

    def test_macos_samples_keep_the_original_time_and_memory_units(self):
        command = Mock(stdout=b'{"rootId":1,"entries":5,"skipped":0}', stderr=b"3145728 maximum resident set size")
        with patch.object(compare.subprocess, "run", return_value=command):
            with patch.object(compare.time, "perf_counter_ns", side_effect=[1000, 2501000]):
                result, ms, peak, written = compare.macos_index("engine", "scan", "db", "folder")
        self.assertEqual((result["entries"], ms, peak, written), (5, 2.5, 3145728, None))

    @unittest.skipUnless(sys.platform == "win32" and windows.ENGINE.exists(), "Windows release")
    def test_windows_scan_pairs_check_rows_and_read_the_child_process_counters(self):
        folder = self.temp / "paired"
        folder.mkdir()
        (folder / "Document-2.txt").write_bytes(b"fixture")
        (folder / "Document-10.txt").write_bytes(b"test")

        def indexed():
            samples = {f"{mode}_{key}": [] for mode in ("scan", "reindex") for key in ("ms", "peak_mib")}
            count, signature = compare.index(windows.ENGINE, folder, samples)
            self.assertEqual(count, 2)
            for mode in ("scan", "reindex"):
                for key in ("ms", "peak_mib", "write_bytes"):
                    values = samples[f"{mode}_{key}"]
                    self.assertEqual(len(values), 1)
                    self.assertGreater(values[0], 0)
            self.assertNotIn(folder.name, json.dumps(samples))
            return signature

        first = indexed()
        self.assertEqual(indexed(), first)
        (folder / "Document-2.txt").write_bytes(b"new")
        self.assertNotEqual(indexed(), first)

    def test_exact_filename_matches_and_unique_coverage(self):
        paths = [path for path, _ in fixture.files()]
        self.assertEqual(len(set(paths)), 8201)
        for term in fixture.TERMS:
            expected = fixture.expected(self.temp, term)
            self.assertEqual([p.name for p in expected], [
                f"{term}-{i:02}.txt" for i in range(1, 9)
            ])
        self.assertEqual(fixture.expected(self.temp, "projects"), [])
        targets = fixture.expected(self.temp, fixture.COVERAGE_TERM)
        self.assertEqual(len(targets), 8)
        for sub in fixture.LOCATIONS:
            self.assertEqual(sum(p.parent == self.temp / "Coverage" / sub for p in targets), 2)

    def test_fixture_refuses_existing_directory(self):
        with self.assertRaises(FileExistsError):
            fixture.create(self.temp)
        self.assertEqual(list(self.temp.iterdir()), [])

    def test_discard_extra_directory_and_same_length_replacement(self):
        sample = [(Path("Set 01/doc.txt"), b"abc")]
        with patch.object(fixture, "files", return_value=sample):
            test = self.temp / sample[0][0]
            test.parent.mkdir()
            test.write_bytes(b"abc")
            self.assertEqual(windows.check_fixture(self.temp), 2)
            test.write_bytes(b"xyz")
            with self.assertRaises(ValueError):
                windows.check_fixture(self.temp)
            test.write_bytes(b"abc")
            (self.temp / "unexpected").mkdir()
            with self.assertRaises(ValueError):
                windows.check_fixture(self.temp)

    def test_scoped_query_requests_overflow_detection_and_preserves_trail(self):
        proc = Mock(stdin=BytesIO(), stdout=BytesIO(
            b'[{"name":"beta.txt","trail":[{"name":"Folder"}]}]\n'
        ))
        self.assertEqual(windows.jffi(proc, self.temp, "beta", 42), [self.temp / "Folder/beta.txt"])
        request = json.loads(proc.stdin.getvalue())
        self.assertEqual(request["scopeParent"], 42)
        self.assertEqual(request["page"]["limit"], 101)
        for reply in (b"[]", b'{"error":"missing"}\n', json.dumps([{}] * 101).encode() + b"\n"):
            proc.stdout = BytesIO(reply)
            with self.assertRaises(RuntimeError):
                windows.jffi(proc, self.temp, "test")

    def test_live_measurements_require_matching_release_samples(self):
        report = {
            "mode": "live", "profile": "release", "files_per_batch": 8,
            "columns": ["added_ms", "removed_ms"], "samples_ms": [[10.5, 15]] * 12,
        }
        self.assertEqual(changes.validate_live(report), report["samples_ms"])
        indexed = {**report, "mode": "sync"}
        with patch.object(changes, "app_report", return_value=indexed) as run:
            self.assertEqual(changes.live_run(self.temp, "sync"), indexed["samples_ms"])
            run.assert_called_once_with(self.temp, "--benchmark-sync")
        with self.assertRaises(ValueError):
            changes.validate_live(report, "sync")
        for bad in [
            {"profile": "debug"}, {"files_per_batch": 4}, {"samples_ms": [[27, 38]]},
            {"error": "timeout"}, {"samples_ms": [[float("nan"), 42]] * 12},
            {"columns": ["removed_ms", "added_ms"]}, {"mode": "sync"},
            {"samples_ms": None}, {"samples_ms": [None] * 12},
            {"samples_ms": [[0, 1]] * 12}, {"samples_ms": [[False, 1]] * 12},
        ]:
            with self.assertRaises(ValueError):
                changes.validate_live({**report, **bad})

    def test_search_paint_rejects_missing_stale_and_non_release_reports(self):
        report = {
            "mode": "input", "profile": "release", "results_per_edit": 8,
            "columns": list(fixture.TERMS), "samples_ms": [[4.5] * 8 for _ in range(10)],
        }
        self.assertEqual(windows.input_samples(report), report["samples_ms"])
        for bad in [
            {"profile": "debug"}, {"mode": "live"}, {"error": "timeout"},
            {"results_per_edit": 7}, {"columns": list(reversed(fixture.TERMS))},
            {"samples_ms": None}, {"samples_ms": report["samples_ms"][:-1]},
            {"samples_ms": [[4.5] * 7] * 10},
        ]:
            with self.assertRaises(ValueError):
                windows.input_samples({**report, **bad})
        for value in (0, True, float("nan"), 8000, "4.5"):
            report["samples_ms"][-1][-1] = value
            with self.assertRaises(ValueError):
                windows.input_samples(report)

    def test_search_paint_pools_three_runs_and_omits_local_paths(self):
        report = {
            "mode": "input", "profile": "release", "results_per_edit": 8,
            "columns": list(fixture.TERMS), "samples_ms": [[4.5] * 8] * 10,
            "local_path": str(self.temp),
        }
        with patch.object(windows, "check_fixture", return_value=8214) as check, \
                patch.object(windows, "app_report", return_value=report) as run, \
                patch.object(windows.sys, "stderr"):
            data = windows.search_paint(self.temp)
        check.assert_called_once_with(self.temp)
        self.assertEqual(data["runs_ms"], [report["samples_ms"]] * 3)
        self.assertEqual(run.call_count, 3)
        self.assertTrue(all(c.args[1:] == ("--benchmark-input", self.temp) for c in run.call_args_list))
        self.assertNotIn("local_path", json.dumps(data))

    def test_burst_edits_cannot_be_mixed_with_single_edits(self):
        report = {
            "mode": "input-burst", "profile": "release", "results_per_edit": 8,
            "columns": list(fixture.TERMS), "samples_ms": [[5.0] * 8] * 10,
        }
        with self.assertRaises(ValueError):
            windows.input_samples(report)
        with self.assertRaises(ValueError):
            windows.input_samples(dict(report, mode="input"), "input-burst")
        with patch.object(windows, "check_fixture", return_value=8214), \
                patch.object(windows, "app_report", return_value=report) as run, \
                patch.object(windows.sys, "stderr"):
            data = windows.search_paint(self.temp, burst=True)
        self.assertEqual(data["mode"], "input-burst")
        self.assertEqual(data["runs_ms"], [report["samples_ms"]] * 3)
        self.assertTrue(all(c.args[1:] == ("--benchmark-input-burst", self.temp) for c in run.call_args_list))

    def test_window_reports_use_the_selected_build_and_an_isolated_environment(self):
        report = self.temp / "report.json"
        with patch.dict(windows.os.environ, {"JFFI_TRACE": "events", "PHLR_TRACE": "events"}):
            for name in ("jffi", "phlr"):
                app = self.temp / f"{name}.exe"
                env = windows.report_env(app, report)
                self.assertEqual(windows.matching_engine(app), self.temp / f"{name}-engine.exe")
                keys = {k: v for k, v in env.items() if k.startswith(("JFFI_", "PHLR_"))}
                self.assertEqual(keys, {name.upper() + "_BENCHMARK_REPORT": str(report)})
                self.assertEqual(env["TEMP"], str(self.temp))

    def test_live_builds_rotate_without_publishing_executable_paths(self):
        apps = []
        for revision in ["first", "second", "third"]:
            folder = self.temp / revision
            folder.mkdir()
            (folder / "jffi-engine.exe").touch()
            apps.append(folder / "jffi.exe")
            apps[-1].touch()
        with patch.object(changes, "live_run", return_value=[[10, 11]] * 12) as run:
            with patch.object(changes.sys, "stderr"):
                data = changes.compare_live(apps)
        expected = [1, 2, 3, 2, 3, 1, 3, 1, 2]
        self.assertEqual([r["build"] for r in data["runs"]], expected)
        self.assertEqual([c.args[0] for c in run.call_args_list], [apps[n - 1] for n in expected])
        self.assertNotIn("jffi.exe", json.dumps(data))

    def test_batch_does_not_remove_existing_or_modified_files(self):
        other = self.temp / "case-04.txt"
        other.write_bytes(b"keep")
        with self.assertRaises(FileExistsError), changes.batch(self.temp, "case"):
            self.fail("Batch should be refused")
        self.assertEqual(list(self.temp.iterdir()), [other])
        self.assertEqual(other.read_bytes(), b"keep")
        with changes.batch(self.temp, "sample") as paths:
            paths[0].write_bytes(b"changed")
        self.assertEqual(paths[0].read_bytes(), b"changed")
        self.assertEqual(set(self.temp.iterdir()), {paths[0], other})

    def test_observer_rejects_late_or_incomplete_responses(self):
        for result, elapsed, expected in [([1], .1, None), ([1, 2], 13, None), ([1, 2], .1, 100)]:
            with patch.object(changes.time, "monotonic", side_effect=[0, 0, elapsed, 13, 14]):
                self.assertEqual(changes.observe(lambda _: result, "test", [1, 2], 0), expected)

    @unittest.skipUnless(sys.platform == "win32" and windows.ENGINE.exists(), "Windows release")
    def test_search_from_a_larger_index_uses_the_same_folder(self):
        # Match the CLI's resolved input. Otherwise only the .NET reader
        # expands a temporary directory spelled with an 8.3 alias.
        root = self.temp.resolve(strict=True) / "tree"
        folder = root / "level" / "files"
        folder.mkdir(parents=True)
        other = root / "keyword-extra.txt"
        other.touch()
        included = folder / "keyword-ä.txt"
        included.touch()
        db = self.temp / "index.sqlite"
        outer = self.temp / "whole.sqlite"
        windows.engine(outer, "scan", root)
        windows.engine(db, "scan", folder)
        with windows.readers(folder, self.temp, db, (root, outer)) as queries:
            for name in ("JFFI", "JFFI drive", "Directory.EnumerateFiles"):
                self.assertEqual(queries[name]("keyword"), [included])


if __name__ == "__main__":
    unittest.main()
