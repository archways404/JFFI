import os

from fixture import EngineTest


class Create(EngineTest):
    def test_folder_is_searchable_and_creation_preserves_existing_names(self):
        stale = self.root / "stale"
        stale.mkdir()
        self.scan()
        stale.rmdir()
        occupied = self.write("occupied", "original")
        self.assertIsNone(self.request("create-folder", 1, 0, "Projects"))
        projects = next(row for row in self.listing() if row["name"] == "Projects")
        self.assertEqual(projects["kind"], "directory")
        self.assertIsNone(self.request("create-folder", 1, projects["id"], "New Folder"))
        self.assertEqual(os.listdir(self.root / "Projects/New Folder"), [])
        (created,) = self.search("New Folder")
        self.assertEqual((created["kind"], created["parentId"]), ("directory", projects["id"]))
        for name, code in [
            ("Projects", "PathAlreadyExists"),
            ("occupied", "PathAlreadyExists"),
            ("stale", "NameInUse"),
            ("../escape", "InvalidName"),
            ("   ", "InvalidName"),
        ]:
            self.reject("create-folder", 1, 0, name, error=code)
        self.assertEqual(occupied.read_bytes(), b"original")
        self.assertCountEqual(os.listdir(self.root), ["Projects", "occupied"])
        if os.name != "nt":
            outside = (self.root / "Projects").rename(self.base / "outside")
            self.directory_link(outside, self.root / "Projects")
            self.reject("create-folder", 1, projects["id"], "escape")
            self.assertEqual(os.listdir(outside), ["New Folder"])

    def test_files_start_empty_and_cannot_replace_existing_or_stale_names(self):
        directory = self.root / "Folder"
        directory.mkdir()
        stale = self.write("stale.txt", "old")
        self.scan()
        parent = self.items()["Folder"]
        stale.unlink()
        occupied = self.write("occupied.txt", "keep this")
        name = "Åland 📄.txt"
        self.assertIsNone(self.request("create-file", 1, parent, name))
        self.assertEqual((directory / name).read_bytes(), b"")
        (file,) = self.search("Åland")
        self.assertEqual(
            (file["name"], file["parentId"], file["size"], file["kind"], file["category"]),
            (name, parent, 0, "file", "documents"),
        )
        self.assertIsNone(self.request("create-file", 1, 0, ".env.example"))
        blocked = [
            ("occupied.txt", "PathAlreadyExists"),
            ("Folder", "PathAlreadyExists"),
            ("stale.txt", "NameInUse"),
            ("../outside", "InvalidName"),
            ("  ", "InvalidName"),
        ]
        if os.name == "nt":
            blocked.extend(
                [
                    ("OCCUPIED.TXT", "PathAlreadyExists"),
                    ("LPT1.txt", "InvalidName"),
                    ("stream:other", "InvalidName"),
                ]
            )
        for bad_name, error in blocked:
            self.reject("create-file", 1, 0, bad_name, error=error)
        self.assertEqual(occupied.read_bytes(), b"keep this")
        self.assertCountEqual(os.listdir(self.root), [".env.example", "Folder", "occupied.txt"])
        self.assertEqual(os.listdir(directory), [name])

    def test_trash_preserves_stale_selections_and_other_indexed_roots(self):
        keep = self.write("Project/Separate root/keep.txt", "original")
        self.scan()
        nested = self.scan(keep.parent)
        project = self.items()["Project"]
        file = self.items(root=nested)["keep.txt"]
        results = self.request(
            "trash-entries",
            [
                {"rootId": nested, "entryId": file, "expectedParentId": project},
                {"rootId": 1, "entryId": project, "expectedParentId": 0},
            ],
        )
        self.assertEqual(
            [(r["moved"], r["error"]) for r in results],
            [(False, "EntryChanged"), (False, "ContainsIndexedRoot")],
        )
        self.assertEqual(keep.read_bytes(), b"original")
        self.assertEqual(len(self.search("keep.txt")), 2)
        self.assertEqual(self.listing()[0]["id"], project)
