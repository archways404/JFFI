import os
import shutil
import unittest

from fixture import EngineTest, names


class Usage(EngineTest):
    def usage(self, *args):
        return self.request("usage", *args)

    @unittest.skipUnless(os.name == "posix", "uses st_blocks")
    def test_allocated_size_counts_sparse_blocks_and_hardlinks_per_scope(self):
        sparse = self.write("Video/sparse.mov", b"")
        with sparse.open("wb") as stream:
            stream.seek(1024 ** 3 - 1)
            stream.write(b"x")
        note = self.write("Notes/note.txt", "hello")
        os.link(note, self.root / "Video/also.txt")
        (self.root / "Notes/shortcut").symlink_to(sparse)
        root = self.scan()
        saved = self.usage(root, "--complete")
        self.assertEqual(saved["size"], 1024 ** 3 + 10)
        before = self.listing()
        measured = self.usage(root, "--allocated")
        expected = 512 * (sparse.stat().st_blocks + note.stat().st_blocks)
        self.assertTrue(measured["allocated"])
        self.assertEqual((measured["count"], measured["size"], measured["duplicateLinks"]), (2, expected, 1))
        self.assertEqual(measured["missing"], 0)
        self.assertEqual(sum(f["size"] for f in measured["folders"]), expected)
        self.assertEqual([f["size"] for f in measured["files"]],
                         sorted([sparse.stat().st_blocks * 512, note.stat().st_blocks * 512], reverse=True))
        folder = next(row["id"] for row in before if row["name"] == "Video")
        sub = self.usage(root, folder, "--allocated")
        self.assertEqual((sub["size"], sub["duplicateLinks"]), (expected, 0))
        self.assertEqual(self.usage(root, "--complete"), saved)
        self.assertEqual(self.listing(), before)

    def test_allocation_ignores_unindexed_files_and_reports_gaps_when_paths_disappear(self):
        self.write("Nested/a.txt")
        gone = self.write("gone.txt")
        root = self.scan()
        gone.unlink()
        self.write("Nested/not-yet-indexed.bin", b"too new")
        measured = self.usage(root, "--allocated")
        self.assertEqual((measured["count"], measured["missing"]), (1, 1))
        self.assertEqual([i["entry"]["name"] for i in measured["files"]], ["a.txt"])
        self.offline(root)
        self.reject("usage", root, "--allocated", error="LocationUnavailable")
        self.assertEqual(self.usage(root, "--complete")["count"], 2)

    @unittest.skipUnless(os.name == "posix", "requires symbolic links")
    def test_allocation_never_follows_a_replacement_file_or_parent_link(self):
        self.write("inside/file.txt")
        self.write("other.txt")
        root = self.scan()
        folder = next(e["id"] for e in self.listing() if e["name"] == "inside")
        outside = self.base / "outside"
        (self.root / "inside").rename(outside)
        (self.root / "inside").symlink_to(outside, target_is_directory=True)
        (self.root / "other.txt").unlink()
        (self.root / "other.txt").symlink_to(outside / "file.txt")
        measured = self.usage(root, "--allocated")
        self.assertEqual((measured["count"], measured["missing"]), (0, 2))
        self.assertEqual(measured["folders"][0]["missing"], 1)
        self.reject("usage", root, folder, "--allocated")

    def test_disjoint_children_and_recursive_ranking_survive_offline(self):
        (self.root / "Empty").mkdir()
        self.write("readme.txt", "abc")
        self.write("Photos/small.jpg", "abcd")
        self.write("Photos/Åland/large.jpg", "abcdefghijk")
        self.write("Other/movie.mp4", "abcdefg")
        root = self.scan()
        inner = self.scan(self.root / "Photos")
        first = self.usage(root)
        overview = self.usage(root, "--folders")
        self.assertEqual(overview["size"], first["size"])
        self.assertIsNone(overview["count"])
        self.assertEqual(overview["files"], [])
        self.assertEqual(overview["folders"], [dict(row, count=None) for row in first["folders"]])
        self.assertEqual((first["size"], first["count"], first["missing"]), (25, 4, 0))
        self.assertFalse(first["partial"])
        self.assertEqual(first["trail"], [])
        self.assertEqual(
            [(r["entry"]["name"], r["size"], r["count"]) for r in first["folders"]],
            [("Photos", 15, 2), ("Other", 7, 1), ("Empty", 0, 0)],
        )
        self.assertEqual(
            [(r["entry"]["name"], r["size"]) for r in first["files"]],
            [("large.jpg", 11), ("movie.mp4", 7), ("small.jpg", 4), ("readme.txt", 3)],
        )
        largest = first["files"][0]
        self.assertEqual(largest["category"], "images")
        self.assertEqual(names(largest["trail"]), ["Photos", "Åland"])
        self.assertEqual(first["files"][3]["trail"], [])
        self.assertEqual(self.usage(inner)["size"], 15)
        child = first["folders"][0]["entry"]
        sub = self.usage(root, child["id"])
        self.assertEqual(sub["trail"], [child])
        self.assertEqual(sub["files"][0], largest)
        self.assertEqual((sub["size"], sub["folders"][0]["size"]), (15, 11))
        self.assertEqual(self.usage(root, sub["folders"][0]["entry"]["id"])["trail"], largest["trail"])
        self.assertEqual(self.usage(root, first["folders"][2]["entry"]["id"])["files"], [])
        self.offline(root)
        shutil.rmtree(self.root)
        self.assertEqual(self.usage(root), first)
        self.assertEqual(self.usage(root, child["id"]), sub)
        self.assertEqual(self.usage(root, child["id"], "--complete"), sub)
        cached = self.usage(root, child["id"], "--folders")
        self.assertEqual((cached["size"], cached["trail"]), (sub["size"], sub["trail"]))
        self.reject("usage", root, "--complete", child["id"])

    def test_unknown_sizes_links_zeroes_and_invalid_scopes(self):
        for name in ("missing", "negative", "empty", "link"):
            self.write("Nested/" + name, b"")
        root = self.scan()
        other = self.scan(self.root / "Nested")
        folder = self.listing()[0]["id"]
        with self.connection() as db:
            db.executescript("""
                UPDATE entries SET size = NULL WHERE CAST(name AS TEXT) = 'missing';
                UPDATE entries SET size = -1 WHERE CAST(name AS TEXT) = 'negative';
                UPDATE entries SET kind = 'sym_link', size = 123 WHERE CAST(name AS TEXT) = 'link';
            """)
            report = self.usage(root)
            self.assertEqual(report["size"], 0)
            for section in (report, report["folders"][0]):
                self.assertEqual((section["missing"], section["count"]), (2, 1))
            self.assertEqual([r["entry"]["name"] for r in report["files"]], ["empty"])
            for args in [
                (other, folder),
                (root, report["files"][0]["entry"]["id"]),
                (root, 999999),
                (999999,),
                (root, 0),
                (root, folder, 123),
                (),
            ]:
                self.reject("usage", *args)
            db.execute("UPDATE roots SET initializing=1 WHERE id=?", [root])
            self.reject("usage", root)

    def test_bounded_top_list_marks_incomplete_reads(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, x'2f');
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 100001)
            INSERT INTO entries(id, root_id, name, kind, size, category, generation)
            SELECT i, 1, CAST(i AS BLOB), 'file', i % 100, 'other', 1 FROM n;
        """)
        report = self.usage(1)
        self.assertTrue(report["partial"])
        self.assertEqual((report["count"], report["size"]), (100000, 4950000))
        self.assertEqual([r["entry"]["id"] for r in report["files"]], list(range(99, 1200, 100)))
        with self.connection() as db:
            db.execute("UPDATE entries SET size=12345 WHERE id=100001")
        complete = self.usage(1, "--complete")
        self.assertFalse(complete["partial"])
        self.assertEqual((complete["count"], complete["size"]), (100001, 4950000 + 12345))
        self.assertEqual(complete["files"][0]["entry"]["id"], 100001)
        self.assertEqual(len(complete["files"]), 12)
