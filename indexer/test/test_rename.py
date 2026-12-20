import os
import sys

from fixture import EngineTest, names


class Rename(EngineTest):
    def test_renaming_updates_categories_and_trails_without_replacing_entries(self):
        folder = self.write("Original/draft.txt", "draft").parent
        saved = self.write(folder / "existing.md", "keep this")
        self.scan()
        directory = self.items()["Original"]
        original = self.search("draft.txt")[0]["id"]
        unindexed = self.write(folder / "unindexed.md", "keep this too")
        for name, error in [
            ("../escape", "InvalidName"),
            ("existing.md", "NameInUse"),
            ("unindexed.md", "PathAlreadyExists"),
        ]:
            self.reject("rename", 1, original, name, error=error)
        self.assertEqual(saved.read_bytes(), b"keep this")
        self.assertEqual(unindexed.read_bytes(), b"keep this too")
        self.assertEqual(self.search("draft.txt")[0]["id"], original)
        self.request("rename", 1, original, "cover.PNG")
        self.assertEqual((folder / "cover.PNG").read_bytes(), b"draft")
        self.assertEqual(self.search("draft.txt"), [])
        (cover,) = self.search("cover", "--category", "images")
        self.assertEqual((cover["id"], cover["extension"], cover["fileType"]), (original, "png", "png"))
        self.request("rename", 1, directory, "Renamed")
        self.assertEqual(self.search("cover")[0]["trail"], [{"id": directory, "name": "Renamed"}])
        self.assertEqual(self.items("--parent", directory)["cover.PNG"], original)
        self.assertEqual((self.root / "Renamed/cover.PNG").read_bytes(), b"draft")
        if sys.platform == "darwin":
            self.request("rename", 1, original, "Cover.PNG")
            self.assertEqual(self.search("cover")[0]["name"], "Cover.PNG")
        self.request("reindex", 1)
        self.assertEqual(self.search("cover")[0]["id"], original)
        self.assertEqual(self.search("Renamed")[0]["id"], directory)

    def test_batch_checks_every_item_and_protects_changed_files_during_apply_and_undo(self):
        folder = self.write("Project/first.txt", "first").parent
        self.write("Project/second.txt", "second")
        self.write("Project/Assets/nested.md", "inside")
        self.scan()
        parent = self.items()["Project"]
        extra = self.scan(folder)
        rows = self.listing("--parent", parent)
        changes = [
            {
                "entryId": row["id"],
                "oldName": row["name"],
                "newName": "new-" + row["name"],
                "isDirectory": row["kind"] == "directory",
                "size": row["size"],
                "modifiedMs": row["modifiedMs"],
            }
            for row in rows
        ]
        batch = ("rename-batch", 1, parent)
        check = (*batch, "--check")
        self.reject(*batch, data=changes, error="Usage:")
        for new_name, error in [("../outside", "InvalidName"), ("duplicate", "NameInUse")]:
            self.reject(*check, data=[dict(item, newName=new_name) for item in changes], error=error)
        for item in [dict(changes[0], oldName="other"), dict(changes[0], entryId=parent)]:
            self.reject(*check, data=[item], error="EntryChanged")

        def prepare():
            marks = self.request(*check, data=changes)
            return [dict(item, expected=marks[i]) for i, item in enumerate(changes)]

        ready = prepare()
        conflict = self.write(folder / ready[-1]["newName"], "keep")
        self.reject(*batch, data=ready, error="PathAlreadyExists")
        self.assertEqual(conflict.read_bytes(), b"keep")
        self.assertTrue((folder / "Assets").is_dir())
        conflict.unlink()
        undo_marks = self.request(*batch, data=ready)
        undo = [
            dict(item, oldName=item["newName"], newName=item["oldName"], expected=undo_marks[i])
            for i, item in enumerate(ready)
        ]
        for listing in (self.listing("--parent", parent), self.listing(root=extra)):
            self.assertCountEqual(names(listing), [item["newName"] for item in changes])
        self.assertEqual((folder / "new-Assets/nested.md").read_bytes(), b"inside")
        self.request(*batch, data=undo)
        self.assertEqual((folder / "first.txt").read_bytes(), b"first")
        self.assertEqual([r["id"] for r in self.listing("--parent", parent)], [r["id"] for r in rows])
        after = self.request(*batch, data=prepare())
        self.write(folder / "new-second.txt", "edited")
        stale = [dict(item, expected=after[i], size=None, modifiedMs=None) for i, item in enumerate(undo)]
        self.reject(*batch, data=stale, error="EntryChanged")
        self.assertEqual((folder / "new-first.txt").read_bytes(), b"first")
        self.assertEqual((folder / "new-second.txt").read_bytes(), b"edited")

    def test_indexed_operations_refresh_both_parent_timestamps(self):
        self.write("Source/Notes.md", "sample")
        self.write("Source/Pictures/Cover.svg", "cover")
        (self.root / "Target").mkdir()
        for directory in ("Source", "Target"):
            os.utime(self.root / directory, (1600000000, 1600000000))
        self.scan()
        source, target = self.items().values()
        pictures, notes = self.items("--parent", source).values()

        def verify():
            marks = []
            for row in self.listing():
                directory = self.root / row["name"]
                stamp = directory.stat().st_mtime_ns // 1_000_000
                self.assertEqual(row["size"], sum(p.stat().st_size for p in directory.rglob("*") if p.is_file()))
                self.assertEqual(row["modifiedMs"], stamp)
                change = {
                    "entryId": row["id"],
                    "oldName": row["name"],
                    "newName": "New " + row["name"],
                    "isDirectory": True,
                    "modifiedMs": stamp,
                }
                marks.extend(self.request("rename-batch", 1, 0, "--check", data=[change]))
            return marks

        def selection(item):
            return [{"rootId": 1, "entryId": item, "expectedParentId": source}]

        before = verify()
        (move,) = self.request("move-files", 1, target, selection(notes), "--record-undo")
        self.assertTrue(move["moved"])
        after = verify()
        self.assertEqual(move["receipt"]["sourceParent"], {"before": before[0], "after": after[0]})
        self.assertEqual(move["receipt"]["destinationParent"], {"before": before[1], "after": after[1]})
        (undo,) = self.request("undo-moves", [move["receipt"]], "--record-undo")
        self.assertTrue(undo["moved"])
        restored = verify()
        self.assertEqual(undo["receipt"]["sourceParent"], {"before": after[1], "after": restored[1]})
        self.assertEqual(undo["receipt"]["destinationParent"], {"before": after[0], "after": restored[0]})
        for row in (notes, pictures):
            self.assertTrue(self.request("copy-files", 1, target, selection(row))[0]["moved"])
            verify()
        self.request("create-folder", 1, source, "New")
        verify()
        self.request("create-file", 1, target, "New.txt")
        verify()
        self.request("rename", 1, notes, "First.md")
        prior = verify()[0]
        change = {"entryId": notes, "oldName": "First.md", "newName": "Final.md", "isDirectory": False}
        batch = ("rename-batch", 1, source)
        (expected,) = self.request(*batch, "--check", data=[change])
        result = self.request(*batch, "--record-undo", data=[dict(change, expected=expected)])
        self.assertEqual(result["parent"], {"before": prior, "after": verify()[0]})
        self.assertEqual(len(result["marks"]), 1)
        self.reject(*batch, "--check", "--record-undo", data=[change])
