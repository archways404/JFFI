"""Use ordinary directory permissions in a disposable home, never macOS privacy settings."""

import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fixture import EngineTest, names


@unittest.skipUnless(sys.platform == "darwin" and os.geteuid() != 0, "macOS access checks")
class AccessRecovery(EngineTest):
    def setUp(self):
        super().setUp()
        # Keep the protected-folder probes outside the watched tree. Changing
        # the simulated permission must not itself notify the file watcher.
        home = self.base / "Home"
        self.mail = home / "Library" / "Mail"
        self.mail.mkdir(parents=True)
        self.messages = self.mail.with_name("Messages")
        self.messages.mkdir()
        env = patch.dict(os.environ, HOME=str(home))
        env.start()
        self.addCleanup(env.stop)
        self.limit(self.mail)
        self.assertEqual(self.request("check-disk-access"), "limited")

    def limit(self, folder):
        folder.chmod(0)
        self.addCleanup(lambda: folder.chmod(0o700) if folder.exists() and not folder.is_symlink() else None)

    def skipped(self, name="private", **kwargs):
        path = self.write(f"{name}/nested/recovered.txt", b"hidden")
        self.limit(path.parent.parent)
        result = self.request("scan", self.root, **kwargs)
        self.assertGreater(result["skipped"], 0)
        self.assertFalse(self.search("recovered.txt"))
        path.parent.parent.chmod(0o700)
        return result["rootId"]

    def pending(self):
        with self.connection() as db:
            return db.execute("SELECT root_id, path FROM access_retries ORDER BY root_id, path").fetchall()

    def skip_permission_event(self, root):
        # chmod produces an FSEvent, unlike a change to the privacy grant.
        # A snapshot of the current event ID can lag the chmod. Wait for a
        # later event on the same journal before resuming the test worker.
        with tempfile.TemporaryDirectory(dir=self.base) as directory:
            clock = Path(directory)
            events = clock / "Events"
            events.mkdir()
            with patch.object(self, "base", clock), patch.object(self, "db", clock / "clock.sqlite"):
                self.scan(events)
                child, _ = self.start_worker()
                (events / "barrier.txt").touch()
                self.wait_for(lambda: self.search("barrier.txt"), "journal barrier was not delivered")
                Path(f"{self.db}.sync-paused").touch()
                self.assertEqual(child.wait(timeout=5), 0)
                with self.connection() as db:
                    event_id, journal = db.execute("SELECT event_id, journal FROM sync_checkpoints").fetchone()
        with self.connection() as db:
            copied = db.execute(
                "UPDATE sync_checkpoints SET event_id=? WHERE root_id=? AND journal=?",
                (event_id, root, journal),
            )
            self.assertEqual(copied.rowcount, 1)

    def test_grant_retries_a_skipped_tree_without_a_file_event(self):
        self.write("unchanged.txt", b"original")
        root = self.skipped()
        self.skip_permission_event(root)
        before = self.items()
        worker, log = self.start_worker()
        self.wait_for(Path(f"{self.db}.sync-limited").exists, "worker did not notice limited access")
        self.assertFalse(self.search("recovered.txt"))
        self.mail.chmod(0o700)
        self.wait_for(lambda: self.search("recovered.txt"), "file still missing after access returned")
        self.assertEqual(self.items(), before)
        self.assertEqual(self.request("folder-sizes", root, [before["private"]]), {str(before["private"]): 6})
        self.assertFalse(self.pending())
        self.assertIn("Retried access in root 1: 1 paths", log())
        self.assertNotIn("reconcile entire root=", log())
        self.assertIsNone(worker.poll(), log())
        self.write("private/after.txt")
        self.wait_for(lambda: self.search("after.txt"), "live sync stopped after recovery")
        self.assertEqual(names(self.search("recovered.txt")), ["recovered.txt"])

    def test_only_a_confirmed_replacement_can_take_over_a_restricted_worker(self):
        root = self.skipped()
        self.skip_permission_event(root)
        waiting = Path(f"{self.db}.sync-limited")
        first, log = self.start_worker()
        self.wait_for(waiting.exists, "restricted worker did not report waiting")
        denied, _ = self.start_worker("--refresh-access")
        self.assertEqual(denied.wait(timeout=5), 0)
        self.assertIsNone(first.poll())
        self.assertTrue(waiting.exists())
        self.assertFalse(self.search("recovered.txt"))

        # A newly launched copy can have a different effective permission
        # from a worker which was started before the settings change.
        approved = self.base / "Approved"
        for folder in ("Mail", "Messages"):
            (approved / "Library" / folder).mkdir(parents=True)
        with patch.dict(os.environ, HOME=str(approved)):
            second, _ = self.start_worker("--refresh-access")
            self.assertEqual(first.wait(timeout=8), 0, log())
            self.wait_for(lambda: self.search("recovered.txt"), "new worker did not recover")
            duplicate, _ = self.start_worker("--refresh-access")
            self.assertEqual(duplicate.wait(timeout=5), 0)
        self.assertFalse(waiting.exists())
        self.assertIsNone(second.poll(), log())
        self.write("after-handover.txt")
        self.wait_for(lambda: self.search("after-handover.txt"), "new worker lost live updates")
        self.assertEqual(log().count("Retried access in root"), 1)

    def test_paused_and_inconclusive_checks_preserve_pending_paths_across_restarts(self):
        root = self.skipped("Données", env=dict(os.environ, JFFI_DISABLE_PIPELINE="1"))
        self.skip_permission_event(root)
        pending = [(root, "Données".encode())]
        self.assertEqual(self.pending(), pending)
        pause = Path(f"{self.db}.sync-paused")
        waiting = Path(f"{self.db}.sync-limited")
        self.mail.chmod(0o700)
        self.messages.rmdir()
        self.assertEqual(self.request("check-disk-access"), "unknown")
        worker, log = self.start_worker()
        self.wait_for(waiting.exists, "worker treated an incomplete probe as permission")
        pause.touch()
        self.assertEqual(worker.wait(timeout=5), 0)
        self.assertFalse(waiting.exists())
        self.messages.mkdir()
        paused, _ = self.start_worker()
        self.assertEqual(paused.wait(timeout=5), 0)
        self.assertFalse(self.search("recovered.txt"))
        self.assertTrue(pause.exists())
        self.assertEqual(self.pending(), pending)
        pause.unlink()
        self.start_worker()
        self.wait_for(lambda: self.search("recovered.txt"), "granted while paused, still missing")
        self.assertFalse(self.pending())
        self.assertEqual(log().count("Retried access in root"), 1)

    def test_interrupted_retry_preserves_checkpoint_old_results_and_queued_live_changes(self):
        self.write("original.txt")
        root = self.skipped()
        self.skip_permission_event(root)
        self.mail.chmod(0o700)
        checking = Path(f"{self.db}.sync-checking")
        pause = Path(f"{self.db}.sync-paused")
        with self.connection() as db:
            checkpoint = db.execute("SELECT event_id FROM sync_checkpoints WHERE root_id=?", [root]).fetchone()
            db.execute("BEGIN IMMEDIATE")
            child, _ = self.start_worker()
            self.wait_for(checking.exists, "worker did not begin recovery")
            self.write("while-checking.txt")
            self.assertTrue(self.search("original.txt"))
            self.assertFalse(self.search("recovered.txt"))
            pause.touch()
            db.execute("COMMIT")
            self.assertEqual(child.wait(timeout=10), 0)
            self.assertFalse(checking.exists())
            self.assertEqual(self.pending(), [(root, b"private")])
            self.assertEqual(db.execute("SELECT event_id FROM sync_checkpoints WHERE root_id=?", [root]).fetchone(), checkpoint)
        pause.unlink()
        _, log = self.start_worker()
        self.wait_for(lambda: self.search("recovered.txt"), "retry was lost on pause")
        self.wait_for(lambda: self.search("while-checking.txt"), "recovery skipped a queued event")
        self.assertEqual(log().count("Retried access in root"), 1)

    def test_loss_of_access_during_a_retry_rolls_back_without_stopping_sync(self):
        root = self.skipped()
        self.skip_permission_event(root)
        self.mail.chmod(0o700)
        checking = Path(f"{self.db}.sync-checking")
        with self.connection() as db:
            db.execute("BEGIN IMMEDIATE")
            child, log = self.start_worker()
            self.wait_for(checking.exists, "worker did not begin recovery")
            self.limit(self.mail)
            self.write("during-retry.txt")
            db.execute("COMMIT")
        self.wait_for(lambda: self.search("during-retry.txt"), "ordinary changes stopped syncing")
        self.assertFalse(checking.exists())
        self.assertFalse(self.search("recovered.txt"))
        self.assertEqual(self.pending(), [(root, b"private")])
        self.mail.chmod(0o700)
        self.wait_for(lambda: self.search("recovered.txt"), "second grant did not resume recovery")
        self.assertFalse(self.pending())
        self.assertIsNone(child.poll(), log())
        self.assertEqual(log().count("Retried access in root"), 1)

    def test_overlapping_retries_walk_once_and_preserve_unchanged_rows(self):
        self.write("projects/team/unchanged.txt", b"before")
        deleted = self.write("projects/team/deleted.txt")
        root = self.scan()
        project = self.items()["projects"]
        row = "SELECT id, generation FROM entries WHERE name = ?"
        with self.connection() as db:
            before = db.execute(row, (b"unchanged.txt",)).fetchone()
            self.assertIsNotNone(before)
        deleted.unlink()
        self.write("projects/team/new.txt", b"after")
        self.limit(self.root / "projects")
        self.request("reindex", root)
        (self.root / "projects").chmod(0o700)
        self.assertEqual(self.pending(), [(root, b"projects")])
        with self.connection() as db:
            db.execute("INSERT INTO access_retries VALUES (?, ?)", (root, b"projects/team"))
        self.skip_permission_event(root)
        self.mail.chmod(0o700)
        _, log = self.start_worker()
        self.wait_for(lambda: self.search("new.txt"), "missing file was not picked up")
        self.assertFalse(self.search("deleted.txt"))
        self.assertFalse(self.pending())
        self.assertIn("Retried access in root 1: 1 paths", log())
        self.assertEqual(self.request("folder-sizes", root, [project]), {str(project): 11})
        with self.connection() as db:
            self.assertEqual(db.execute(row, (b"unchanged.txt",)).fetchone(), before)

    def test_large_denial_lists_collapse_to_one_restart_safe_check(self):
        folders = [self.root / f"locked-{index}" for index in range(2049)]
        for folder in folders:
            folder.mkdir()
        (folders[-1] / "last.txt").write_bytes(b"last")
        try:
            for folder in folders:
                folder.chmod(0)
            root = self.scan()
            self.assertEqual(self.pending(), [(root, b"")])
        finally:
            for folder in folders:
                folder.chmod(0o700)
        self.skip_permission_event(root)
        self.mail.chmod(0o700)
        _, log = self.start_worker()
        self.wait_for(lambda: self.search("last.txt"), "large retry lost the last directory")
        self.assertFalse(self.pending())
        self.assertEqual(log().count("Synced root 1:"), 1)

    def test_unavailable_locations_wait_and_removed_locations_discard_retries(self):
        root = self.skipped()
        self.skip_permission_event(root)
        other = self.base / "Unrelated"
        other.mkdir()
        self.scan(other)
        self.offline(root)
        self.mail.chmod(0o700)
        child, log = self.start_worker()
        (other / "online.txt").write_bytes(b"ok")
        self.wait_for(lambda: self.search("online.txt"), "online location did not attach")
        self.assertEqual(self.pending(), [(root, b"private")])
        self.assertFalse(self.search("recovered.txt", "--include-offline"))
        with self.connection() as db:
            db.execute("UPDATE roots SET online=1 WHERE id=?", [root])
        self.wait_for(lambda: self.search("recovered.txt") and not self.pending(), "drive did not recover when it returned")
        self.assertNotIn("Retried access in root 2", log())
        self.assertIsNone(child.poll())
        with self.connection() as db:
            db.execute("INSERT INTO access_retries VALUES (?, ?)", (root, b"private"))
        self.assertTrue(self.request("remove-root", root))
        self.assertFalse(self.pending())

    def test_new_denials_during_live_sync_are_recorded_and_recovered(self):
        self.scan()
        self.start_worker()
        staged = self.base / "Staged"
        restricted = staged / "restricted"
        restricted.mkdir(parents=True)
        (restricted / "arrived.txt").write_bytes(b"here")
        destination = self.root / staged.name
        restricted.chmod(0)
        try:
            staged.rename(destination)
            self.wait_for(lambda: self.pending() == [(1, b"Staged/restricted")], "new denial was not saved")
            self.assertFalse(self.search("arrived.txt"))
        finally:
            (destination / "restricted" if destination.exists() else restricted).chmod(0o700)
        self.mail.chmod(0o700)
        self.wait_for(lambda: self.search("arrived.txt") and not self.pending(), "new denial was not retried")

    def test_retries_skip_permanently_denied_paths_and_do_not_follow_replacements(self):
        outside = self.base / "Outside"
        outside.mkdir()
        (outside / "never-index.txt").write_bytes(b"outside")
        self.write("blocked/still-private.txt")
        self.limit(self.root / "blocked")
        root = self.skipped()
        self.assertEqual(self.pending(), [(root, b"blocked"), (root, b"private")])
        shutil.rmtree(self.root / "private")
        (self.root / "private").symlink_to(outside, target_is_directory=True)
        self.skip_permission_event(root)
        self.mail.chmod(0o700)
        worker, log = self.start_worker()
        self.wait_for(lambda: "Retried access in root" in log(), "worker did not try both paths")
        self.assertNotIn("never-index.txt", names(self.search("never-index")))
        self.assertFalse(self.search("still-private.txt"))
        self.assertFalse(self.pending())
        self.assertIsNone(worker.poll(), log())

    def test_completed_manual_scan_supersedes_retries_and_reset_removes_them(self):
        root = self.skipped()
        self.assertEqual(self.pending(), [(root, b"private")])
        self.mail.chmod(0o700)
        self.request("reindex", root)
        self.assertFalse(self.pending())
        self.assertTrue(self.search("recovered.txt"))
        self.limit(self.mail)
        self.limit(self.root / "private")
        self.request("reindex", root)
        self.assertTrue(self.search("recovered.txt"), "an incomplete walk pruned old results")
        self.assertEqual(self.pending(), [(root, b"private")])
        self.assertTrue(self.request("reset-index", "--confirm"))
        self.assertFalse(self.pending())

    def test_restricted_upgrade_checks_legacy_roots_once_without_losing_ids(self):
        self.write("visible.txt")
        root = self.skipped()
        before = self.items()
        with self.connection() as db:
            db.executescript("DROP TABLE access_retries; PRAGMA user_version=13;")
            checkpoint = db.execute("SELECT * FROM sync_checkpoints").fetchall()
        self.assertEqual(self.items(), before, "read-only access to the previous schema failed")
        self.request("init")
        with self.connection() as db:
            self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (14,))
            self.assertEqual(db.execute("SELECT * FROM sync_checkpoints").fetchall(), checkpoint)
        self.assertEqual(self.pending(), [(root, b"")])
        self.skip_permission_event(root)
        self.mail.chmod(0o700)
        child, log = self.start_worker()
        self.wait_for(lambda: self.search("recovered.txt"), "legacy scan was not recovered")
        self.assertEqual(self.items(), before)
        self.assertFalse(self.pending())
        pause = Path(f"{self.db}.sync-paused")
        pause.touch()
        self.assertEqual(child.wait(timeout=5), 0)
        pause.unlink()
        self.start_worker()
        self.write("resumed.txt")
        self.wait_for(lambda: self.search("resumed.txt"), "new worker did not resume")
        self.assertEqual(log().count("Synced root 1:"), 1)

    def test_restricted_restart_recovers_a_silent_gap_only_for_the_home_location(self):
        # A re-signed app can lose access to a previously readable drive.
        # Some changes may not be delivered to the restricted process at all.
        home = self.mail.parents[1]
        self.mail.chmod(0o700)
        root = self.scan(home)
        self.scan(self.root)
        self.assertFalse(self.pending())
        (self.mail / "silent.txt").write_bytes(b"hidden change")
        self.limit(self.mail)
        self.skip_permission_event(root)
        waiting = Path(f"{self.db}.sync-limited")
        child, log = self.start_worker()
        self.wait_for(waiting.exists, "worker missed loss of access after an update")
        self.assertEqual(self.pending(), [(root, b"")])
        self.assertFalse(self.search("silent.txt"))
        pause = Path(f"{self.db}.sync-paused")
        pause.touch()
        self.assertEqual(child.wait(timeout=5), 0)
        self.mail.chmod(0o700)
        self.skip_permission_event(root)
        pause.unlink()
        self.start_worker()
        self.wait_for(lambda: self.search("silent.txt"), "silent gap was not filled")
        self.assertFalse(self.pending())
        self.assertEqual(log().count("Synced root 1:"), 1)
        self.assertNotIn("Synced root 2:", log())

    def test_healthy_upgrade_does_not_schedule_a_scan(self):
        self.mail.chmod(0o700)
        self.write("original.txt")
        self.scan()
        with self.connection() as db:
            db.executescript("DROP TABLE access_retries; PRAGMA user_version=13;")
        self.request("init")
        self.assertFalse(self.pending())
        _, log = self.start_worker()
        self.write("new.txt")
        self.wait_for(lambda: self.search("new.txt"), "sync did not attach after a healthy upgrade")
        self.assertNotIn("Synced root 1:", log())
        self.assertNotIn("Retried access", log())
