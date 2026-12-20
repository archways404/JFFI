import json
import os
import sys
import unittest
from pathlib import Path

from fixture import EngineTest, names


class Drives(EngineTest):
    def test_reset_requires_confirmation_preserves_files_and_restarts_from_an_empty_index(self):
        config = self.base / "config.json"
        config.write_bytes(b'{"theme":"dark"}')
        other = self.base / "Second"
        self.write(other / "only-other.txt")
        for i in range(500):
            self.write(f"data/old-{i:04d}.txt")
        original = self.scan()
        second = self.scan(other)
        old_id = self.search("only-other.txt")[0]["id"]
        before = self.db.stat().st_size
        self.reject("reset-index", error="Usage:")
        self.reject("reset-index", "yes", error="Usage:")
        self.assertEqual(len(self.request("roots")), 2)
        with self.connection() as reader:
            self.assertEqual(reader.execute("SELECT count(*) FROM entries").fetchone()[0], 502)
            self.assertTrue(self.request("reset-index", "--confirm"))
            self.assertEqual(reader.execute("SELECT count(*) FROM entries").fetchone()[0], 0)
            self.assertEqual(reader.execute("SELECT count(*) FROM sync_checkpoints").fetchone()[0], 0)
            self.assertEqual(reader.execute("PRAGMA quick_check").fetchone()[0], "ok")
        self.assertLess(self.db.stat().st_size, before)
        self.assertEqual(self.request("roots"), [])
        self.assertEqual(self.search("old"), [])
        self.assertEqual(self.search("ol"), [])
        self.assertEqual(config.read_bytes(), b'{"theme":"dark"}')
        self.assertEqual((self.root / "data/old-0000.txt").read_bytes(), b"x")
        self.assertTrue((other / "only-other.txt").is_file())
        self.assertGreater(self.scan(other), max(original, second))
        self.assertGreater(self.search("only-other.txt")[0]["id"], old_id)

    def test_reset_rejects_an_unrelated_database_and_a_running_scan(self):
        with self.connection() as db:
            db.execute("CREATE TABLE unrelated (id INTEGER PRIMARY KEY)")
            db.execute("INSERT INTO unrelated VALUES (42)")
            self.reject("reset-index", "--confirm", error="UnsupportedSchema")
            self.assertEqual(db.execute("SELECT * FROM unrelated").fetchall(), [(42,)])
            self.assertEqual(db.execute("PRAGMA user_version").fetchone()[0], 0)
        if sys.platform == "darwin":
            import fcntl

            self.db = self.base / "fresh.sqlite"
            self.write("keep.txt")
            self.scan()
            with Path(f"{self.db}.scan-lock").open("rb") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                self.reject("reset-index", "--confirm", error="IndexBusy")
            self.assertEqual(names(self.search("keep.txt")), ["keep.txt"])
            database = self.db
            self.db = self.base / "linked.sqlite"
            self.db.symlink_to(database)
            self.reject("reset-index", "--confirm")
            self.db = database
            self.assertEqual(names(self.search("keep.txt")), ["keep.txt"])
            alias = self.base / "profile-link"
            alias.symlink_to(database.parent, target_is_directory=True)
            self.db = alias / database.name
            self.assertTrue(self.request("reset-index", "--confirm"))
            self.assertEqual(self.request("roots"), [])

    def test_reset_protects_extra_tables_even_at_the_expected_schema_version(self):
        self.write("still-indexed.txt")
        self.scan()
        with self.connection() as db:
            db.execute("CREATE TABLE unrelated (id INTEGER PRIMARY KEY)")
            db.execute("INSERT INTO unrelated VALUES (42)")
            self.reject("reset-index", "--confirm", error="UnsupportedSchema")
            self.assertEqual(db.execute("SELECT id FROM unrelated").fetchall(), [(42,)])
        self.assertEqual(names(self.search("still-indexed")), ["still-indexed.txt"])

    def test_reset_keeps_an_active_reader_consistent_until_it_refreshes(self):
        self.write("previous.txt")
        self.scan()
        with self.connection() as reader:
            reader.execute("BEGIN")
            count = "SELECT count(*) FROM entries"
            self.assertEqual(reader.execute(count).fetchone()[0], 1)
            self.assertTrue(self.request("reset-index", "--confirm"))
            self.assertEqual(self.request("roots"), [])
            self.assertEqual(self.search("previous"), [])
            self.assertEqual(reader.execute(count).fetchone()[0], 1)
            reader.execute("COMMIT")
            self.assertEqual(reader.execute(count).fetchone()[0], 0)
            self.assertEqual(reader.execute("PRAGMA quick_check").fetchone()[0], "ok")

    @unittest.skipUnless(sys.platform == "darwin", "macOS disk access")
    def test_disk_access_check_never_needs_an_index_or_follows_a_link(self):
        env = dict(os.environ, HOME=str(self.root))

        def check(expected):
            self.assertEqual(self.request("check-disk-access", env=env), expected)
            self.assertFalse(self.db.exists())

        check("unknown")
        library = self.root / "Library"
        library.mkdir()
        mail = library / "Mail"
        messages = library / "Messages"
        mail.mkdir()
        check("unknown")
        messages.symlink_to(mail, target_is_directory=True)
        check("unknown")
        messages.unlink()
        messages.mkdir()
        check("available")
        if os.geteuid() != 0:
            mail.chmod(0)
            try:
                check("limited")
            finally:
                mail.chmod(0o700)
        self.reject("check-disk-access", "unexpected", env=env)

    def test_create_profile_without_scanning_or_connecting_a_worker(self):
        for _ in range(2):
            self.assertIsNone(self.request("init"))
            self.assertEqual(self.request("roots"), [])
            self.assertEqual(self.request("drive-prompts"), [])
            self.assertFalse(Path(f"{self.db}.sync-lock").exists())
        self.write("keep.txt")
        self.scan()
        self.request("init")
        self.assertEqual(names(self.search("keep")), ["keep.txt"])

    def test_discovery_only_offers_named_local_volume_roots(self):
        drives = self.request("drives")
        self.assertEqual(len(drives), len({d["path"] for d in drives}))
        self.assertTrue(all(d["name"] and isinstance(d["startup"], bool) for d in drives))
        self.assertEqual(sum(d["startup"] for d in drives), 1)
        if sys.platform == "darwin":
            self.assertEqual([d["path"] for d in drives if d["startup"]], ["/"])
            self.assertTrue(all(Path(d["path"]).is_mount() for d in drives))
        elif os.name == "nt":
            for drive in drives:
                self.assertEqual(Path(drive["path"]).anchor, drive["path"])

    def test_drive_scan_rejects_folders_and_replaced_disks(self):
        self.write("must-not-be-scanned")
        self.reject("scan-drive", self.root, "", "--progress", error="DriveUnavailable")
        self.assertEqual(self.request("roots"), [])
        # Use a fixture path, never scan a real user volume in automated tests.
        self.reject("scan-drive", self.root, "old-id", error="DriveUnavailable")
        self.assertEqual(self.request("roots"), [])

    def test_removable_root_reports_identity_even_when_the_mount_is_offline(self):
        self.request("init")
        with self.connection() as db:
            db.execute(
                "INSERT INTO roots(id, path, volume_id, mount_path, online) VALUES (1, ?, ?, ?, 0)",
                [b"volume:work", b"work-id", b"saved-mount"],
            )
        (root,) = self.request("roots")
        self.assertEqual(root["path"], "saved-mount")
        self.assertEqual(root["identity"], "work-id")
        self.assertTrue(root["offline"])

    def test_scan_reports_counts_and_excludes_only_its_profile_files(self):
        self.db = self.root / "JFFI" / "index.sqlite"
        for name in ("config.json", "gpui-layout.json", "gpui-session.json", ".jffi-config-write", ".phlr-config-write"):
            self.write("JFFI/" + name)
        self.write("other/config.json")
        self.write("JFFI/user-data.txt")
        for i in range(270):
            self.write(f"nested/item-{i}")
        result = self.invoke("scan", self.root, "--progress")
        progress = [json.loads(line) for line in result.stderr.splitlines() if line.startswith("{")]
        self.assertEqual(progress[0], {"entries": 0, "skipped": 0})
        self.assertIn(128, [row["entries"] for row in progress])
        self.assertEqual(json.loads(result.stdout)["entries"], 275)
        self.assertEqual(self.search("index.sqlite"), [])
        self.assertEqual(names(self.search("config")), ["config.json"])
        self.assertEqual(names(self.search("user-data")), ["user-data.txt"])
        self.assertEqual(self.search("gpui-"), [])

    def test_interrupted_scan_cleanup_obeys_locks_and_keeps_complete_roots(self):
        self.write("keep.txt")
        completed = self.scan()
        partial = self.base / "interrupted"
        partial.mkdir()
        (partial / "partial.txt").write_bytes(b"unfinished")
        interrupted = self.scan(partial)
        with self.connection() as db:
            db.execute("BEGIN IMMEDIATE")
            self.assertTrue(self.request("discard-interrupted", "--startup"))
            db.execute("ROLLBACK")
            db.execute("UPDATE roots SET initializing=1 WHERE id=?", [interrupted])
            db.execute("BEGIN IMMEDIATE")
            self.assertFalse(self.request("discard-interrupted", "--startup"))
            self.assertCountEqual([row["rootId"] for row in self.request("roots")], [completed, interrupted])
            self.assertEqual(names(self.search("keep.txt")), ["keep.txt"])
            db.execute("ROLLBACK")
            self.assertTrue(self.request("discard-interrupted", "--startup"))
        self.assertEqual([row["rootId"] for row in self.request("roots")], [completed])
        self.assertEqual(self.search("partial"), [])
        self.assertEqual((partial / "partial.txt").read_bytes(), b"unfinished")

    @unittest.skipUnless(sys.platform == "darwin", "macOS mount semantics")
    def test_startup_root_does_not_claim_unselected_volumes(self):
        self.request("init")
        with self.connection() as db:
            db.execute("INSERT INTO roots(id, path) VALUES (1, ?)", [b"/"])
        self.assertEqual(self.request("lookup-folder", "/Volumes/Unselected"), {"error": "outside"})
        self.assertEqual(self.request("lookup-folder", "/VolumesBackup"), {"error": "missing"})
