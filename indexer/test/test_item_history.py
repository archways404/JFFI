"""Guarded item history, with opt-in native Trash round trips on disposable files."""

import os
import sys
import unittest
from pathlib import Path
from fixture import EngineTest, names


def source(entry, parent=0):
    return {"rootId": 1, "entryId": entry, "expectedParentId": parent}


class ItemHistory(EngineTest):
    def ids(self):
        return {r["name"]: r["id"] for r in self.listing()}

    def test_create_refuses_replacements_and_new_children(self):
        self.scan()
        file = self.request("create-file", 1, 0, "new.txt", "--record-undo")
        directory = self.request("create-folder", 1, 0, "Empty", "--record-undo")
        self.assertEqual(self.ids(), {"new.txt": file["entryId"], "Empty": directory["entryId"]})
        # Same name, same size, different inode.
        (self.root / "new.txt").rename(self.base / "old")
        replacement = self.write("new.txt", b"")
        child = self.write("Empty/do-not-remove", "edited")
        results = self.request("undo-items", data=[file, directory])
        self.assertEqual([r["error"] for r in results], ["UndoFileChanged"] * 2)
        self.assertTrue(replacement.exists())
        self.assertEqual(child.read_text(), "edited")
        self.assertEqual(len(self.listing()), 2)

    def test_copy_receipt_checks_the_whole_tree_even_when_the_top_is_unchanged(self):
        self.write("Folder/nested/file.txt", "before")
        (self.root / "Target").mkdir()
        self.scan()
        ids = self.ids()
        copy = self.request("copy-files", 1, ids["Target"], [source(ids["Folder"])], "--record-undo")[0]
        self.assertTrue(copy["moved"])
        item = copy["item"]
        self.assertTrue(item["directory"])
        self.assertIsNotNone(item["parentChange"])
        self.assertEqual(item["folder"]["folderId"], ids["Target"])
        child = self.write("Target/Folder/nested/file.txt", "edited")
        self.assertEqual(self.request("undo-items", data=[item])[0]["error"], "UndoFileChanged")
        self.assertEqual(child.read_text(), "edited")
        self.assertEqual(len(self.search("file.txt")), 2)

    def test_receipt_for_collision_identifies_the_actual_copy(self):
        self.write("a.txt", "source")
        self.write("Target/a.txt", "existing")
        self.scan()
        entries = self.ids()
        request = ("copy-files", 1, entries["Target"])
        src = source(entries["a.txt"])
        conflict = self.request(*request, [src], "--report-conflicts", "--record-undo")[0]
        self.assertNotIn("item", conflict)
        again = dict(src, expectedCopy=conflict["expectedCopy"])
        item = self.request(*request, [again], "--keep-both", "--record-undo")[0]["item"]
        self.assertEqual(item["name"], "a (2).txt")
        self.assertEqual(item["entryId"], self.search(item["name"])[0]["id"])
        target = self.root / "Target"
        (target / item["name"]).write_text("mine")
        self.assertEqual(self.request("undo-items", data=[item])[0]["error"], "UndoFileChanged")
        self.assertEqual((target / "a.txt").read_text(), "existing")

    def test_rejects_replaced_parent_invalid_input_and_non_trash_sources(self):
        parent = self.root / "A"
        parent.mkdir()
        self.scan()
        item = self.request("create-file", 1, self.ids()["A"], "create", "--record-undo")
        parent.rename(self.root / "B")
        parent.mkdir()
        (self.root / "B/create").rename(parent / "create")
        self.assertEqual(self.request("undo-items", data=[item])[0]["error"], "UndoFolderChanged")
        self.reject("undo-items", data=[dict(item, name="../escape")], error="Usage:")
        self.reject("undo-items", data=[item] * 65, error="Usage:")
        other = self.request("create-file", 1, 0, "untouched", "--record-undo")
        forged = dict(other, name="outside", trashPath=str(self.root / "untouched"))
        self.assertEqual(self.request("undo-items", data=[forged])[0]["error"], "InvalidTrashLocation")
        self.assertTrue((self.root / "untouched").is_file())
        self.assertFalse((self.root / "outside").exists())


@unittest.skipUnless(sys.platform == "darwin" and os.getenv("JFFI_TEST_NATIVE_TRASH") == "1",
                     "opt in to moving disposable test entries to and from macOS Trash")
class NativeItemHistory(EngineTest):
    def setUp(self):
        super().setUp()
        # A fresh unique name per test, never a user's real items in Trash.
        self.name = self.base.name + ".txt"

    def recover(self, path, inode):
        def cleanup():
            try:
                if path.lstat().st_ino != inode:
                    return
            except FileNotFoundError:
                return
            recovery = self.base / "test-recovery"
            if not recovery.exists():
                path.rename(recovery)
        self.addCleanup(cleanup)

    def recycle(self, path, operation):
        before = path.stat().st_ino
        self.recover(Path.home() / ".Trash" / path.name, before)
        result = operation()
        self.assertTrue(result["moved"], result)
        self.assertIsNone(result["error"])
        receipt = result["item"]
        actual = Path(receipt["trashPath"])
        self.recover(actual, before)
        self.assertEqual(actual.stat().st_ino, before)
        self.assertFalse(path.exists())
        return receipt

    def replay(self, item):
        return self.request("undo-items", data=[item])[0]

    def test_new_file_round_trip_refuses_occupied_path_and_stale_receipt(self):
        self.scan()
        item = self.request("create-file", 1, 0, self.name, "--record-undo")
        path = self.root / self.name
        trashed = self.recycle(path, lambda: self.replay(item))
        self.assertEqual(self.listing(), [])
        self.write(self.name, "new arrival")
        self.assertEqual(self.replay(trashed)["error"], "PathAlreadyExists")
        self.assertEqual(path.read_text(), "new arrival")
        path.rename(self.base / "new-arrival")
        restored = self.replay(trashed)["item"]
        self.assertNotEqual(item["entryId"], restored["entryId"])
        self.assertEqual(self.listing()[0]["id"], restored["entryId"])
        self.assertFalse(self.replay(item)["moved"])
        self.assertEqual(path.read_bytes(), b"")
        # A second cycle uses the freshly issued identity.
        again = self.recycle(path, lambda: self.replay(restored))
        self.assertTrue(self.replay(again)["moved"])

    def test_trash_restore_rebuilds_both_indexed_trees_without_following_links(self):
        path = self.root / "parent" / self.name
        self.write(path / "sub/child.txt", "original")
        (path / "sub/dangling").symlink_to("missing")
        self.scan()
        nested = self.scan(path.parent)
        item = source(self.listing(root=nested)[0]["id"])
        item["rootId"] = nested
        self.assertEqual(len(self.search("child.txt")), 2)
        trash = self.recycle(path, lambda: self.request("trash-entries", [item], "--record-undo")[0])
        self.assertEqual(self.search("child.txt"), [])
        restored = self.replay(trash)
        self.assertTrue(restored["moved"], restored)
        self.assertEqual(len(self.search("child.txt")), 2)
        self.assertEqual((path / "sub/child.txt").read_text(), "original")
        self.assertTrue((path / "sub/dangling").is_symlink())
        self.assertTrue(restored["item"]["directory"])
        before, after = trash["descendants"], restored["item"]["descendants"]
        self.assertEqual(before["shape"], after["shape"])
        self.assertEqual(len(before["ids"]), 3)
        self.assertTrue(set(before["ids"]).isdisjoint(after["ids"]))

    def test_folder_copy_round_trip_leaves_original_and_newer_source_edits_alone(self):
        source_file = self.write(self.name + "/sub/one.txt", "original")
        target = self.root / "dest"
        target.mkdir()
        self.scan()
        ids = {x["name"]: x["id"] for x in self.listing()}
        copy = self.request("copy-files", 1, ids["dest"], [source(ids[self.name])], "--record-undo")[0]
        self.assertTrue(copy["moved"])
        self.assertEqual((target / self.name / "sub/one.txt").read_text(), "original")
        receipt = self.recycle(target / self.name, lambda: self.replay(copy["item"]))
        self.assertTrue(source_file.is_file())
        source_file.write_text("updated")
        restored = self.replay(receipt)
        self.assertTrue(restored["moved"], restored)
        self.assertEqual(source_file.read_text(), "updated")
        self.assertEqual((target / self.name / "sub/one.txt").read_text(), "original")
        self.assertEqual(len(self.search("one.txt")), 2)

    def test_partial_copy_undo_and_edit_in_trash(self):
        target = self.root / "dest"
        target.mkdir()
        self.write(self.name, "copy")
        self.scan()
        ids = {x["name"]: x["id"] for x in self.listing()}
        item = self.request("copy-files", 1, ids["dest"], [source(ids[self.name])], "--record-undo")[0]["item"]
        stale = self.request("create-file", 1, 0, "edited", "--record-undo")
        self.write("edited", "do not remove")

        def undo():
            failed, success = self.request("undo-items", data=[stale, item])
            self.assertFalse(failed["moved"])
            self.assertEqual(failed["error"], "UndoFileChanged")
            return success
        trash = self.recycle(target / self.name, undo)
        self.assertEqual(names(self.search(self.name)), [self.name])
        actual = Path(trash["trashPath"])
        actual.write_text("changed")
        self.assertEqual(self.replay(trash)["error"], "UndoFileChanged")
        self.assertEqual(actual.read_text(), "changed")
        self.assertEqual((self.root / self.name).read_text(), "copy")
        self.assertFalse((target / self.name).exists())
