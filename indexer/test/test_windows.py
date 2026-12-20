"""Platform-specific engine contracts, skipped in full on other hosts."""

import ctypes
import json
import os
import unittest
from contextlib import contextmanager
from pathlib import Path

from fixture import EngineTest, argument, names


def short_path(path):
    get_short = ctypes.WinDLL("kernel32", use_last_error=True).GetShortPathNameW
    buf = ctypes.create_unicode_buffer(32768)
    if not 0 < get_short(str(path), buf, len(buf)) < len(buf):
        raise ctypes.WinError(ctypes.get_last_error())
    alias = Path(buf.value)
    if "~" not in alias.name or alias.name == path.name:
        raise unittest.SkipTest("The test volume did not generate an 8.3 alias")
    return alias


@contextmanager
def locked(file, sharing=0):
    from ctypes import wintypes

    api = ctypes.WinDLL("kernel32", use_last_error=True)
    create = api.CreateFileW
    create.restype = wintypes.HANDLE
    create.argtypes = [
        wintypes.LPCWSTR,
        wintypes.DWORD,
        wintypes.DWORD,
        wintypes.LPVOID,
        wintypes.DWORD,
        wintypes.DWORD,
        wintypes.HANDLE,
    ]
    close = api.CloseHandle
    close.argtypes = [wintypes.HANDLE]
    handle = create(str(file), 0x80000000, sharing, None, 3, 0, None)
    if handle == wintypes.HANDLE(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield
    finally:
        close(handle)


@unittest.skipUnless(os.name == "nt", "Windows filesystem")
class WindowsScan(EngineTest):
    def test_short_and_long_paths_share_the_index_and_entry_ids(self):
        root = self.root / "Indexed Documents"
        nested = self.write(root / "Some Files/read me.txt").parent
        short = short_path(root)
        child = short_path(nested)
        root_id = self.scan(short)
        self.assertEqual(self.request("roots")[0]["path"], str(root))
        found = self.request("lookup-folder", nested)
        self.assertEqual(names(found["trail"]), ["Some Files"])
        self.assertEqual(self.request("lookup-folder", child), found)
        self.assertEqual(self.request("lookup-folder", child.as_posix()), found)
        self.assertEqual(self.request("lookup-folder", child / "missing/leaf"), {"error": "missing"})
        self.assertEqual(self.request("lookup-folder", child / "missing~1/leaf"), {"error": "missing"})
        self.assertEqual(self.scan(root), root_id)

        # Older databases kept the spelling returned by the opened handle.
        with self.connection() as db:
            db.execute("UPDATE roots SET path = ? WHERE id = ?", (bytes(short), root_id))
        self.assertEqual(self.request("lookup-folder", nested)["trail"], found["trail"])
        self.assertEqual(self.request("reindex", root_id)["rootId"], root_id)
        self.assertEqual(self.scan(root), root_id)
        self.assertEqual(self.request("roots")[0]["path"], str(root))
        self.assertEqual(self.request("lookup-folder", child)["trail"], found["trail"])
        self.assertEqual(len(self.request("roots")), 1)
        self.offline(root_id)
        self.assertEqual(self.request("lookup-folder", child), {"error": "offline"})

    def test_long_alias_expansion_and_literal_tildes(self):
        root = self.root / "Indexed Documents"
        folder = root.joinpath(*(f"Folder {i} " + "x" * 75 for i in range(7)))
        folder.mkdir(parents=True)
        literal = folder / "draft~old"
        literal.mkdir()
        self.scan(root)
        expected = self.request("lookup-folder", literal)
        self.assertEqual(names(expected["trail"])[-1], literal.name)
        self.assertEqual(self.request("lookup-folder", short_path(folder) / literal.name), expected)

    def test_database_exclusions_apply_through_short_directory_names(self):
        profile = self.write("Application Data/config.json").parent
        self.db = short_path(profile) / "index.sqlite"
        self.write("Application Data/ordinary.txt")
        self.scan()
        folder = self.items()[profile.name]
        self.assertEqual(names(self.listing("--parent", folder)), ["ordinary.txt"])
        self.reject("rename", 1, folder, "Moved", error="EntryUnavailable")
        self.assertEqual(self.request("scan", profile)["entries"], 1)

    def test_grouped_changes_match_disk_beyond_the_directory_read_budget(self):
        import msvcrt

        wide = self.root / "wide"
        wide.mkdir()
        for i in range(3000):
            (wide / f"stable-{i:04}.txt").touch()
        old = [self.write(f"small/old-{i:02}.txt") for i in range(24)]
        self.scan()
        _, log = self.start_worker()
        self.wait_for(lambda: "Synced root" in log(), "worker did not attach")

        with self.connection() as db:
            def stable():
                return db.execute(
                    "SELECT id, generation FROM entries WHERE name = ?", [b"stable-0000.txt"]
                ).fetchone()

            def files():
                return dict(db.execute("SELECT CAST(name AS TEXT), size FROM entries WHERE kind='file'"))

            original = stable()
            self.assertIsNotNone(original)
            with Path(f"{self.db}.scan-lock").open("r+b") as lock:
                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
                # The leading names fit in the bulk read. The trailing ones
                # are beyond 64 * 40 entries and require individual queries.
                for i in range(40):
                    prefix = "A" if i < 10 else "Z"
                    (wide / f"{prefix}-{i:02}.bin").write_bytes(bytes(i))
                for i, path in enumerate(old):
                    path.rename(path.with_name(path.name.upper()))
                    self.write(f"small/{i}.tmp", bytes(50 + i)).replace(path.with_suffix(".log"))

            expected = {p.name: p.stat().st_size for p in self.root.glob("*/*")}
            self.wait_for(lambda: files() == expected, "stale names or incorrect grouped metadata")
            self.assertEqual(stable(), original, "unrelated siblings were rewritten")
            self.assertEqual(log().count("Synced root"), 1)

    def test_nested_case_only_renames_do_not_restore_the_old_ancestor(self):
        import msvcrt

        child = self.write("Area/Working/nested/note.txt")
        self.scan()
        _, log = self.start_worker()
        self.wait_for(lambda: "Synced root" in log(), "worker did not attach")
        with Path(f"{self.db}.scan-lock").open("r+b") as lock:
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            child.rename(child.with_name("NOTE.txt"))
            parent = child.parent.parent
            parent.rename(parent.with_name("working"))

        def exact_path():
            return [
                [p["name"] for p in r["trail"]] + [r["name"]] for r in self.search("note.txt")
            ] == [["Area", "working", "nested", "NOTE.txt"]]

        self.wait_for(exact_path, "stale ancestor after a nested case-only rename")
        self.assertEqual(names(self.listing("--parent", self.items()["Area"])), ["working"])

    def test_change_batches_use_disk_names_and_metadata_with_an_exclusive_handle(self):
        import msvcrt

        stable = self.write("stable.txt")
        before = self.write("original.txt")
        self.scan()
        _, log = self.start_worker()
        self.wait_for(lambda: "Synced root" in log(), "worker did not attach")
        stable_id = self.items()[stable.name]

        # Release pending events only after the new file is locked. The
        # case-only rename in the same batch needs an unfiltered parent read.
        with Path(f"{self.db}.scan-lock").open("r+b") as lock:
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            source = self.write("busy.txt", "locked data")
            renamed = before.rename(self.root / "ORIGINAL.txt")
            with locked(source):
                msvcrt.locking(lock.fileno(), msvcrt.LK_UNLCK, 1)
                self.wait_for(
                    lambda: set(self.items()) == {stable.name, source.name, renamed.name},
                    "missing siblings or stale name",
                )
                self.assertEqual(self.search(source.name)[0]["size"], 11)
                self.assertEqual(self.items()[stable.name], stable_id)

    def test_sync_moved_tree_replacements_and_junctions(self):
        self.write("target/obsolete.txt")
        self.scan()
        _, log = self.start_worker()
        self.wait_for(lambda: "Synced root" in log(), "worker did not attach")
        incoming = self.write(self.base / "new/nested/fresh.txt").parent.parent
        target = self.root / "target"
        target.rename(self.base / "old")
        incoming.rename(target)
        self.wait_for(
            lambda: self.search("fresh.txt") and not self.search("obsolete.txt"),
            "replacement subtree was not refreshed",
        )
        target.rename(self.base / "away")
        self.directory_link(self.base / "old", target)
        self.wait_for(
            lambda: any(r["name"] == "target" and r["kind"] == "sym_link" for r in self.listing()),
            "replacement junction was not recorded",
        )
        self.assertEqual(self.search("fresh.txt"), [])
        self.assertEqual(self.search("obsolete.txt"), [])

    def test_directory_queries_match_across_buffers_links_and_exclusive_locks(self):
        for i in range(220):
            self.write(f"Document-{i}-測試-😀-{'x' * 95}.txt", bytes(i))
        source = self.write("shared.bin", b"do not open")
        os.link(source, self.root / "other-name.bin")
        target = self.write(self.base / "outside" / "outside.txt").parent
        self.directory_link(target, self.root / "shortcut")
        self.write("folder/nested.md")
        env = {k: v for k, v in os.environ.items() if not k.startswith("JFFI_")}

        def read(legacy):
            flags = dict(env, JFFI_LEGACY_DIRECTORY_INFO="1") if legacy else env
            self.db = self.base / f"entries-{legacy}.sqlite"
            listing = self.request("browse", self.root, env=flags)
            summary = self.request("scan", self.root, env=flags)
            self.assertEqual(summary, {"rootId": 1, "entries": 225, "skipped": 0})
            with self.connection() as db:
                rows = db.execute("SELECT * FROM entries ORDER BY id").fetchall()
            return listing, rows

        with locked(source):
            previous, old_rows = read(True)
            listing, rows = read(False)
        self.assertCountEqual(listing, previous)
        self.assertEqual(rows, old_rows)
        self.assertEqual(len(listing), 224)
        by_name = {r["name"]: r for r in listing}
        self.assertEqual(by_name["shortcut"]["kind"], "sym_link")
        self.assertEqual(by_name["shared.bin"]["size"], 11)
        self.assertEqual(by_name["other-name.bin"]["size"], 11)
        self.assertEqual(self.search("outside"), [])

    def test_live_directory_timestamps_and_filenames_across_mixed_batches(self):
        children = []
        for i in range(145):
            folder = self.root / f"{i:03}-folder-東京-😀"
            folder.mkdir()
            stamp = 1_700_000_000 + i
            os.utime(folder, (stamp, stamp))
            if i % 2:
                # The parent listing can retain the old timestamp on NTFS.
                self.write(folder / "new.txt")
            children.append(folder)
            children.append(self.write(f"{i:03}-résumé.txt", bytes(i)))

        request = {"read": {"browse": self.root}}
        first, second = self.server([request, request])
        expected = {}
        for child in children:
            stat = child.stat()
            is_dir = child.is_dir()
            expected[child.name] = (
                "directory" if is_dir else "file",
                None if is_dir else stat.st_size,
                stat.st_mtime_ns // 1_000_000,
            )
        for rows in (first, second, self.request("browse", self.root)):
            self.assertEqual(len(rows), len(expected))
            self.assertEqual({
                row["name"]: (row["kind"], row["size"], row["modifiedMs"]) for row in rows
            }, expected)
        self.assertFalse(self.db.exists())

    def test_bulk_metadata_across_batches_and_exclusive_locks(self):
        files = [self.write(f"entry-{i}-東京.txt", "content") for i in range(400)]
        item = files[350]
        os.utime(item, (1704164645.123, 1704164645.123))
        with locked(item):
            self.assertEqual(self.request("scan", self.root), {"rootId": 1, "entries": 400, "skipped": 0})
        with self.connection() as db:
            rows = {
                name: (size, stamp)
                for name, size, stamp in db.execute("SELECT CAST(name AS TEXT),size,modified_ms FROM entries")
            }
        self.assertCountEqual(rows, [f.name for f in files])
        self.assertEqual(rows[item.name], (7, item.stat().st_mtime_ns // 1_000_000))

    def test_folder_scan_keeps_both_hard_links_without_volume_reader(self):
        first = self.write("first.txt", "two names")
        (self.root / "nested").mkdir()
        os.link(first, self.root / "nested/second.txt")
        result = self.invoke("scan", self.root, env=dict(os.environ, JFFI_SCAN_STATS="1"))
        self.assertIn("scanner=directory", result.stderr)
        self.assertIn("mft_entries=0 directory_entries=3", result.stderr)
        with self.connection() as db:
            rows = db.execute(
                "SELECT CAST(name AS TEXT),size FROM entries WHERE kind='file' ORDER BY name"
            ).fetchall()
        self.assertEqual(rows, [("first.txt", 9), ("second.txt", 9)])

    def test_reindex_prunes_only_finished_directories_and_commits_once(self):
        branches = range(10)
        pools = (0, 1, 4, 8)
        for i in branches:
            for j in range(650 if i == 0 else 132):
                self.write(f"part-{i}/nested/f-{j}-東京.txt")
            self.write(f"part-{i}/empty/removed.txt")
        self.write("missing-root.txt")
        # Assign identical IDs in all starting snapshots.
        env = {k: v for k, v in os.environ.items() if not k.startswith("JFFI_")}
        serial = dict(env, JFFI_SCAN_STATS="1", JFFI_DISABLE_PIPELINE="1")
        for readers in pools:
            self.db = self.base / f"snapshot-{readers}.sqlite"
            self.request("scan", self.root, env=serial)
        for i in branches:
            (self.root / f"part-{i}/empty/removed.txt").unlink()
            (self.root / f"part-{i}/nested/f-76-東京.txt").unlink()
            self.write(f"part-{i}/nested/f-111-東京.txt", "changed")
        (self.root / "missing-root.txt").unlink()
        self.write("part-2/nested/new.txt")

        def snapshot():
            with self.connection() as db:
                return db.execute("SELECT * FROM entries ORDER BY id").fetchall()

        for readers in pools:
            self.db = self.base / f"snapshot-{readers}.sqlite"
            flags = dict(env, JFFI_SCAN_STATS="1", JFFI_SCAN_READERS=str(readers)) if readers else serial
            result = self.invoke("reindex", 1, "--progress", env=flags)
            self.assertIn("pipeline=true" if readers else "pipeline=false", result.stderr)
            if readers:
                self.assertIn(f"readers={readers}", result.stderr)
            self.assertIn("batches=1 ", result.stderr)
            self.assertEqual(self.search("removed"), [])
            self.assertEqual(self.search("missing-root"), [])
            self.assertEqual(names(self.search("new.txt")), ["new.txt"])
            if readers == 0:
                expected = snapshot()
            else:
                self.assertEqual(snapshot(), expected)
            self.assertEqual(json.loads(result.stdout), {"rootId": 1, "entries": len(expected), "skipped": 0})

    def test_incomplete_reindex_preserves_children_beyond_the_directory_limit(self):
        self.root.joinpath(*(["d"] * 256)).mkdir(parents=True)
        self.write("saved.txt")
        self.scan()
        # Simulate a previously known child of the folder where the walk stops.
        with self.connection() as db:
            deepest = db.execute("SELECT max(id) FROM entries WHERE kind='directory'").fetchone()[0]
            db.execute("UPDATE entries SET parent_id=? WHERE name=?", (deepest, b"saved.txt"))
        (self.root / "saved.txt").unlink()
        self.assertEqual(self.request("reindex", 1), {"rootId": 1, "entries": 256, "skipped": 1})
        with self.connection() as db:
            self.assertEqual(
                db.execute("SELECT name FROM entries WHERE parent_id=?", (deepest,)).fetchall(),
                [(b"saved.txt",)],
            )

    def test_reindex_failure_during_root_pruning_rolls_back_nested_changes(self):
        self.write("old-root.txt")
        self.write("branch/old-leaf.txt")
        self.write("branch/stable.txt")
        root = self.scan()
        (self.root / "old-root.txt").unlink()
        (self.root / "branch/old-leaf.txt").unlink()
        self.write("branch/new-leaf.txt")
        with self.connection() as db:
            before = db.execute("SELECT * FROM entries ORDER BY id").fetchall()
            db.executescript("""
                CREATE TRIGGER reject_root_prune BEFORE DELETE ON entries WHEN old.parent_id IS NULL
                BEGIN SELECT RAISE(ABORT, 'root prune refused'); END;
            """)
        self.reject("reindex", root, error="root prune refused")
        with self.connection() as db:
            self.assertEqual(db.execute("SELECT * FROM entries ORDER BY id").fetchall(), before)
            db.execute("DROP TRIGGER reject_root_prune")
        self.assertEqual(names(self.search("old-leaf")), ["old-leaf.txt"])
        self.assertEqual(self.search("new-leaf"), [])
        self.request("reindex", root)
        self.assertEqual(self.search("old-leaf"), [])
        self.assertEqual(names(self.search("new-leaf")), ["new-leaf.txt"])

    def test_case_only_rename_keeps_identities_and_can_be_undone(self):
        self.write("Assets/notes.txt", "contents")
        self.write("Åland.txt", "sample")
        self.scan()
        changes = [
            {
                "entryId": row["id"],
                "oldName": row["name"],
                "newName": row["name"].upper(),
                "isDirectory": row["kind"] == "directory",
            }
            for row in self.listing()
        ]
        batch = ("rename-batch", 1, 0)
        before = self.request(*batch, "--check", data=changes)
        self.assertCountEqual(os.listdir(self.root), ["Assets", "Åland.txt"])
        after = self.request(*batch, data=[dict(r, expected=before[i]) for i, r in enumerate(changes)])
        self.assertCountEqual(os.listdir(self.root), ["ASSETS", "ÅLAND.TXT"])
        self.assertEqual(
            [(r["id"], r["name"]) for r in self.listing()], [(r["entryId"], r["newName"]) for r in changes]
        )
        self.assertEqual((self.root / "ASSETS/notes.txt").read_bytes(), b"contents")
        self.request(
            *batch,
            data=[
                dict(r, oldName=r["newName"], newName=r["oldName"], expected=after[i])
                for i, r in enumerate(changes)
            ],
        )
        self.assertCountEqual(os.listdir(self.root), ["Assets", "Åland.txt"])
        self.assertEqual((self.root / "Åland.txt").read_bytes(), b"sample")

    def test_batch_rename_rolls_back_on_late_sharing_violation(self):
        for name in ("one", "three", "two"):
            self.write(name, name)
        self.scan()
        rows = self.listing()
        changes = [
            {
                "entryId": r["id"],
                "oldName": r["name"],
                "newName": r["name"] + ".txt" if i else r["name"].upper(),
                "isDirectory": False,
            }
            for i, r in enumerate(rows)
        ]
        batch = ("rename-batch", 1, 0)
        marks = self.request(*batch, "--check", data=changes)
        with locked(self.root / rows[-1]["name"], sharing=3):
            error = self.reject(
                *batch, data=[dict(item, expected=marks[i]) for i, item in enumerate(changes)]
            )
            self.assertRegex(error, "AccessDenied|FileBusy|SharingViolation")
        self.assertCountEqual(os.listdir(self.root), ["one", "three", "two"])
        self.assertEqual(self.listing(), rows)


def refused(error):
    return {"moved": False, "error": error, "receipt": None}


COPIED = {"moved": True, "error": None, "receipt": None}


@unittest.skipUnless(os.name == "nt", "Windows external imports")
class WindowsImport(EngineTest):
    def setUp(self):
        super().setUp()
        self.db = self.base / "App data/index.sqlite"
        self.db.parent.mkdir()
        self.target = self.root / "Target"
        self.target.mkdir()
        self.source = self.base / "External"
        self.source.mkdir()
        self.scan()
        self.parent = self.items()["Target"]

    def apply(self, items, *flags, parent=None, dest=1):
        return self.request(
            "import-files", dest, self.parent if parent is None else parent, *flags, data=items
        )

    def check(self, paths, error=None):
        marks = self.apply(paths, "--check")
        self.assertEqual(len(marks), len(paths))
        for mark in marks:
            self.assertEqual(mark["error"], error)
            self.assertRegex(mark["expected"], r"^[0-9a-f]{16}$")
        return [{"path": p, "expected": marks[i]["expected"]} for i, p in enumerate(paths)]

    def revision(self):
        return Path(str(self.db) + ".sync-revision").read_bytes()

    def test_short_paths_cannot_bypass_import_boundaries(self):
        private = self.write(self.db.parent / "Private Notes.txt")
        indexed = self.write(self.base / "Other Index/Indexed Document.txt")
        self.scan(indexed.parent)
        self.assertEqual(
            self.apply([short_path(private), short_path(indexed), short_path(indexed.parent)]),
            [refused("EntryUnavailable"), refused("OverlappingRoots"), refused("ContainsIndexedRoot")],
        )
        self.assertEqual(os.listdir(self.target), [])
        ordinary = self.write(self.source / "Original Name.txt", "keep")
        ready = self.check([short_path(ordinary)])
        self.assertEqual(self.apply(ready, "--checked"), [COPIED])
        self.assertEqual((self.target / ordinary.name).read_bytes(), b"keep")

    def test_nested_import_is_independent_and_updates_search_and_timestamps(self):
        folder = self.source / "Åland 📁"
        (folder / "Nested/Empty").mkdir(parents=True)
        draft = self.write(folder / "Nested/draft.md", "draft")
        payload = bytes([127]) * (512 * 1024)
        photo = self.write(self.source / "Photo.JPG", payload)
        for path in (photo, folder, draft):
            os.utime(path, (1704164645, 1704164645))
        before = self.revision()
        ready = self.check([photo, folder])
        self.assertEqual(os.listdir(self.target), [])
        self.assertEqual(self.revision(), before)
        self.assertEqual(self.apply(ready, "--checked"), [COPIED, COPIED])
        self.assertNotEqual(self.revision(), before)
        self.assertEqual((self.target / photo.name).read_bytes(), payload)
        self.assertEqual((self.target / folder.name / "Nested/draft.md").read_bytes(), b"draft")
        self.assertEqual(os.listdir(self.target / folder.name / "Nested/Empty"), [])
        entries = self.listing("--parent", self.parent)
        self.assertEqual(len(entries), 2)
        self.assertEqual(next(r for r in entries if r["name"] == photo.name)["category"], "images")
        for entry in entries:
            self.assertEqual(entry["modifiedMs"], 1704164645000)
            self.assertEqual((self.target / entry["name"]).stat().st_mtime, 1704164645)
        (hit,) = self.search("draft.md")
        self.assertEqual((hit["rootId"], hit["modifiedMs"]), (1, 1704164645000))
        self.assertEqual(names(hit["trail"]), ["Target", folder.name, "Nested"])
        self.write(self.target / photo.name, "edited copy")
        self.write(self.target / folder.name / "Nested/draft.md", "edited copy")
        self.assertEqual(photo.read_bytes(), payload)
        self.assertEqual(draft.read_bytes(), b"draft")
        empty = self.write(self.source / "empty.txt", "")
        self.assertEqual(self.apply([empty.as_posix()], parent=0), [COPIED])
        self.assertEqual((self.root / empty.name).read_bytes(), b"")
        self.assertIsNone(self.search(empty.name)[0]["parentId"])

    def test_partial_import_never_merges_or_replaces(self):
        paths = [self.source / n for n in ("ok.txt", "blocked.txt", "tree", "stale.txt", "last.txt")]
        for path in paths:
            if path.name != "tree":
                self.write(path, "original")
        child = self.write(paths[2] / "child.txt", "child")
        stale = self.write(self.target / "stale.txt", "indexed")
        self.scan()
        stale.unlink()
        self.write(self.target / "tree/keep.txt", "kept")
        protected = self.write(self.target / "BLOCKED.TXT", "keep file")
        exists = refused("PathAlreadyExists")
        self.assertEqual(
            self.apply([*paths, paths[0]]), [COPIED, exists, exists, refused("NameInUse"), COPIED, exists]
        )
        self.assertEqual(protected.read_bytes(), b"keep file")
        self.assertEqual(os.listdir(self.target / "tree"), ["keep.txt"])
        self.assertEqual(child.read_bytes(), b"child")
        self.assertEqual(paths[1].read_bytes(), b"original")
        self.assertCountEqual(os.listdir(self.target), ["BLOCKED.TXT", "last.txt", "ok.txt", "tree"])
        self.assertCountEqual(
            names(self.listing("--parent", self.parent)), ["last.txt", "ok.txt", "stale.txt"]
        )
        before = self.revision()
        self.assertEqual(self.apply(paths[:2]), [exists, exists])
        self.assertEqual(self.revision(), before)

    def test_keep_both_requires_explicit_choice_and_unchanged_source(self):
        for directory in (self.source, self.target):
            for name in ("project.v1/note.txt", "draft.md", "changed.txt"):
                self.write(directory / name, "new" if directory == self.source else "old")
        paths = [self.source / n for n in ("project.v1", "draft.md", "changed.txt")]
        retry = self.check(paths, "PathAlreadyExists")
        self.assertEqual(self.apply(retry, "--checked"), [refused("PathAlreadyExists")] * 3)
        paths[2].write_bytes(b"updated while waiting")
        self.assertEqual(
            self.apply(retry, "--checked", "--keep-both"), [COPIED, COPIED, refused("EntryChanged")]
        )
        for name, value in [
            ("draft.md", b"old"),
            ("draft (2).md", b"new"),
            ("project.v1/note.txt", b"old"),
            ("project.v1 (2)/note.txt", b"new"),
        ]:
            self.assertEqual((self.target / name).read_bytes(), value)
        self.assertCountEqual(
            names(self.listing("--parent", self.parent)), ["draft (2).md", "project.v1 (2)"]
        )

    def test_changed_sources_swapped_destinations_and_late_collisions(self):
        paths = [self.write(self.source / name, "first") for name in ("one.txt", "two.txt", "three.txt")]
        items = self.check(paths)
        paths[0].rename(self.source / "original.txt")
        paths[0].write_bytes(b"other")
        other = self.write(self.target / "two.txt", "keep")
        self.assertEqual(
            self.apply(items[:2], "--checked"), [refused("EntryChanged"), refused("PathAlreadyExists")]
        )
        self.assertEqual(other.read_bytes(), b"keep")
        self.assertEqual(self.apply(items[2:], "--checked", parent=0), [refused("EntryChanged")])
        old = self.target.rename(self.base / "old")
        self.target.mkdir()
        self.assertEqual(self.apply(items[2:], "--checked"), [refused("EntryChanged")])
        self.assertEqual(os.listdir(self.target), [])
        self.assertEqual(os.listdir(old), ["two.txt"])

    def test_invalid_paths_application_data_and_overlaps_are_rejected(self):
        file = self.write(self.source / "plain.txt", "original")
        sep = os.sep
        unsafe = [
            "",
            ".",
            "plain.txt",
            file.anchor,
            "C:relative.txt",
            sep + "relative.txt",
            sep * 2 + "?" + sep + str(file),
            sep * 2 + "." + sep + str(file),
            sep * 2 + sep.join(["server", "share", "file"]),
            str(self.source) + sep + "." + sep + file.name,
            str(self.source) + sep + ".." + sep + "External" + sep + file.name,
            str(self.source) + sep * 2 + file.name,
            str(file) + ":stream",
            str(file) + chr(0) + "x",
            str(file) + ".",
            str(file) + " ",
            self.source / "AUX.txt",
            self.source / "$Recycle.Bin/item",
            self.source / "System Volume Information/item",
        ]
        for row in self.apply(unsafe):
            self.assertFalse(row["moved"])
            self.assertIn(row["error"], ["InvalidPath", "InvalidName", "EntryUnavailable"])
        private = self.write(self.db.parent / "private.txt", "private")
        indexed = self.write(self.base / "Another/Indexed/indexed.txt", "indexed")
        self.scan(indexed.parent)
        self.assertEqual(
            self.apply([self.db, str(self.db) + ".sync-revision", str(private).upper(), self.db.parent]),
            [refused("EntryUnavailable")] * 4,
        )
        self.assertEqual(
            self.apply([str(self.root).lower(), self.target, self.base]),
            [refused("DestinationInsideSource")] * 3,
        )
        self.assertEqual(
            self.apply([indexed.parent, indexed.parent.parent, indexed]),
            [refused("ContainsIndexedRoot"), refused("ContainsIndexedRoot"), refused("OverlappingRoots")],
        )
        nested = self.db.parent / "nested"
        nested.mkdir()
        self.assertEqual(self.apply([file], dest=self.scan(nested), parent=0), [refused("EntryUnavailable")])
        self.assertEqual(os.listdir(nested), [])
        self.assertEqual(os.listdir(self.target), [])
        self.assertEqual(file.read_bytes(), b"original")

    def test_junctions_and_hard_links_rejected_and_staging_cleaned(self):
        private = self.write(self.base / "Other/private.txt", "private")
        file = self.write(self.source / "ordinary.txt", "ordinary")
        tree = self.write(self.source / "tree/first.txt", "copied to staging only").parent
        link = self.source / "link"
        hard = self.source / "hard.txt"
        self.directory_link(private.parent, link)
        self.directory_link(private.parent, tree / "nested")
        os.link(private, hard)
        before = self.revision()
        unsupported = refused("UnsupportedCopyEntry")
        self.assertEqual(self.apply([link, link / private.name, tree, hard]), [unsupported] * 4)
        self.assertEqual(os.listdir(self.target), [])
        self.assertEqual(self.listing("--parent", self.parent), [])
        self.assertEqual(self.search("first.txt"), [])
        self.target.rmdir()
        self.directory_link(private.parent, self.target)
        self.assertEqual(self.apply([file]), [unsupported])
        self.root.rename(self.base / "saved")
        self.directory_link(private.parent, self.root)
        self.assertEqual(self.apply([file], parent=0), [unsupported])
        self.assertEqual(os.listdir(private.parent), [private.name])
        self.assertEqual(private.read_bytes(), b"private")
        self.assertEqual(self.revision(), before)

    def test_missing_stale_offline_and_non_folder_destinations(self):
        file = self.write(self.source / "data.txt", "data")
        self.write("entry.txt", "ordinary file")
        self.scan()
        for parent in (self.items()["entry.txt"], 99999):
            self.assertEqual(self.apply([file], parent=parent), [refused("DestinationNotFolder")])
        self.assertEqual(self.apply([file], dest=99999), [refused("RootNotFound")])
        self.target.rmdir()
        self.assertEqual(self.apply([file]), [refused("FileNotFound")])
        self.offline()
        self.assertEqual(self.apply([file], parent=0), [refused("LocationUnavailable")])
        with self.connection() as db:
            db.execute("UPDATE roots SET online = 1, initializing = 1 WHERE id = 1")
        self.assertEqual(self.apply([file], parent=0), [refused("IndexBusy")])
        self.assertEqual(os.listdir(self.root), ["entry.txt"])
        self.assertEqual(file.read_bytes(), b"data")

    def test_directory_limit_leaves_no_partial_tree(self):
        tree = self.source / "deep"
        parts = ["d"] * 255
        last = tree.joinpath(*parts)
        leaf = self.write(last / "bottom.txt", "original")
        (last / "extra").mkdir()
        self.assertEqual(self.apply([tree]), [refused("FolderTooDeep")])
        self.assertEqual(os.listdir(self.target), [])
        self.assertEqual(self.listing("--parent", self.parent), [])
        self.assertEqual(leaf.read_bytes(), b"original")
        (last / "extra").rmdir()
        self.assertEqual(self.apply([tree]), [COPIED])
        self.assertEqual((self.target / leaf.relative_to(self.source)).read_bytes(), b"original")
        self.assertEqual(os.listdir(self.target), ["deep"])

    def test_validates_bounded_stdin_before_copying_any_item(self):
        file = self.write(self.source / "data.txt", "data")
        command = ("import-files", 1, self.parent)
        for data in [
            [],
            [file, None],
            [file, 42],
            [file, [65]],
            {"path": file},
            [file] * 65,
            argument([file]) + " trailing",
            argument([file]) + " " * (8 * 1024 * 1024),
        ]:
            self.assertRegex(self.reject(*command, data=data), "Usage:|StreamTooLong")
        self.reject(*command, "--move", data=[file], error="Usage:")
        for data in [[{"path": file}], [{"path": file, "expected": "invalid"}]]:
            self.reject(*command, "--checked", data=data, error="Usage:")
        self.assertEqual(os.listdir(self.target), [])
        self.assertEqual(self.apply([file] * 64), [COPIED] + [refused("PathAlreadyExists")] * 63)
