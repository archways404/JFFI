import json
import os
import shutil
import sqlite3
import sys
import unittest

from fixture import EngineTest, names


def display(units):
    return "".join(map(chr, units)) if os.name == "nt" else bytes(units).decode()


class Scan(EngineTest):
    def test_worker_browses_before_indexing_and_rejects_mixed_requests(self):
        self.write("Album/notes.txt", "fixture")
        self.write("Picture Ä 02.PNG", b"sample")
        self.write("hidden.txt")
        live = {"read": {"browse": self.root}}
        top = self.request("browse", self.root)
        album = self.request("browse", self.root / "Album")
        first, second, relative, nul, mixed, missing, last = self.server([
            live,
            {"read": {"browse": self.root / "Album"}},
            {"read": {"browse": "relative"}},
            {"read": {"browse": str(self.root) + "\0more"}},
            {**live, "term": "unused", "page": {"limit": 1}},
            {"read": {"browse": self.root / "absent"}},
            live,
        ])
        self.assertCountEqual(first, top)
        self.assertCountEqual(second, album)
        self.assertEqual(names(second), ["notes.txt"])
        self.assertEqual(relative, {"error": "InvalidArguments"})
        self.assertEqual(nul, {"error": "InvalidArguments"})
        self.assertEqual(mixed, {"error": "InvalidArguments"})
        self.assertIn("error", missing)
        self.assertCountEqual(last, top)
        self.assertFalse(self.db.exists())

    def test_live_and_indexed_reads_share_one_worker_and_retain_their_own_scope(self):
        self.write("earlier.txt")
        root = self.scan()
        self.write("later.txt")
        indexed = {"root": root, "page": {"limit": 100}}
        live = {"read": {"browse": self.root}}
        a, b, c, d, roots = self.server([live, indexed, live, indexed, {"read": {"roots": {}}}])
        self.assertCountEqual(a, self.request("browse", self.root))
        self.assertEqual(names(b), ["earlier.txt"])
        self.assertCountEqual(c, a)
        self.assertEqual(d, b)
        self.assertEqual(roots, self.request("roots"))

    def test_scan_diagnostics_report_the_cost_of_publishing_searchable_batches(self):
        for i in range(260):
            self.write(f"Document-{i}.txt")
        env = dict(os.environ, JFFI_SCAN_STATS="1")
        env.pop("JFFI_TRACE", None)
        scan = self.invoke("scan", self.root, env=env)
        fields = next(line for line in scan.stderr.splitlines() if line.startswith("batches="))
        counters = {k: int(v) for k, v in (pair.split("=") for pair in fields.split())}
        self.assertGreaterEqual(counters["batches"], 2)
        self.assertGreater(counters["cache_pages_written"], 0)
        self.assertGreaterEqual(counters["search_insert_ms"], 0)
        self.assertGreaterEqual(counters["commit_ms"], 0)
        self.assertEqual(json.loads(scan.stdout)["entries"], 260)
        repeat = self.invoke("reindex", 1, env=env)
        self.assertIn("batches=1 search_insert_ms=0 ", repeat.stderr)
        env.pop("JFFI_SCAN_STATS")
        self.assertNotIn("batches=", self.invoke("reindex", 1, env=env).stderr)

    def test_index_insert_can_roll_back_a_statement_larger_than_the_memory_journal(self):
        self.write("original.txt")
        root = self.scan()
        before = self.listing()
        # Force a single insert to change more than 128 KiB of existing
        # pages before aborting. The statement journal must still spill.
        with self.connection() as db:
            db.executescript("""
                CREATE TABLE fixture(id INTEGER PRIMARY KEY, payload BLOB);
                WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i < 128)
                INSERT INTO fixture SELECT i, randomblob(3000) FROM n;
                CREATE TRIGGER reject_insert AFTER INSERT ON entries BEGIN
                    UPDATE fixture SET payload = zeroblob(3000);
                    SELECT RAISE(ABORT, 'fixture write refused');
                END;
            """)
            original = db.execute("SELECT id, payload FROM fixture ORDER BY id").fetchall()
        self.write("another.txt")
        self.reject("reindex", root, error="fixture write refused")
        self.assertEqual(self.listing(), before)
        self.assertEqual(self.search("another"), [])
        with self.connection() as db:
            self.assertEqual(db.execute("SELECT id, payload FROM fixture ORDER BY id").fetchall(), original)
            db.execute("DROP TRIGGER reject_insert")
        self.request("reindex", root)
        self.assertEqual([row["name"] for row in self.search("another")], ["another.txt"])

    def test_reindex_retains_stable_rows_and_only_prunes_missing_children(self):
        self.write("stable.md", "stay")
        modified = self.write("nested/updated.txt", "short")
        deleted = self.write("nested/old.txt")
        changed = self.write("swap/child.txt")
        root = self.scan()
        stable = self.search("stable.md")[0]
        previous_id = self.search("updated.txt")[0]["id"]
        with self.connection() as db:
            db.executescript("""
                CREATE TRIGGER reject_rewrite BEFORE UPDATE ON entries
                WHEN CAST(old.name AS TEXT) = 'stable.md'
                BEGIN SELECT RAISE(ABORT, 'unexpected rewrite'); END;
            """)
        modified.write_text("a longer file")
        deleted.unlink()
        changed.unlink()
        changed.parent.rmdir()
        self.write("swap", "file")
        self.write("nested/new.txt")
        for _ in range(2):
            self.request("reindex", root)
            self.assertEqual(self.search("stable.md"), [stable])
            new = self.search("updated.txt")[0]
            self.assertEqual((new["id"], new["size"]), (previous_id, modified.stat().st_size))
            self.assertEqual(self.search("old.txt"), [])
            self.assertEqual(self.search("child.txt"), [])
            self.assertEqual(self.search("swap")[0]["kind"], "file")
            self.assertEqual(names(self.search("new.txt")), ["new.txt"])
        (self.root / "stable.md").unlink()
        self.request("reindex", root)
        self.assertEqual(self.search("stable.md"), [])

    def test_reindex_rechecks_every_field_between_runs_of_unchanged_names(self):
        for i in range(90):
            self.write(f"part-{i:03}.TAR.GZ", "data")
        root = self.scan()
        before = self.listing()
        with self.connection() as db:
            for i, patch in enumerate([
                "modified_ms=NULL", "extension='TAR.GZ'", "file_type=NULL",
                "category='other'", "size=size+0.5", "kind='sym_link'",
            ], start=1):
                db.execute(f"UPDATE entries SET {patch} WHERE id=?", [before[10 * i]["id"]])
        self.request("reindex", root)
        self.assertEqual(self.listing(), before)
        with self.connection() as db:
            self.assertEqual(db.execute("SELECT count(*) FROM entries WHERE size=4").fetchone(), (90,))

        # A deletion shifts the physical order. The new name must have its
        # own ID even when its size and timestamp equal the missing file's.
        original = before[7]
        (self.root / original["name"]).rename(self.root / "part-007a.TAR.GZ")
        self.request("reindex", root)
        after = self.listing()
        self.assertEqual(after[:7] + after[8:], before[:7] + before[8:])
        self.assertEqual(after[7]["name"], "part-007a.TAR.GZ")
        self.assertNotEqual(after[7]["id"], original["id"])

    def test_reindex_refreshes_consecutive_sizes_and_times_atomically(self):
        files = [self.write(f"outer/inner/part-{i:03}.txt", "x") for i in range(72)]
        root = self.scan()
        before = self.search("part-")
        self.assertEqual(len(before), len(files))
        for i, path in enumerate(files):
            path.write_bytes(b"y" * (i + 1))
            os.utime(path, (1700000000 + i, 1700000000 + i))
        with self.connection() as db:
            db.executescript("""
                CREATE TRIGGER reject_refresh BEFORE UPDATE OF modified_ms ON entries
                WHEN CAST(old.name AS TEXT) = 'part-050.txt'
                BEGIN SELECT RAISE(ABORT, 'metadata update failed'); END;
            """)
            self.reject("reindex", root, error="metadata update failed")
            self.assertEqual(self.search("part-"), before)
            self.assertEqual(self.listing()[0]["size"], len(files))
            self.assertEqual(db.execute("SELECT * FROM folder_deltas").fetchall(), [])
            db.execute("DROP TRIGGER reject_refresh")

        self.request("reindex", root)
        after = self.search("part-")
        self.assertEqual([row["id"] for row in after], [row["id"] for row in before])
        for row, path in zip(after, files):
            self.assertEqual(row["size"], path.stat().st_size)
            self.assertEqual(row["modifiedMs"], path.stat().st_mtime_ns // 1_000_000)
        self.assertEqual(self.listing()[0]["size"], sum(path.stat().st_size for path in files))
        self.request("reindex", root)
        self.assertEqual(self.search("part-"), after)

    @unittest.skipUnless(os.name == "nt", "Windows scan bitmap")
    def test_metadata_refresh_reuses_generations_only_for_the_current_walk(self):
        files = [self.write(f"sub/item-{i:03}.txt") for i in range(75)]
        root = self.scan()
        with self.connection() as db:
            db.executescript("""
                CREATE TRIGGER reject_generation BEFORE UPDATE OF generation ON entries
                BEGIN SELECT RAISE(ABORT, 'unexpected parent index write'); END;
            """)
            # Cover both individual lookups and rows from the ordered cursor.
            for path in files:
                path.write_bytes(b"longer")
            self.request("reindex", root)
            self.assertEqual(self.listing()[0]["size"], 6 * len(files))
            self.assertEqual(db.execute("SELECT DISTINCT generation FROM entries").fetchall(), [(1,)])

            db.executescript("""
                CREATE TRIGGER reject_resize BEFORE UPDATE OF size ON entries WHEN old.kind = 'file'
                BEGIN SELECT RAISE(ABORT, 'unexpected file size update'); END;
            """)
            for path in files:
                os.utime(path, (1700000000, 1700000000))
            self.request("reindex", root)
            self.assertEqual({row["modifiedMs"] for row in self.search("item-")}, {1700000000000})

            # Previously marked rows must be deletable on the very next walk.
            for path in files[::2]:
                path.unlink()
            self.request("reindex", root)
            self.assertEqual(names(self.search("item-")), [p.name for p in files[1::2]])
            self.assertEqual(self.listing()[0]["size"], 6 * len(files[1::2]))

    def test_reindex_seen_ids_cross_word_boundaries_and_sparse_id_ranges(self):
        for i in range(133):
            self.write(f"track-{i:03}.txt")
        root = self.scan()

        def tracks():
            with self.connection() as db:
                return {name.decode(): (entry, generation) for name, entry, generation in
                        db.execute("SELECT name, id, generation FROM entries")}

        expected = tracks()
        for i in (0, 62, 64, 127, 132):
            name = f"track-{i:03}.txt"
            (self.root / name).unlink()
            del expected[name]
        self.request("reindex", root)
        self.assertEqual(tracks(), expected)

        # A long-lived profile can have few entries and a large next ID.
        with self.connection() as db:
            db.execute("UPDATE entry_id_state SET next_id = ?", [1 << 26])
        extra = self.write("extra.txt")
        self.request("reindex", root)
        high = tracks()
        self.assertEqual(high["extra.txt"][0], 1 << 26)
        self.request("reindex", root)
        self.assertEqual(tracks(), high)
        extra.unlink()
        self.request("reindex", root)
        self.assertEqual(tracks(), expected)

    @unittest.skipUnless(os.name == "nt" or sys.platform == "darwin", "Native directory batching")
    def test_pipeline_matches_serial_tree_and_rolls_back_after_checkpoint(self):
        for branch in ("first", "second"):
            for i in range(390):
                self.write(f"{branch}/nested/{i}-東京-{'x' * 125}.tar.gz", branch + str(i))
            self.write(f"{branch}/sibling.ts", branch)

        def read():
            with self.connection() as db:
                db.row_factory = sqlite3.Row
                return [
                    dict(row)
                    for row in db.execute("SELECT *, CAST(name AS TEXT) AS filename FROM entries ORDER BY id")
                ]

        def tree(rows):
            paths = {None: ""}
            result = {}
            for row in rows:
                metadata = dict(row)
                path = paths[metadata.pop("parent_id")] + "/" + metadata.pop("filename")
                paths[metadata.pop("id")] = path
                result[path] = metadata
            return result

        for mode, readers in [("serial", 1), ("parallel", 1), ("multi", 4)]:
            self.db = self.base / f"{mode}.sqlite"
            env = dict(os.environ, JFFI_SCAN_STATS="1", JFFI_SCAN_READERS=str(readers))
            env.pop("JFFI_TRACE", None)
            env.pop("JFFI_DISABLE_PIPELINE", None)
            if mode == "serial":
                env["JFFI_DISABLE_PIPELINE"] = "1"
            result = self.invoke("scan", self.root, "--progress", env=env)
            self.assertEqual(json.loads(result.stdout)["entries"], 786)
            progress = [json.loads(line) for line in result.stderr.splitlines() if line.startswith("{")]
            self.assertEqual([row["entries"] for row in progress[:2]], [0, 128])
            self.assertEqual(progress[-1], {"entries": 786, "skipped": 0, "finishing": True})
            self.assertIn("pipeline=false" if mode == "serial" else "pipeline=true", result.stderr)
            for row in self.listing():
                folder = self.root / row["name"]
                self.assertEqual(row["size"], sum(p.stat().st_size for p in folder.rglob("*") if p.is_file()))
            if mode == "serial":
                serial = read()
            elif mode == "parallel":
                self.assertEqual(read(), serial)
            else:
                self.assertIn("readers=4", result.stderr)
                self.assertEqual(tree(read()), tree(serial))
        self.db = self.base / "parallel.sqlite"
        with self.connection() as db:
            db.executescript("""
                CREATE TRIGGER stop_batch BEFORE INSERT ON entries WHEN new.id > 930
                BEGIN SELECT RAISE(ABORT, 'forced writer failure'); END;
            """)
        copy = self.root.rename(self.base / "another-root")
        self.reject("scan", copy, env=env, error="forced writer failure")
        self.assertEqual(read(), serial)

    @unittest.skipUnless(os.name == "nt", "Windows directory reader selection")
    def test_reindex_uses_independent_subtrees_and_preserves_surviving_ids(self):
        env = dict(os.environ, JFFI_SCAN_STATS="1")
        for key in ("JFFI_SCAN_READERS", "JFFI_DISABLE_PIPELINE", "JFFI_TRACE"):
            env.pop(key, None)
        for i in range(80):
            self.write(f"base-{i:02}.txt")
        self.invoke("scan", self.root, env=env)
        self.assertIn("readers=1", self.invoke("reindex", 1, env=env).stderr)

        self.root = self.base / "Tree"
        # Enough branches for a large pool, but too few entries to need one.
        branches = range(16)
        for i in branches:
            self.write(f"branch-{i:02}/nested/keep-{i}.txt", "data")
            self.write(f"branch-{i:02}/nested/remove-{i}.txt", "old")
        self.assertIn("readers=1", self.invoke("scan", self.root, env=env).stderr)

        def survivors():
            with self.connection() as db:
                return db.execute(
                    "SELECT id, parent_id, name FROM entries WHERE root_id = 2 AND "
                    "(kind = 'directory' OR CAST(name AS TEXT) LIKE 'keep-%') ORDER BY id"
                ).fetchall()

        before = survivors()
        self.assertEqual(len(before), 3 * len(branches))
        for i in branches:
            (self.root / f"branch-{i:02}/nested/remove-{i}.txt").unlink()
            self.write(f"branch-{i:02}/nested/new-{i}.txt", "added")
        result = self.invoke("reindex", 2, env=env)
        self.assertIn("readers=4", result.stderr)
        self.assertEqual(survivors(), before)
        with self.connection() as db:
            totals = db.execute("SELECT size FROM entries WHERE kind = 'directory'").fetchall()
            self.assertEqual(totals, [(9,)] * (2 * len(branches)))
        env["JFFI_SCAN_READERS"] = "1"
        self.assertIn("readers=1", self.invoke("reindex", 2, env=env).stderr)

    def test_reindex_progress_uses_only_the_previous_snapshot_of_the_selected_root(self):
        self.write("one.txt")
        self.write("folder/two.txt")
        root = self.scan()
        other = self.base / "other"
        other.mkdir()
        empty = self.scan(other)
        self.write(other / "separate.txt")
        self.write("new.txt")

        def reindex(identifier):
            output = self.invoke("reindex", identifier, "--progress")
            return [json.loads(line) for line in output.stderr.splitlines() if line.startswith("{")]

        first = reindex(empty)
        self.assertNotIn("previousEntries", first[0])
        self.assertEqual(first[-1], {"entries": 1, "skipped": 0, "finishing": True})
        progress = reindex(root)
        self.assertEqual(progress[0], {"entries": 0, "skipped": 0, "previousEntries": 3})
        self.assertTrue(all(row["previousEntries"] == 3 for row in progress))
        self.assertEqual(progress[-1], {"entries": 4, "skipped": 0, "previousEntries": 3, "finishing": True})
        (self.root / "one.txt").unlink()
        self.assertEqual(reindex(root)[0]["previousEntries"], 4)

    def test_live_and_indexed_types_keep_aliases_and_compound_extensions(self):
        examples = {
            "photo.JpE": ("JpE", "jpeg", "images"),
            "song.OpUs": ("OpUs", "ogg", "audio"),
            "page.HTmL": ("HTmL", "html", "code"),
            "a.b.TaR.XZ": ("TaR.XZ", "tar.xz", "archives"),
            "a.tar.UnKnOwN": ("tar.UnKnOwN", None, "other"),
            ".tar.gz": ("gz", "gz", "archives"),
            ".profile": (None, None, "other"),
            "raw.very-long-suffix": ("very-long-suffix", None, "other"),
        }
        for name in examples:
            self.write(name)
        live = self.request("browse", self.root)
        self.scan()
        for rows, indexed in [(live, False), (self.listing(), True)]:
            self.assertCountEqual(names(rows), examples)
            for row in rows:
                ext, kind, category = examples[row["name"]]
                self.assertEqual(row["extension"], ext.lower() if indexed and ext else ext)
                self.assertEqual((row["fileType"], row["category"]), (kind, category))

    def test_browse_immediate_children_with_stable_ids_and_no_database(self):
        self.write("Nested/hidden.txt")
        photo = self.write("Photo.JPG", "data")
        rows = self.request("browse", self.root)
        self.assertEqual(len(rows), 2)
        image = next(row for row in rows if row["name"] == photo.name)
        self.assertEqual((image["category"], image["size"], image["rootId"]), ("images", 4, 0))
        photo.unlink()
        self.assertEqual(self.request("browse", self.root), [r for r in rows if r["name"] == "Nested"])
        self.assertFalse(self.db.exists())

    def test_lookup_folder_uses_most_specific_online_or_offline_root(self):
        target = self.write("My Files/Åland/item.txt").parent

        def lookup(path):
            return self.request("lookup-folder", path)

        root = self.scan()
        self.assertEqual(lookup(self.root)["trail"], [])
        found = lookup(target)
        self.assertEqual(found["rootId"], root)
        self.assertEqual(names(found["trail"]), ["My Files", "Åland"])
        self.assertEqual(
            self.request("folder-locations", [found["trail"][1]["id"]])[0]["trail"], found["trail"]
        )
        if os.name == "nt":
            self.assertEqual(lookup(target.as_posix().lower() + "/"), found)
        if sys.platform == "darwin" and str(target).startswith("/private/var/"):
            self.assertEqual(lookup(str(target)[len("/private") :]), found)
        self.assertEqual(lookup(str(self.root) + "-other"), {"error": "outside"})
        self.assertEqual(lookup(target / "item.txt"), {"error": "missing"})
        self.assertEqual(lookup(self.root / "absent"), {"error": "missing"})
        inner = self.scan(target.parent)
        self.assertEqual(lookup(target)["rootId"], inner)
        self.assertEqual(names(lookup(target)["trail"]), ["Åland"])
        self.offline(inner)
        self.assertEqual(lookup(target), {"error": "offline"})

    def test_scan_resolve_filter_and_reconcile_a_folder(self):
        for name in (
            "config.js",
            "my-config.js",
            "config.JPEG",
            "bundle.tar.gz",
            "unknown.ext",
            "percent%name",
        ):
            self.write(name, name)
        js = self.root / "config.js"
        os.utime(js, (1717747750.125, 1717747750.125))
        nested = self.write("nested/keep.txt", "keep").parent
        outside = self.write(self.base / "outside/outside.txt").parent
        self.directory_link(outside, self.root / "linked")
        result = self.invoke("scan", self.root, "--progress")
        self.assertEqual(json.loads(result.stderr.splitlines()[0]), {"entries": 0, "skipped": 0})
        self.assertEqual(json.loads(result.stdout), {"rootId": 1, "entries": 9, "skipped": 0})
        self.assertEqual([r["rootId"] for r in self.request("roots")], [1])
        original = self.listing()
        items = {row["name"]: row for row in original}
        parent = items["nested"]["id"]
        self.assertEqual(items["linked"]["kind"], "sym_link")
        self.assertIsNone(items["linked"]["size"])
        self.assertEqual(items["unknown.ext"]["category"], "other")
        self.assertEqual(items["bundle.tar.gz"]["fileType"], "tar.gz")
        self.assertEqual(names(self.listing("--parent", parent)), ["keep.txt"])
        config = items["config.js"]
        self.assertEqual(config["size"], js.stat().st_size)
        self.assertEqual(config["modifiedMs"], js.stat().st_mtime_ns // 1_000_000)
        self.reject("list", 1, "--parent", config["id"], error="FolderNotFound")
        file = self.search("keep.txt")[0]
        self.assertEqual(file["trail"], [{"id": parent, "name": "nested"}])
        resolved = self.request("resolve-file", 1, file["id"])
        self.assertTrue(display(resolved["root"]).endswith(str(self.root)))
        self.assertEqual(list(map(display, resolved["components"])), ["nested", "keep.txt"])
        self.assertIsNone(self.request("resolve-file", 1, parent))
        folder = self.request("resolve-entry", 1, parent)
        self.assertTrue(folder["isDirectory"])
        self.assertEqual(list(map(display, folder["components"])), ["nested"])
        self.assertEqual(self.request("resolve-entry", 1, file["id"]), dict(resolved, isDirectory=False))
        for action in ("resolve-entry", "resolve-file"):
            self.assertIsNone(self.request(action, 1, items["linked"]["id"]))
        self.assertIsNone(self.request("resolve-file", 1, file["id"], "--media-only"))
        image = items["config.JPEG"]["id"]
        self.assertEqual(
            self.request("resolve-file", 1, image, "--media-only"), self.request("resolve-file", 1, image)
        )
        self.assertEqual(
            names(self.search("CONFIG", "--category", "code", "--type", "javascript")),
            ["config.js", "my-config.js"],
        )
        self.assertEqual(self.search("config.js")[0]["trail"], [])
        self.assertEqual(names(self.search("config.js", "--limit", 1)), ["config.js"])
        for term in ("config.js", "fig.js"):
            self.assertEqual(names(self.search(term, "--limit", 1, "--offset", 1)), ["my-config.js"])
        for term in ("percent%na", "%"):
            self.assertEqual(names(self.search(term)), ["percent%name"])
        for term in ('"not an operator"', "outside.txt"):
            self.assertEqual(self.search(term), [])
        self.assertEqual(self.listing("--category", "images")[0]["fileType"], "jpeg")
        self.assertEqual(names(self.search("", "--category", "images")), ["config.JPEG"])
        self.assertEqual(names(self.search("", "--category", "other")), ["percent%name", "unknown.ext"])
        self.assertEqual(self.request("scan", self.root)["entries"], 9)
        self.assertEqual(self.listing(), original)
        if os.name != "nt" and os.getuid() != 0:
            nested.chmod(0)
            try:
                self.assertGreater(self.request("scan", self.root)["skipped"], 0)
                self.assertEqual(names(self.search("keep.txt")), ["keep.txt"])
            finally:
                nested.chmod(0o700)
        (self.root / "config.JPEG").rename(self.root / "config.mp3")
        (self.root / "unknown.ext").unlink()
        shutil.rmtree(nested)
        self.write(nested, "formerly a directory")
        self.assertEqual(self.scan(), 1)
        self.assertEqual(self.listing("--category", "images"), [])
        self.assertEqual(names(self.listing("--category", "audio")), ["config.mp3"])
        for term in ("unknown.ext", "keep.txt"):
            self.assertEqual(self.search(term), [])
        self.write("notes@inbox")
        self.write("notes[archive]")
        self.scan()
        self.assertEqual(names(self.search("notes@")), ["notes@inbox"])

    def test_thumbnail_batch_resolves_images_video_and_pdfs_in_order(self):
        for name in ("Summer.PNG", "Clip.mp4", "Book.PDF", "Notes.txt", "Frames/雪.jpg"):
            self.write(name)
        self.scan()
        items = self.items()
        nested = self.listing("--parent", items["Frames"])[0]["id"]
        ids = [
            items["Summer.PNG"],
            items["Frames"],
            items["Book.PDF"],
            items["Notes.txt"],
            nested,
            1234567,
            items["Clip.mp4"],
            nested,
        ]
        resolved = self.request("resolve-entries", 1, ids, "--thumbnails")
        self.assertEqual(
            resolved,
            [None if i in (1, 3, 5) else self.request("resolve-file", 1, item) for i, item in enumerate(ids)],
        )
        self.assertIsNone(self.request("resolve-file", 1, items["Book.PDF"], "--media-only"))
        normal = self.request("resolve-entries", 1, ids)
        self.assertTrue(normal[1]["isDirectory"])
        self.assertFalse(normal[3]["isDirectory"])
        self.reject("resolve-entries", 1, [1], "--unsupported", error="Usage:")
        self.reject("resolve-entries", 1, [nested] * 513, "--thumbnails", error="Usage:")

    def test_initial_batch_boundaries_and_insert_triggers_across_roots(self):
        expected = []
        for prefix in ("one", "two"):
            root = self.base / prefix
            # Cross the 128-row checkpoint and leave a partial batch at commit.
            for i in range(193):
                expected.append(self.write(root / f"{prefix}-{i}-qz-orchid.txt").name)
            root_id = self.scan(root)
            for term in ("qz", "orchid"):
                hits = self.search(term, "--limit", 500)
                self.assertCountEqual(names(hits), expected)
                self.assertEqual(sum(r["rootId"] == root_id for r in hits), 193)
            with self.connection() as db:
                if prefix == "one":
                    db.executescript("""
                        CREATE TABLE observed(entry_id INTEGER PRIMARY KEY);
                        CREATE TRIGGER observe_insert AFTER INSERT ON entries BEGIN
                            INSERT INTO observed VALUES (new.id);
                        END;
                    """)
                else:
                    self.assertEqual(db.execute("SELECT COUNT(*) FROM observed").fetchone()[0], 193)

    def test_repeated_characters_retain_adjacent_pairs(self):
        original = self.write("bookkeeper-東東.txt")
        self.scan()
        for term in ("o", "oo", "ok", "kk", "ke", "ee", "er", "東東", "東."):
            self.assertEqual(names(self.search(term)), [original.name])
        self.request("rename", 1, self.search("oo")[0]["id"], "jazz.txt")
        self.assertEqual(self.search("oo"), [])
        self.assertEqual(names(self.search("zz")), ["jazz.txt"])

    def test_worker_interleaves_pages_and_recovers_from_missing_folders(self):
        for name in ("a.rs", "b.rs", "c.rs", "d.png"):
            self.write("Nested/" + name)
        self.scan()
        folders = self.listing()
        parent = folders[0]["id"]
        page = {"category": "code", "sort": {"column": "name", "direction": "desc"}, "limit": 1, "offset": 1}
        batch = self.server(
            [
                {"root": 1, "page": {}},
                {"root": 1, "parent": parent, "page": page},
                {"root": 1, "parent": -1, "page": {}},
                {"root": 1, "term": "", "page": {}},
                {"root": 1, "parent": parent + 100, "page": {}},
                {"term": "a.rs", "page": {}},
                {"root": 1, "parent": parent, "page": {}},
            ]
        )
        self.assertEqual(
            batch,
            [
                folders,
                self.listing(
                    "--parent",
                    parent,
                    "--category",
                    "code",
                    "--sort",
                    "name",
                    "--direction",
                    "desc",
                    "--limit",
                    1,
                    "--offset",
                    1,
                ),
                {"error": "InvalidArguments"},
                {"error": "InvalidArguments"},
                {"error": "FolderNotFound"},
                self.search("a.rs"),
                self.listing("--parent", parent),
            ],
        )

    def test_folder_sizes_sum_descendants_and_follow_reindex(self):
        (self.root / "empty").mkdir()
        self.write("ignored.txt", "outside the folder")
        self.write("folder/file.txt", "12345")
        nested = self.write("folder/child/nested.txt", "123")
        self.directory_link(nested.parent, self.root / "folder/link")
        self.scan()
        ids = self.items()
        folder, empty = str(ids["folder"]), str(ids["empty"])
        self.assertEqual(self.request("folder-sizes", 1, list(ids.values())), {folder: 8, empty: 0})
        self.assertEqual(self.request("folder-sizes", 2, [ids["folder"]]), {})
        nested.write_bytes(b"12345678")
        self.request("reindex", 1)
        self.assertEqual(self.request("folder-sizes", 1, list(ids.values())), {folder: 13, empty: 0})

    def test_saved_totals_survive_reopens_and_file_folder_replacements(self):
        self.write("Parent/other", "abc")
        leaf = self.write("Parent/tree/sub/file", "12345")
        self.scan()

        def verify(expected):
            # Each request reopens SQLite. A normal page should already
            # include the same total as the search and size APIs.
            folder, = self.listing()
            self.assertEqual(folder["size"], expected)
            self.assertEqual(self.search("Parent")[0]["size"], expected)
            with self.connection() as db:
                self.assertEqual(db.execute("SELECT size FROM entries WHERE id=?", [folder["id"]]).fetchone(), (expected,))

        verify(8)
        self.request("reindex", 1)
        verify(8)
        tree = leaf.parent.parent
        shutil.rmtree(tree)
        tree.write_bytes(b"xx")
        self.request("reindex", 1)
        verify(5)
        tree.unlink()
        self.write("Parent/tree/deeper/new", "abcdef")
        self.request("reindex", 1)
        verify(9)
        shutil.rmtree(tree)
        self.request("reindex", 1)
        verify(3)

    def test_upgrade_builds_totals_offline_with_children_older_than_parents(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, x'2f');
            INSERT INTO entries(id, root_id, parent_id, name, kind, size, category, generation) VALUES
                (7, 1, NULL, x'41', 'directory', NULL, 'other', 1),
                (4, 1,    7, x'42', 'directory', NULL, 'other', 1),
                (1, 1,    4, x'43', 'file', 24, 'other', 1),
                (2, 1,    4, x'44', 'sym_link', 17, 'other', 1),
                (3, 1,    7, x'45', 'file', NULL, 'other', 1),
                (5, 1,    7, x'46', 'file', 8, 'other', 1),
                (6, 1,    7, x'47', 'directory', NULL, 'other', 1);
        """)
        self.assertIsNone(self.listing()[0]["size"])
        self.assertEqual(self.listing("--sort", "size")[0]["size"], 32)
        paused = self.db.with_name(self.db.name + ".sync-paused")
        paused.touch()
        self.assertTrue(self.request("discard-interrupted", "--startup"))
        self.assertTrue(paused.exists())
        self.assertEqual(self.listing()[0]["size"], 32)
        self.assertEqual(self.request("folder-sizes", 1, [7, 4, 6]), {"7": 32, "4": 24, "6": 0})

    def test_failed_folder_update_rolls_back_the_batch_and_pending_totals(self):
        leaf = self.write("outer/inner/payload", "before")
        self.scan()
        leaf.write_bytes(b"updated")
        self.write("outer/inner/another", "123")
        with self.connection() as db:
            db.executescript("""
                CREATE TRIGGER stop_total BEFORE UPDATE OF size ON entries
                WHEN old.kind='directory' AND new.size <> old.size
                BEGIN SELECT RAISE(ABORT, 'forced total failure'); END;
            """)
            self.reject("reindex", 1, error="forced total failure")
            self.assertEqual(self.listing()[0]["size"], 6)
            self.assertEqual(self.search("payload")[0]["size"], 6)
            self.assertEqual(self.search("another"), [])
            self.assertEqual(db.execute("SELECT * FROM folder_deltas").fetchall(), [])
            db.execute("DROP TRIGGER stop_total")
            self.request("reindex", 1)
            self.assertEqual(self.listing()[0]["size"], 10)
            self.assertEqual(db.execute("SELECT * FROM folder_deltas").fetchall(), [])

    def test_worker_size_sort_and_selection_track_the_same_totals(self):
        nested = self.write("alpha/sub/deep/data", "123")
        self.write("beta/data", "12345")
        self.write("empty/zero", "")
        self.directory_link(self.root / "beta", self.root / "alpha/link")
        self.scan()
        ids = self.items()
        options = ("--sort", "size", "--direction", "desc")
        sizes = {"read": {"sizes": {"root": 1, "ids": [*ids.values(), 999999]}}}
        page = {"root": 1, "page": {"sort": {"column": "size", "direction": "desc"}}}

        def verify(order, expected):
            totals, rows, repeated = self.server([sizes, page, sizes])
            self.assertEqual(totals, {str(ids[key]): value for key, value in zip(order, expected)})
            self.assertEqual(repeated, totals)
            self.assertEqual(names(rows), order)
            self.assertEqual([row["size"] for row in rows], expected)
            for offset, row in enumerate(rows):
                self.assertEqual(
                    self.listing(*options, "--locate", row["id"]),
                    {"offset": offset, "total": len(rows)},
                )

        verify(["beta", "alpha", "empty"], [5, 3, 0])
        nested.write_bytes(b"12345678")
        self.request("reindex", 1)
        verify(["alpha", "beta", "empty"], [8, 5, 0])

    def test_worker_metadata_is_bounded_and_interleaves_with_pages(self):
        self.write("photos/nested/file.png", "photo")
        self.scan()
        folder = self.items()["photos"]
        sizes = {"read": {"sizes": {"root": 1, "ids": [folder]}}}
        invalid = [
            {**sizes, "page": {}},
            {**sizes, "term": "file"},
            {"read": {"locations": [folder, -1]}},
            {"read": {"locations": [folder] * 1001}},
            {"read": {"sizes": {"root": 0, "ids": [folder]}}},
            {"read": {"sizes": {"root": 1, "ids": [0]}}},
        ]
        results = self.server([
            {"read": {"roots": {}}},
            {"read": {"locations": [folder]}},
            sizes,
            *invalid,
            {"read": {"sizes": {"root": 2, "ids": [folder]}}},
            {"root": 1, "page": {}},
            {"term": "file", "page": {}},
        ])
        self.assertEqual(results, [
            self.request("roots"),
            self.request("folder-locations", [folder]),
            {str(folder): 5},
            *[{"error": "InvalidArguments"} for _ in invalid],
            {},
            self.listing(),
            self.search("file"),
        ])

    def test_same_database_name_in_other_directories_is_indexed(self):
        internal = self.root / "internal"
        internal.mkdir()
        self.db = internal / "index.sqlite"
        self.write("index.sqlite", "unrelated")
        self.assertEqual(self.request("scan", self.root), {"rootId": 1, "entries": 2, "skipped": 0})
        self.assertEqual(names(self.search("index.sqlite")), ["index.sqlite"])
        self.assertEqual(self.request("scan", internal), {"rootId": 2, "entries": 0, "skipped": 0})
        roots = self.request("roots")
        self.assertEqual([r["rootId"] for r in roots], [2, 1])
        self.assertTrue(roots[0]["path"].endswith(str(internal)))
        self.reject("list", 2, "--parent", self.items()["internal"], error="FolderNotFound")
        self.assertIsNone(self.request("resolve-file", 2, self.search("index.sqlite")[0]["id"]))

    def test_removal_preserves_files_other_roots_and_old_ids(self):
        kept = self.write("keep.txt", "indexed file")
        other = self.scan(self.write(self.base / "second/other.txt").parent)
        root = self.scan()
        before = self.search("keep.txt")[0]["id"]
        self.write("new.txt")
        self.assertFalse(self.search("new.txt"))
        self.assertEqual(self.request("reindex", root)["rootId"], root)
        self.assertEqual(len(self.search("new.txt")), 1)
        self.assertEqual(self.search("keep.txt")[0]["id"], before)
        disconnected = self.root.rename(self.base / "disconnected")
        self.reject("reindex", root, error="LocationUnavailable")
        self.assertEqual(self.search("keep.txt")[0]["id"], before)
        self.assertTrue(self.request("remove-root", root))
        self.assertFalse(self.request("remove-root", root))
        self.assertEqual([r["rootId"] for r in self.request("roots")], [other])
        self.assertEqual(self.search("keep.txt"), [])
        self.assertEqual(len(self.search("other.txt")), 1)
        disconnected.rename(self.root)
        self.assertEqual(kept.read_bytes(), b"indexed file")
        self.reject("reindex", root, error="RootNotFound")
        added = self.scan()
        self.assertGreater(added, root)
        self.assertFalse(self.request("remove-root", root))
        self.assertEqual(self.search("keep.txt")[0]["rootId"], added)
