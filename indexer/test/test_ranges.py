import os

from fixture import EngineTest, names

START = 1_700_000_000_000
TIME = ("--modified-from", START, "--modified-before", START + 2000)
BOUNDS = ("--min-size", 10, "--max-size", 12, *TIME)
JPEG = ("--extension", ".JpG", "--category", "images", "--type", "jpeg")
OPTIONS = (*BOUNDS, *JPEG, "--sort", "name")


class Ranges(EngineTest):
    def test_one_sided_bounds_use_indexed_values_including_zero_and_signed_times(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41');
            INSERT INTO entries(root_id, name, kind, size, modified_ms, category, generation) VALUES
                (1, 'directory', 'directory', 1, -1, 'other', 1),
                (1, 'empty', 'file', 0, 0, 'other', 1),
                (1, 'large', 'file', 4294967297, NULL, 'other', 1),
                (1, 'link', 'sym_link', 1, NULL, 'other', 1),
                (1, 'missing', 'file', NULL, 1, 'other', 1),
                (1, 'negative', 'file', -1, NULL, 'other', 1);
        """)
        with self.connection() as db:
            db.execute("BEGIN IMMEDIATE")
            for action, arg in [("list", 1), ("search", "")]:
                for bounds, expected in [
                    (("--min-size", 0), ["empty", "large"]),
                    (("--max-size", 2), ["empty"]),
                    (("--min-size", 4294967297, "--max-size", 4294967298), ["large"]),
                    (("--modified-before", 0), ["directory"]),
                    (("--modified-from", 0), ["empty", "missing"]),
                    (("--modified-from", -1, "--modified-before", 1), ["directory", "empty"]),
                    (("--min-size", 0, "--modified-before", 1), ["empty"]),
                ]:
                    self.assertEqual(names(self.request(action, arg, *bounds)), expected)
            self.assertEqual(db.execute("PRAGMA user_version").fetchone()[0], 1)

    def gallery(self):
        for name, size, seconds in [
            ("shot1.jpg", 9, 0),
            ("shot2.JPG", 10, 0),
            ("shot10.jpg", 11, 1),
            ("shot11.jpg", 12, 1),
            ("shot12.jpg", 10, -1),
            ("shot13.jpg", 10, 2),
            ("shot14.jpeg", 10, 0),
            ("shot15.png", 10, 0),
            ("shot", 10, 0),
            ("a-shot.jpg", 11, 0),
            ("Old/shot3.jpg", 10, 0),
            ("Old/b-shot.jpg", 11, 1),
            ("../shot4.jpg", 11, 1),
        ]:
            path = self.write("Album/" + name, b"x" * size)
            stamp = START / 1000 + seconds
            os.utime(path, (stamp, stamp))
        os.utime(self.root / "Album/Old", (1, 1))
        self.scan()
        self.parent = self.listing()[0]["id"]

    def album(self, *args):
        return self.listing("--parent", self.parent, *args)

    def scoped(self, term, *args):
        return self.search(term, "--scope-root", 1, "--scope-parent", self.parent, *args)

    def test_locate_and_prefix_seek_count_only_filtered_siblings(self):
        self.gallery()
        rows = self.album(*OPTIONS)
        self.assertEqual(names(rows), ["a-shot.jpg", "shot2.JPG", "shot10.jpg"])
        self.assertEqual(self.album(*OPTIONS, "--limit", 1, "--offset", 1), rows[1:2])
        excluded = next(r["id"] for r in self.album() if r["name"] == "shot11.jpg")
        for flags, offset in [
            (("--locate", rows[1]["id"]), 1),
            (("--locate-name", "shot10.jpg"), 2),
            (("--locate-end",), 2),
            (("--locate", excluded), None),
            (("--locate-name", "shot13.jpg"), None),
        ]:
            self.assertEqual(self.album(*OPTIONS, *flags), {"offset": offset, "total": 3})
        for prefix, after, offset in [
            ("SHOT", rows[1]["id"], 2),
            ("sh", rows[2]["id"], 1),
            ("sh", excluded, 1),
        ]:
            self.assertEqual(
                self.album(*OPTIONS, "--locate-prefix", prefix, "--after", after),
                {"offset": offset, "total": 3, "id": rows[offset]["id"]},
            )
        self.assertEqual(self.album("--min-size", 100, "--locate-end"), {"offset": None, "total": 0})
        self.assertEqual(self.album("--modified-before", START, "--locate-end"), {"offset": 1, "total": 2})
        sizes = (*BOUNDS, *JPEG, "--sort", "size", "--direction", "desc")
        self.assertEqual(names(self.album(*sizes)), ["a-shot.jpg", "shot10.jpg", "shot2.JPG"])
        self.assertEqual(self.album(*sizes, "--locate", rows[1]["id"]), {"offset": 2, "total": 3})
        self.assertEqual(
            self.album(*TIME, *JPEG, "--sort", "size", "--locate-prefix", "sh", "--after", rows[1]["id"]),
            {"offset": 3, "total": 5, "id": rows[2]["id"]},
        )

    def test_ranges_precede_search_pages_without_pruning_ancestors(self):
        self.gallery()
        ranked = self.search("SHOT", *BOUNDS)
        self.assertEqual(
            names(ranked),
            [
                "shot",
                "shot10.jpg",
                "shot14.jpeg",
                "shot15.png",
                "shot2.JPG",
                "shot3.jpg",
                "shot4.jpg",
                "a-shot.jpg",
                "b-shot.jpg",
            ],
        )
        for term in ("shot", "sh"):
            self.assertEqual(self.search(term, *BOUNDS, "--offset", 6, "--limit", 2), ranked[6:8])
            self.assertEqual(self.search(term, *BOUNDS, "--offset", 7), ranked[7:])
        self.assertEqual(
            names(self.search("shot", *BOUNDS, *JPEG)),
            ["shot10.jpg", "shot2.JPG", "shot3.jpg", "shot4.jpg", "a-shot.jpg", "b-shot.jpg"],
        )
        rows = self.scoped("shot", *OPTIONS)
        self.assertEqual(names(rows), ["a-shot.jpg", "b-shot.jpg", "shot2.JPG", "shot3.jpg", "shot10.jpg"])
        self.assertEqual(names(rows[3]["trail"]), ["Album", "Old"])
        self.assertTrue(all(r["rootId"] == 1 for r in rows))
        self.assertEqual(self.scoped("", *OPTIONS, "--offset", 2, "--limit", 2), rows[2:4])
        self.assertEqual(self.scoped("shot", *OPTIONS, "--direction", "desc"), rows[::-1])
        self.assertEqual(self.scoped("", *BOUNDS, "--extension", "jpg", "--type", "png"), [])

    def test_worker_accepts_bounds_and_recovers_after_invalid_intervals(self):
        self.gallery()
        filters = {
            "minSize": 10,
            "maxSize": 12,
            "modifiedFrom": START,
            "modifiedBefore": START + 2000,
            "extension": "JPG",
            "page": {
                "category": "images",
                "file_type": "jpeg",
                "sort": {"column": "name"},
                "limit": 2,
                "offset": 1,
            },
        }
        options = (*OPTIONS, "--limit", 2, "--offset", 1)
        requests = [
            dict(root=1, parent=self.parent, **filters),
            dict(term="shot", scopeRoot=1, scopeParent=self.parent, **filters),
            {"root": 1, "minSize": -1, "page": {}},
            {"term": "", "maxSize": -1, "page": {}},
            {"root": 1, "maxSize": 0, "page": {}},
            {"term": "shot", "minSize": 4, "maxSize": 4, "page": {}},
            {"root": 1, "minSize": 5, "maxSize": 4, "page": {}},
            {"term": "", "modifiedFrom": START, "modifiedBefore": START, "page": {}},
            {"root": 1, "modifiedFrom": 0, "modifiedBefore": -1, "page": {}},
            {"term": "shot", "modifiedBefore": START, "page": {}},
            {
                "root": 1,
                "parent": self.parent,
                "minSize": None,
                "maxSize": None,
                "modifiedFrom": None,
                "modifiedBefore": None,
                "page": {},
            },
        ]
        self.assertEqual(
            self.server(requests),
            [
                self.album(*options),
                self.scoped("shot", *options),
                *[{"error": "InvalidArguments"}] * 7,
                self.search("shot", "--modified-before", START),
                self.album(),
            ],
        )

    def test_cli_rejects_missing_duplicate_malformed_and_empty_bounds(self):
        self.gallery()
        for args in [
            ("list", 1, "--min-size", -1),
            ("search", "", "--max-size", 0),
            ("list", 1, "--locate-end", "--min-size", 4, "--max-size", 4),
            ("search", "", "--max-size", 10, "--min-size", 11),
            ("list", 1, "--modified-from", START, "--modified-before", START),
            ("search", "", "--modified-before", 1, "--modified-from", 2),
            ("list", 1, "--modified-from"),
            ("search", "", "--min-size", "1.5"),
            ("list", 1, "--max-size", "9223372036854775808"),
            ("search", "", "--modified-before", "-9223372036854775809"),
        ]:
            self.reject(*args, error="Usage:")
        for flag in ("--min-size", "--max-size", "--modified-from", "--modified-before"):
            self.reject("search", "", flag, 1, flag, 2, error="Usage:")
