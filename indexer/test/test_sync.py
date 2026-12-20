import json
import shutil
import subprocess
import sys
import time
import unittest
from pathlib import Path

from fixture import ENGINE, EngineTest, names


class BackgroundSync(EngineTest):
    def start_and_verify_worker(self):
        worker, log = self.start_worker()
        # This also exercises builds in which trace output is compiled out.
        self.write("worker-ready.txt")
        self.wait_for(lambda: self.search("worker-ready.txt"), "worker did not attach")
        return worker, log

    def test_reset_with_open_search_and_sync_then_index_another_drive(self):
        initial = self.write("before-reset.txt")
        previous = self.scan()
        worker, log = self.start_and_verify_worker()
        with subprocess.Popen(
            [ENGINE, "search-server", self.db],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        ) as server:

            def search(term):
                server.stdin.write(json.dumps({"term": term, "page": {}}) + "\n")
                server.stdin.flush()
                return names(json.loads(server.stdout.readline()))

            self.assertEqual(search("before-reset"), [initial.name])
            self.assertTrue(self.request("reset-index", "--confirm"))
            self.assertEqual(search("before-reset"), [])
            self.write("disconnected.txt")
            other = self.base / "Other"
            self.write(other / "baseline.txt")
            current = self.scan(other)
            self.assertGreater(current, previous)
            self.assertEqual(search("baseline"), ["baseline.txt"])
            self.write(other / "after-reset.txt")
            self.wait_for(lambda: search("after-reset") == ["after-reset.txt"], "worker did not resume")
            self.assertEqual(search("disconnected"), [])
            self.assertEqual([r["rootId"] for r in self.request("roots")], [current])
            self.assertTrue(initial.is_file())
            self.assertIsNone(worker.poll(), log())

    def test_open_ranked_search_follows_cache_rename_size_and_deletion(self):
        (self.root / "demo" / ".cache").mkdir(parents=True)
        root = self.scan()
        worker, log = self.start_and_verify_worker()
        with subprocess.Popen(
            [ENGINE, "search-server", self.db],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8",
        ) as server:
            def sizes(hide=True):
                request = dict(term="årsrapport bugdet final", fuzzy=True, hideNoise=hide, page={})
                print(json.dumps(request), file=server.stdin, flush=True)
                return [r["size"] for r in json.loads(server.stdout.readline())]

            def folder():
                return next(row for row in self.listing() if row["name"] == "demo")

            path = self.write("demo/.cache/A\u030arsrapport Budget 2026 Final.pdf", b"file")
            self.wait_for(lambda: sizes(False) == [4], "new Unicode filename not indexed")
            self.assertEqual(sizes(), [])
            parent = path.parent.rename(path.parent.with_name("Published"))
            self.wait_for(lambda: sizes() == [4], "cache exclusion survived folder rename")
            path = parent / path.name
            path.write_bytes(bytes(100_004))
            self.wait_for(lambda: sizes() == [100_004], "open search missed a size change")
            current = folder()
            self.assertEqual(current["size"], 100_004)
            if sys.platform == "darwin":
                report = self.request("usage", root, current["id"], "--allocated")
                self.assertEqual(report["size"], 512 * path.stat().st_blocks)
            path.unlink()
            self.wait_for(lambda: not sizes(False) and not sizes(), "file removal missed")
            self.assertEqual(folder()["size"], 0)
            self.assertIsNone(worker.poll(), log())

    def test_manual_scan_defers_pending_changes_without_dropping_them(self):
        self.write("before.txt")
        self.scan()
        _, log = self.start_and_verify_worker()
        with Path(f"{self.db}.scan-lock").open("r+b") as lock:
            if sys.platform == "win32":
                import msvcrt

                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl

                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.write("while-scanning.txt")
            # Cover multiple watcher polls while the foreground scan owns the lock.
            until = time.monotonic() + 2.5
            while time.monotonic() < until:
                self.assertEqual(self.search("while-scanning"), [])
                if "deferred during scan" in log():
                    break
                time.sleep(0.15)
        self.wait_for(lambda: self.search("while-scanning"), "deferred changes lost")
        self.assertNotIn("database is locked", log())

    def test_multiple_roots_receive_changes_after_a_burst_and_detach(self):
        first = self.scan()
        second = self.base / "Second"
        second.mkdir()
        self.scan(second)
        worker, log = self.start_and_verify_worker()
        self.write(second / "second-ready.txt")
        self.wait_for(lambda: self.search("second-ready.txt"), "second root did not attach")
        for i in range(24):
            self.write(f"simultaneous-{i}.txt")
            self.write(second / f"simultaneous-{i}.txt")
        self.wait_for(lambda: len(self.search("simultaneous-")) == 48, "missed a root in the burst")
        self.assertTrue(self.request("remove-root", first))
        self.write("detached.txt")
        self.write(second / "still-attached.txt")
        self.wait_for(lambda: self.search("still-attached"), "remaining root stopped updating")
        self.assertEqual(len(self.search("simultaneous-")), 24)
        self.assertEqual(self.search("detached.txt"), [])
        self.assertIsNone(worker.poll(), log())

    @unittest.skipUnless(sys.platform == "darwin", "macOS bulk directory cursor")
    def test_batched_directory_additions_preserve_unrelated_root_entries(self):
        import fcntl

        self.write("existing/keep.txt")
        self.write("unrelated.txt")
        self.scan()
        initial = self.items()
        ready, log = self.start_and_verify_worker()
        # A burst of 32+ sibling directories triggers bulk metadata prefetch
        # and a listing of the same parent in one transaction. Collect the
        # events behind the normal foreground scan lock.
        with Path(f"{self.db}.scan-lock").open("r+b") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            added = [self.write(f"new-{i:02}/child.txt") for i in range(64)]
            # Release builds omit the trace message. Hold the lock through
            # two maintenance intervals and verify the actual index instead.
            until = time.monotonic() + 2.5
            while time.monotonic() < until and "deferred during scan" not in log():
                self.assertEqual(self.search("child.txt"), [])
                time.sleep(0.15)
        self.wait_for(lambda: len(self.search("child.txt")) == len(added), "missing child files")
        current = self.items()
        self.assertEqual({name: current.get(name) for name in initial}, initial, log())
        self.assertEqual(names(self.search("keep.txt")), ["keep.txt"])
        self.assertIsNone(ready.poll(), log())

    def test_change_reads_continue_while_the_index_writer_is_busy(self):
        self.write("original.txt")
        self.scan()
        # Force one baseline recovery even on volumes with a replay journal.
        with self.connection() as db:
            db.execute("DELETE FROM sync_checkpoints")
        child, log = self.start_worker()
        self.wait_for(lambda: "Synced root" in log(), "worker did not attach")
        with self.connection() as db:
            db.execute("BEGIN IMMEDIATE")
            self.write("start-the-write.txt")
            time.sleep(0.2)
            # More than one Windows notification buffer, even counting just
            # one event per name. The reader can drain while SQLite waits.
            files = [self.write(f"batch-{i:04}-{'x' * 84}.txt") for i in range(512)]
            db.execute("COMMIT")
        self.wait_for(
            lambda: set(names(self.listing("--limit", 1000)))
            == {"original.txt", "start-the-write.txt", *(f.name for f in files)},
            "buffered changes were lost",
        )
        self.assertIsNone(child.poll(), log())
        self.assertEqual(log().count("Synced root"), 1, "burst forced another full scan")

    def test_drive_recovery_is_visible_and_can_be_paused_without_publishing_a_partial_index(self):
        self.db = self.root / "index.sqlite"
        checking = Path(f"{self.db}.sync-checking")
        pause = Path(f"{self.db}.sync-paused")
        checking.write_bytes(b"stale")
        self.write("original.txt")
        self.scan()
        self.assertEqual(names(self.listing()), ["original.txt"])
        self.write("new.txt")
        with self.connection() as db:
            db.execute("DELETE FROM sync_checkpoints")
            # Hold the writer so even a tiny fixture stays in recovery long
            # enough to request a pause before it starts visiting entries.
            db.execute("BEGIN IMMEDIATE")
            child, _ = self.start_worker()
            self.wait_for(
                lambda: checking.exists() and checking.stat().st_size == 0,
                "recovery did not replace stale progress",
                timeout=4,
            )
            pause.touch()
            db.execute("COMMIT")
        self.assertEqual(child.wait(timeout=10), 0)
        self.assertFalse(checking.exists())
        self.assertEqual(names(self.listing()), ["original.txt"])
        pause.unlink()
        _, log = self.start_worker()
        self.wait_for(lambda: "Synced root" in log(), "drive recovery never completed")
        self.assertFalse(checking.exists())
        self.assertEqual(set(names(self.listing())), {"new.txt", "original.txt"})

    def test_single_cache_file_change_leaves_unchanged_siblings_alone(self):
        for i in range(256):
            self.write(f"cache/stable-{i}.bin")
        self.scan()
        self.start_and_verify_worker()

        def sibling_generations():
            with self.connection() as db:
                return set(
                    db.execute("SELECT id, generation FROM entries WHERE CAST(name AS TEXT) LIKE 'stable-%'")
                )

        before = sibling_generations()
        self.assertEqual(len(before), 256)
        path = self.write("cache/incoming.bin")
        self.wait_for(lambda: self.search(path.name), "new cache file not indexed")
        self.assertEqual(len(before - sibling_generations()), 0, "creation rewrote unchanged siblings")
        renamed = path.rename(path.with_name("ready.bin"))
        self.wait_for(lambda: self.search(renamed.name) and not self.search(path.name), "rename missed")
        self.assertEqual(len(before - sibling_generations()), 0, "rename rewrote unchanged siblings")
        renamed.unlink()
        self.wait_for(lambda: not self.search(renamed.name), "deleted cache file still indexed")
        self.assertEqual(len(before - sibling_generations()), 0, "deletion rewrote unchanged siblings")

    def test_exact_filename_after_unicode_rename_and_link_removal(self):
        cached = self.write("cache/original.txt")
        self.scan()
        self.start_and_verify_worker()
        parent = self.items()["cache"]

        def matches_disk():
            return set(names(self.listing("--parent", parent))) == {p.name for p in cached.parent.iterdir()}

        link = cached.with_name("linked.txt")
        link.hardlink_to(cached)
        self.wait_for(matches_disk, "hard link missing")
        renamed = cached.rename(cached.with_name("Ångström-🗂.txt"))
        self.wait_for(matches_disk, "unicode rename left stale or incorrectly spelled names")
        link.unlink()
        self.wait_for(matches_disk, "removing one hard link affected the other")
        renamed.unlink()
        self.wait_for(matches_disk, "unicode name still present after deletion")

    def test_nested_changes_bursts_removal_and_catch_up_after_pause(self):
        initial = self.write("nested/initial.txt", "a")
        top = self.write("top-level.txt", "a")
        self.db = initial.parent / "index.sqlite"
        pause = Path(f"{self.db}.sync-paused")
        self.scan()
        child, log = self.start_and_verify_worker()
        recoveries = log().count("Synced root")
        self.assertEqual(self.search("index.sqlite"), [])
        duplicate = subprocess.run([ENGINE, "sync", self.db], capture_output=True, check=False, timeout=5)
        self.assertEqual(duplicate.returncode, 0)
        initial.write_bytes(b"updated text")
        self.wait_for(lambda: self.search("initial.txt")[0]["size"] == 12, "nested edit missing")
        self.assertEqual(next(row["size"] for row in self.listing() if row["name"] == "nested"), 12)
        self.wait_for(lambda: "Synced changes in root" in log(), "missing sync report")
        top.write_bytes(b"top-level update")
        self.wait_for(lambda: self.search("top-level.txt")[0]["size"] == 16, "top-level edit missing")
        top.rename(self.root / "Top-Level.txt")
        self.wait_for(lambda: names(self.search("top-level.txt")) == ["Top-Level.txt"], "case-only rename")
        if sys.platform == "darwin":
            dest = self.root / "move-destination"
            dest.mkdir()
            source = self.write("move-source/moved-child.txt", "move").parent

            def moved_to(parent):
                return any(row["trail"][0]["name"] == parent for row in self.search("moved-child.txt"))

            self.wait_for(lambda: moved_to(source.name), "new directory missing")
            self.assertEqual(len(self.search(dest.name)), 1)
            source.rename(dest)
            self.wait_for(lambda: moved_to(dest.name), "replaced directory missing")
        initial.rename(initial.with_name("renamed.js"))
        self.wait_for(
            lambda: (
                any(r["category"] == "code" for r in self.search("renamed.js"))
                and not self.search("initial.txt")
            ),
            "file rename missing",
        )
        new = self.write("nested/new-folder/new.txt", "file")
        self.wait_for(lambda: len(self.search("new.txt")) == 1, "new subtree missing")
        old_id = self.search("new.txt")[0]["id"]
        shutil.rmtree(new.parent)
        self.wait_for(lambda: not self.search("new.txt"), "subtree not removed")
        self.write("nested/replacement.txt", "new entry")
        self.wait_for(lambda: len(self.search("replacement.txt")) == 1, "new file missing")
        self.assertNotEqual(self.search("replacement.txt")[0]["id"], old_id)
        self.assertIsNone(self.request("resolve-file", 1, old_id))
        burst = [self.write(f"burst-{i}/bursty.txt", "first") for i in range(75)]
        self.wait_for(lambda: len(self.search("bursty.txt")) == len(burst), "missing new items")
        for file in burst:
            file.write_bytes(b"second")

        def all_updated():
            updated = self.search("bursty.txt")
            return len(updated) == len(burst) and all(r["size"] == 6 for r in updated)

        self.wait_for(all_updated, "missed edits during a burst")
        self.assertEqual(log().count("Synced root"), recoveries, log())
        pause.touch()
        self.assertEqual(child.wait(timeout=10), 0)
        self.write("nested/while-paused.txt", "pause")
        self.assertFalse(self.search("while-paused.txt"))
        pause.unlink()
        offset = len(log())
        self.start_worker()
        self.wait_for(lambda: len(self.search("while-paused.txt")) == 1, "worker missed offline changes")
        if sys.platform == "darwin" and not recoveries:
            self.wait_for(lambda: "Synced changes in root" in log()[offset:], "offline changes were not replayed")
            self.assertNotIn("Synced root", log()[offset:])
        pending = self.write("nested/while-removing.txt", "keep on disk")
        self.assertTrue(self.request("remove-root", 1))
        time.sleep(1.8)  # Allow two worker cycles for any already queued events.
        self.assertEqual(self.request("roots"), [])
        self.assertFalse(self.search(pending.name))
        self.assertTrue(pending.exists())

    def test_removing_last_file_refreshes_an_open_explorer(self):
        only = self.write("only.txt")
        self.scan()
        self.start_and_verify_worker()
        (self.root / "worker-ready.txt").unlink()
        self.wait_for(lambda: names(self.listing()) == ["only.txt"], "worker did not remove the probe")
        revision = Path(f"{self.db}.sync-revision")
        before = revision.read_bytes()
        only.unlink()
        self.wait_for(lambda: not self.listing(), "deleted file still in index")
        self.wait_for(lambda: revision.read_bytes() != before, "explorer did not get a revision")
