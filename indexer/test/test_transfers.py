import os

from fixture import EngineTest, names


def source(item, parent=0, root=1):
    return {"rootId": root, "entryId": item, "expectedParentId": parent}


class Transfers(EngineTest):
    def test_subtree_move_and_undo_transfer_totals_across_roots(self):
        self.write("Source/Tree/Inner/data", "nested")
        self.write("Source/stays", "abc")
        other = self.base / "other"
        self.write(other / "Target/Existing/data", "1234")
        self.scan()
        second = self.scan(other)
        parent = self.items()["Source"]
        tree = self.items("--parent", parent)["Tree"]
        target = self.listing(root=second)[0]["id"]

        def totals():
            return self.listing()[0]["size"], self.listing(root=second)[0]["size"]

        self.assertEqual(totals(), (9, 4))
        move, = self.request("move-files", second, target, [source(tree, parent)], "--record-undo")
        self.assertTrue(move["moved"])
        self.assertEqual(totals(), (3, 10))
        self.assertEqual(self.search("Inner")[0]["size"], 6)
        undo, = self.request("undo-moves", [move["receipt"]], "--record-undo")
        self.assertTrue(undo["moved"])
        self.assertEqual(totals(), (9, 4))

    def test_move_preserves_ids_and_rejects_invalid_or_occupied_destinations(self):
        draft = self.write("draft.txt", "original")
        existing = self.write("existing.txt", "source")
        target = self.write("Target/existing.txt", "indexed destination").parent
        other = self.base / "other"
        other.mkdir()
        self.scan()
        second = self.scan(other)
        items = self.items()
        folder, file, conflict = items["Target"], items[draft.name], items[existing.name]
        self.request("move-file", 1, file, 1)
        occupied = self.write(target / draft.name, "unindexed destination")
        for args, reason in [
            ((file, 1, conflict), "DestinationNotFolder"),
            ((folder, second), "EntryChanged"),
            ((conflict, 1, folder), "NameInUse"),
            ((file, 1, folder), "PathAlreadyExists"),
        ]:
            self.reject("move-file", 1, *args, error=reason)
        self.assertEqual(draft.read_bytes(), b"original")
        self.assertEqual(occupied.read_bytes(), b"unindexed destination")
        self.assertEqual((target / existing.name).read_bytes(), b"indexed destination")
        self.assertIsNone(self.search(draft.name)[0]["parentId"])
        occupied.unlink()
        self.request("move-file", 1, file, 1, folder)
        self.assertEqual(occupied.read_bytes(), b"original")
        self.assertFalse(draft.exists())
        self.assertEqual(self.items("--parent", folder)[draft.name], file)
        self.assertEqual(self.search(draft.name)[0]["trail"], [{"id": folder, "name": "Target"}])
        self.request("move-file", 1, file, second)
        self.assertEqual((other / draft.name).read_bytes(), b"original")
        self.assertFalse(occupied.exists())
        self.request("reindex", second)
        (moved,) = self.search(draft.name)
        self.assertEqual((moved["id"], moved["rootId"], moved["parentId"]), (file, second, None))
        overlapping = self.scan(target)
        self.reject("move-file", 1, conflict, overlapping, error="OverlappingRoots")
        self.assertEqual(existing.read_bytes(), b"source")
        selection = [{"rootId": 1, "entryId": conflict}, {"rootId": second, "entryId": file}]
        self.assertEqual(self.request("move-files", 1, folder, selection), ["NameInUse", None])
        self.assertEqual(existing.read_bytes(), b"source")
        self.assertEqual((target / existing.name).read_bytes(), b"indexed destination")
        self.assertEqual(occupied.read_bytes(), b"original")
        self.assertFalse((other / draft.name).exists())
        self.assertEqual(self.search(draft.name)[0]["parentId"], folder)
        self.assertEqual(self.request("move-files", second, 0, [source(file)]), ["EntryChanged"])
        self.assertEqual(occupied.read_bytes(), b"original")

    def test_batch_copy_is_independent_and_preserves_originals_and_collisions(self):
        payload = bytes([127]) * (512 * 1024)
        sample = self.write("sample.bin", payload)
        os.utime(sample, (1704164645, 1704164645))
        self.write("empty.txt", "")
        self.write("blocked.txt", "source")
        dest = self.write(self.base / "dest/blocked.txt", "keep destination").parent
        self.scan()
        second = self.scan(dest)
        rows = self.items()
        original = self.search("sample.bin")[0]
        selected = [source(rows[name]) for name in ("sample.bin", "blocked.txt", "empty.txt")]
        result = self.request("copy-files", second, 0, selected)
        self.assertEqual([r["error"] for r in result], [None, "PathAlreadyExists", None])
        self.assertEqual((dest / "sample.bin").read_bytes(), payload)
        self.assertEqual((dest / "empty.txt").read_bytes(), b"")
        self.assertEqual(sample.read_bytes(), payload)
        self.assertEqual((self.root / "blocked.txt").read_bytes(), b"source")
        self.assertEqual((dest / "blocked.txt").read_bytes(), b"keep destination")
        copy = next(row for row in self.search("sample.bin") if row["rootId"] == second)
        self.assertNotEqual(copy["id"], original["id"])
        for attr in ("size", "modifiedMs"):
            self.assertEqual(copy[attr], original[attr])
        for root in (1, second):
            self.assertEqual(
                self.request("copy-files", root, 0, selected[:1])[0]["error"], "PathAlreadyExists"
            )
        self.write(dest / sample.name, "edited copy")
        self.assertEqual(sample.read_bytes(), payload)

    def test_conflicts_can_be_retried_selectively_as_numbered_siblings(self):
        dest = self.root / "Target"
        file = "Åland 📁.tar.gz"
        for directory in (self.root, dest):
            for name in (file, ".env", "changed.txt", "Data.v1/readme"):
                self.write(directory / name, "new" if directory == self.root else "old")
        self.write(dest / "Åland 📁.tar (2).gz", "second")
        self.write("independent.txt", "once")
        self.scan()
        items = self.items()
        conflicts = [file, ".env", "Data.v1", "changed.txt"]
        inputs = [source(items[name]) for name in [*conflicts, "independent.txt"]]
        copy = ("copy-files", 1, items["Target"])
        results = self.request(*copy, inputs, "--report-conflicts")
        self.assertEqual(results.pop(), {"moved": True, "error": None, "receipt": None})
        self.assertEqual([r["conflictName"] for r in results], conflicts)
        retry = []
        for i, result in enumerate(results):
            self.assertFalse(result["moved"])
            self.assertEqual(result["error"], "PathAlreadyExists")
            self.assertRegex(result["expectedCopy"], r"^[0-9a-f]{16}$")
            retry.append(dict(inputs[i], expectedCopy=result["expectedCopy"]))
        self.assertEqual(
            self.request("copy-files", 1, 0, retry[:1], "--keep-both")[0]["error"], "EntryChanged"
        )
        self.write("changed.txt", "updated while waiting")
        self.assertEqual(
            [r["error"] for r in self.request(*copy, retry, "--keep-both")],
            [None, None, None, "EntryChanged"],
        )
        for name, value in [
            (file, "old"),
            ("Åland 📁.tar (2).gz", "second"),
            ("Åland 📁.tar (3).gz", "new"),
            (".env (2)", "new"),
            ("Data.v1/readme", "old"),
            ("Data.v1 (2)/readme", "new"),
            ("changed.txt", "old"),
            ("independent.txt", "once"),
        ]:
            self.assertEqual((dest / name).read_bytes(), value.encode())
        files = names(self.listing("--parent", items["Target"]))
        self.assertCountEqual(files, os.listdir(dest))
        self.assertEqual(len(files), 9)
        self.assertTrue(self.request("copy-files", 1, 0, inputs[2:3], "--keep-both")[0]["moved"])
        self.assertEqual((self.root / "Data.v1 (2)/readme").read_bytes(), b"new")
        self.assertEqual(len(self.search("readme")), 4)

    def test_nested_copies_preserve_timestamps_within_and_across_roots(self):
        other = self.base / "other"
        incoming = self.root / "incoming"
        (incoming / "Project/Empty").mkdir(parents=True)
        self.write(incoming / "Project/draft.txt", "draft")
        self.write(incoming / "sample.txt", "sample")
        paths = ["sample.txt", "Project", "Project/Empty", "Project/draft.txt"]
        for path in paths:
            os.utime(incoming / path, (1704164645, 1704164645))
        for base in (self.root, other):
            (base / "out/target").mkdir(parents=True)
        self.scan()
        other_id = self.scan(other)
        parent = self.items()["incoming"]
        selection = [source(item, parent) for item in self.items("--parent", parent).values()]
        for base, root in [(self.root, 1), (other, other_id)]:
            target = next(r["id"] for r in self.search("target") if r["rootId"] == root)
            destination = base / "out/target"
            results = self.request("copy-files", root, target, selection)
            self.assertEqual([r["error"] for r in results], [None, None])
            self.assertCountEqual(os.listdir(destination), ["Project", "sample.txt"])
            self.assertEqual((destination / "sample.txt").read_bytes(), b"sample")
            self.assertEqual((destination / "Project/draft.txt").read_bytes(), b"draft")
            for path in paths:
                self.assertEqual((destination / path).stat().st_mtime, 1704164645)
            copied = self.listing("--parent", target, root=root)
            self.assertCountEqual(names(copied), ["Project", "sample.txt"])
            for entry in copied:
                self.assertEqual(entry["modifiedMs"], 1704164645000)

    def test_transfers_copy_and_move_whole_subtrees_without_replacing_destinations(self):
        original = self.root / "Project"
        destination = self.base / "destination"
        copied = destination / "Project"
        moved = destination / "Target/Project"
        (original / "Nested/Empty").mkdir(parents=True)
        (destination / "Target").mkdir(parents=True)
        self.write(original / "Nested/draft.txt", "draft")
        if os.name != "nt":
            (original / "Nested/link").symlink_to("../missing.txt")
        self.scan()
        second = self.scan(destination)
        project = self.items()["Project"]
        nested = self.items("--parent", project)["Nested"]
        draft = self.search("draft.txt")[0]
        target = self.items(root=second)["Target"]
        selection = [source(project)]
        self.assertEqual(
            self.request("copy-files", 1, project, selection)[0]["error"], "DestinationInsideSource"
        )
        self.assertEqual(self.request("move-files", 1, nested, selection)[0], "DestinationInsideSource")
        self.assertIsNone(self.request("copy-files", second, 0, selection)[0]["error"])
        self.assertEqual((copied / "Nested/draft.txt").read_bytes(), b"draft")
        self.assertEqual(os.listdir(copied / "Nested/Empty"), [])
        if os.name != "nt":
            self.assertEqual(os.readlink(copied / "Nested/link"), "../missing.txt")
        duplicate = next(r for r in self.search("draft.txt") if r["rootId"] == second)
        for key in ("id", "parentId"):
            self.assertNotEqual(duplicate[key], draft[key])
        self.assertEqual(self.request("copy-files", second, 0, selection)[0]["error"], "PathAlreadyExists")
        self.assertEqual(self.request("move-files", second, 0, selection)[0], "NameInUse")
        self.assertEqual((original / "Nested/draft.txt").read_bytes(), b"draft")
        (result,) = self.request("move-files", second, target, selection, "--record-undo")
        self.assertIsNone(result["error"])
        self.assertTrue(result["receipt"])
        self.assertEqual((moved / "Nested/draft.txt").read_bytes(), b"draft")
        self.assertFalse(original.exists())
        self.assertEqual(
            next(r for r in self.search("draft.txt") if r["id"] == draft["id"])["rootId"], second
        )
        refs = self.request("folder-locations", [nested, 999999, project])
        self.assertEqual([r["id"] for r in refs], [nested, project])
        self.assertEqual(refs[0]["rootId"], second)
        self.assertEqual([r["id"] for r in refs[0]["trail"]], [target, project, nested])
        self.assertIsNone(self.request("undo-moves", [result["receipt"]])[0]["error"])
        self.assertEqual((original / "Nested/draft.txt").read_bytes(), b"draft")
        self.assertEqual(next(r for r in self.search("draft.txt") if r["id"] == draft["id"])["rootId"], 1)
        self.assertEqual(
            [r["id"] for r in self.request("folder-locations", [nested])[0]["trail"]], [project, nested]
        )
        if os.name != "nt":
            os.mkfifo(original / "Nested/named-pipe")
            self.assertEqual(
                self.request("copy-files", second, target, selection)[0]["error"], "UnsupportedCopyEntry"
            )
            self.assertEqual(os.listdir(destination / "Target"), [])
            self.assertEqual(self.listing("--parent", target, root=second), [])

    def test_move_reversals_return_fresh_receipts_and_preserve_intervening_edits(self):
        target = self.root / "Next"
        target.mkdir()
        self.write("report.txt", "original")
        self.scan()
        items = self.items()
        (move,) = self.request(
            "move-files", 1, items["Next"], [{"rootId": 1, "entryId": items["report.txt"]}], "--record-undo"
        )
        receipt = move["receipt"]
        self.assertRegex(receipt["priorFingerprint"], r"^[0-9a-f]{16}$")

        def reverse(previous):
            return self.request("undo-moves", [previous], "--record-undo")[0]

        legacy = receipt.copy()
        del legacy["priorFingerprint"]
        undo = reverse(legacy)
        self.assertTrue(undo["moved"])
        self.assertEqual(undo["receipt"]["from"], receipt["to"])
        self.assertEqual(undo["receipt"]["to"], receipt["from"])
        self.assertEqual(undo["receipt"]["priorFingerprint"], receipt["fingerprint"])
        path = self.write(target / "report.txt", "another file")
        conflict = reverse(undo["receipt"])
        self.assertFalse(conflict["moved"])
        self.assertIsNone(conflict["receipt"])
        self.assertEqual(path.read_bytes(), b"another file")
        path.unlink()
        redo = reverse(undo["receipt"])
        self.assertTrue(redo["moved"])
        self.assertEqual(redo["receipt"]["priorFingerprint"], undo["receipt"]["fingerprint"])
        self.assertEqual(path.read_bytes(), b"original")
        path.write_bytes(b"changed externally")
        stale = reverse(redo["receipt"])
        self.assertEqual(stale["error"], "UndoFileChanged")
        self.assertIsNone(stale["receipt"])
        self.assertEqual(path.read_bytes(), b"changed externally")
        self.reject("undo-moves", [redo["receipt"]], "--bad-flag")

    def test_undo_restores_recorded_folders_and_preserves_conflicts(self):
        one = self.write("First/one.txt", "original one")
        two = self.write("Second/two.txt", "original two")
        self.write("Second/edited.txt", "before edit")
        target = self.root / "Target"
        target.mkdir()
        self.scan()
        sources = [
            {"rootId": 1, "entryId": self.search(name)[0]["id"]}
            for name in ("one.txt", "two.txt", "edited.txt")
        ]
        moved = self.request("move-files", 1, self.items()["Target"], sources, "--record-undo")
        self.assertEqual([r["moved"] for r in moved], [True] * 3)
        receipts = [r["receipt"] for r in moved]
        self.assertNotEqual(receipts[0]["from"]["folderId"], receipts[1]["from"]["folderId"])
        one.write_bytes(b"keep this conflict")
        edited = self.write(target / "edited.txt", "after edit")
        undone = self.request("undo-moves", receipts)
        self.assertEqual(
            [(r["moved"], r["error"]) for r in undone],
            [(False, "PathAlreadyExists"), (True, None), (False, "UndoFileChanged")],
        )
        self.assertEqual(one.read_bytes(), b"keep this conflict")
        self.assertEqual((target / one.name).read_bytes(), b"original one")
        self.assertEqual(two.read_bytes(), b"original two")
        self.assertEqual(edited.read_bytes(), b"after edit")
        self.assertEqual(self.search("two.txt")[0]["id"], sources[1]["entryId"])
        parked = one.parent.rename(self.root / "Parked")
        one.parent.mkdir()
        self.assertEqual(self.request("undo-moves", receipts[:1])[0]["error"], "UndoFolderChanged")
        one.parent.rmdir()
        parked.rename(one.parent)
        one.unlink()
        self.assertTrue(self.request("undo-moves", receipts[:1])[0]["moved"])
        self.assertEqual(one.read_bytes(), b"original one")
        self.assertFalse((target / one.name).exists())
