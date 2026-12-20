import json
import os
import subprocess
from itertools import product

from fixture import ENGINE, EngineTest, argument, names


class Locate(EngineTest):
    def test_worker_handles_partial_and_complete_id_lists_at_the_size_sort_limit(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41'), (2, X'42'), (3, X'43');
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 2049)
            INSERT INTO entries(root_id, name, kind, size, category, generation)
            SELECT roots.id, CAST(printf('part%d.txt', i) AS BLOB), 'file', i, 'documents', 1
            FROM n CROSS JOIN roots WHERE i <= 2046 + roots.id;
        """)
        for root, total in enumerate((2047, 2048, 2049), 1):
            page = {"sort": {"column": "size"}}
            request = {"root": root, "page": page}
            first = self.listing("--sort", "size", root=root)
            last = self.listing("--sort", "size", "--offset", total - 1, root=root)[0]
            expected = {"offset": total - 1, "total": total}
            self.assertEqual(self.server([
                request,
                dict(request, locate={"name": last["name"]}),
                dict(request, page=dict(page, offset=100)),
                dict(request, locate={"end": {}}),
                dict(request, locate={"prefix": {"text": last["name"]}}),
                dict(request, locate={"id": last["id"]}),
                dict(request, page=dict(page, offset=total - 1)),
            ]), [first, expected, self.listing("--sort", "size", "--offset", 100, root=root),
                 expected, dict(expected, id=last["id"]), expected, [last]])

    def test_positions_follow_the_complete_order_only_while_the_view_is_current(self):
        self.write("Album-2/inside", b"xx")
        self.write("album-10/inside", b"xxx")
        self.write("album-100.txt")
        self.scan()
        listing = {"root": 1, "page": {"sort": {"column": "size"}}}
        before = self.listing("--sort", "size")
        first, second, last = [row["id"] for row in before]
        with subprocess.Popen([ENGINE, "search-server", self.db], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def read(**fields):
                worker.stdin.write(argument(dict(listing, **fields)).encode() + b"\n")
                worker.stdin.flush()
                return json.loads(worker.stdout.readline())

            self.assertEqual(read(page=dict(listing["page"], offset=1)), before[1:])
            for anchor, target, offset in [(first, second, 1), (second, last, 2), (last, first, 0), (999, first, 0)]:
                self.assertEqual(read(locate={"prefix": {"text": "aL", "after": anchor}}),
                                 {"offset": offset, "total": 3, "id": target})
            self.assertEqual(read(locate={"prefix": {"text": "other"}}),
                             {"offset": None, "total": 3, "id": None})
            self.assertEqual(read(locate={"id": first}), {"offset": 0, "total": 3})
            self.assertEqual(read(locate={"name": "Album-2"}), {"offset": 0, "total": 3})
            self.assertEqual(read(locate={"name": "album-2"}), {"offset": None, "total": 3})
            self.assertEqual(read(locate={"id": first}, extension="txt"), {"offset": None, "total": 1})
            self.assertEqual(read(locate={"end": {}}, minSize=10), {"offset": None, "total": 0})

            # A different writer changes a nested size and adds a sibling
            # without a new list request to refresh the cached order.
            self.write("Album-2/deeper/file", b"xxxxx")
            self.write("extra.txt")
            self.request("reindex", 1)
            self.assertEqual(read(locate={"id": first}), {"offset": 1, "total": 4})
            self.assertEqual(read(locate={"prefix": {"text": "al"}}),
                             {"offset": 0, "total": 4, "id": second})
            self.assertEqual(read(locate={"end": {}}), {"offset": 3, "total": 4})
            self.assertEqual(read(), self.listing("--sort", "size"))
            with self.connection() as db:
                self.assertEqual(db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone(), (0, 0, 0))

    def test_worker_mixes_positions_pages_and_search_without_losing_filters(self):
        for i, name in enumerate(["Åre-1.JPG", "åre-20.jpg", "Åre-3.jpg", "Åre-4.txt", "Åre-5.jpg"]):
            self.write("Photos/" + name, b"x" * (i + 1))
        self.scan()
        folder = self.listing()[0]["id"]
        filters = ("--parent", folder, "--extension", "jpg", "--min-size", 2, "--sort", "size",
                   "--direction", "desc")
        rows = self.listing(*filters)
        self.assertEqual(names(rows), ["Åre-5.jpg", "Åre-3.jpg", "åre-20.jpg"])
        listing = {"root": 1, "parent": folder, "extension": "jpg", "minSize": 2,
                   "page": {"sort": {"column": "size", "direction": "desc"}}}
        page = dict(listing, page=dict(listing["page"], offset=1))
        requests, expected = [], []
        targets = [
            ({"end": {}}, ["--locate-end"]),
            ({"id": rows[1]["id"]}, ["--locate", rows[1]["id"]]),
            ({"name": "åre-20.jpg"}, ["--locate-name", "åre-20.jpg"]),
            ({"name": "Åre-4.txt"}, ["--locate-name", "Åre-4.txt"]),
            ({"prefix": {"text": "år"}}, ["--locate-prefix", "år"]),
            ({"prefix": {"text": "år", "after": rows[2]["id"]}},
             ["--locate-prefix", "år", "--after", rows[2]["id"]]),
        ]
        for target, flags in targets:
            request = dict(listing, locate=target)
            located = self.listing(*filters, *flags)
            requests.extend([request, page, request, listing, {"term": "jpg", "page": {}}])
            expected.extend([located, rows[1:], located, rows, self.search("jpg")])
        self.assertEqual(self.server(requests), expected)

    def test_worker_rejects_bad_positions_without_losing_the_next_read(self):
        self.write("first")
        self.scan()
        valid = {"root": 1, "page": {}, "locate": {"end": {}}}
        invalid = [
            {"term": "file", "page": {}, "locate": {"end": {}}},
            dict(valid, read={"roots": {}}),
            dict(valid, page={"offset": 1}),
            dict(valid, page={"limit": 1}),
            dict(valid, term=""),
        ]
        invalid.extend(dict(valid, locate=locate) for locate in [
            {"id": 0}, {"id": -1}, {"name": ""}, {"name": "fi\x00rst"}, {"prefix": {"text": ""}},
            {"prefix": {"text": "\x00"}}, {"prefix": {"text": "a", "after": -1}},
        ])
        self.assertEqual(self.server([*invalid, dict(valid, parent=999), valid]), [
            *[{"error": "InvalidArguments"}] * len(invalid),
            {"error": "FolderNotFound"}, {"offset": 0, "total": 1},
        ])

    def test_seek_matches_all_list_orders_including_nulls_and_ties(self):
        self.write("Folder-2/nested/payload", "large payload")
        self.write("Folder-10/payload")
        (self.root / "folder-02").mkdir()
        self.directory_link(self.root / "Folder-10", self.root / "link")
        for file, size in [
            ("Sample-10.txt", 1),
            ("sample-02.txt", 1),
            ("Sample-2.txt", 1),
            ("folder-20", 1),
            ("Folder-3.txt", 1),
            ("Folder-11.JPG", 2),
            ("東京10.JPG", 2),
            ("東京2.png", 3),
            ("no-extension", 0),
            ("unknown.bin", 1),
        ]:
            path = self.write(file, b"x" * size)
            stamp = 1700000000 + size
            os.utime(path, (stamp, stamp))
        self.scan()
        natural = self.listing()
        self.assertEqual(names(natural[:3]), ["Folder-2", "folder-02", "Folder-10"])
        self.assertEqual([r["size"] for r in self.listing("--sort", "size")[:3]], [0, 1, 13])
        self.assertEqual(
            self.listing("--locate-name", "Sample-10.txt"),
            {"offset": names(natural).index("Sample-10.txt"), "total": len(natural)},
        )
        file = names(natural).index("folder-20")
        self.assertEqual(
            self.listing("--after", natural[2]["id"], "--locate-prefix", "FoLdEr-2"),
            {"offset": file, "total": len(natural), "id": natural[file]["id"]},
        )
        for column, direction in product(
            ["name", "size", "modified", "type", "extension", "category"], ["asc", "desc"]
        ):
            with self.subTest(column=column, direction=direction):
                options = ("--sort", column, "--direction", direction)
                rows = self.listing(*options)
                for offset, row in enumerate(rows):
                    target = ("--locate", row["id"]) if offset % 2 else ("--locate-name", row["name"])
                    self.assertEqual(self.listing(*options, *target), {"offset": offset, "total": len(rows)})
                self.assertEqual(
                    self.listing("--locate-end", *options), {"offset": len(rows) - 1, "total": len(rows)}
                )
                matches = [
                    {"offset": i, "total": len(rows), "id": r["id"]}
                    for i, r in enumerate(rows)
                    if r["name"].lower().startswith("folder-")
                ]
                self.assertEqual(self.listing(*options, "--locate-prefix", "FOLDER-"), matches[0])
                for i, match in enumerate(matches):
                    self.assertEqual(
                        self.listing(*options, "--locate-prefix", "fOlDeR-", "--after", match["id"]),
                        matches[(i + 1) % len(matches)],
                    )

    def test_prefix_is_literal_case_insensitive_and_anchored(self):
        cases = [
            ("Ångström.txt", "ånGsTRÖ"),
            ("MiXÉd.txt", "mixéd.TX"),
            ("東京🌸.txt", "東京🌸"),
            ("sɐmple.txt", "SⱯm"),
            ("--after.txt", "--after"),
            ("A%name.txt", "a%"),
            ("A_name.txt", "a_"),
            ("A[1].txt", "a[1]"),
            ("A'post.txt", "a'"),
        ]
        self.write("A!name.txt")
        for name, _ in cases:
            self.write(name)
        self.scan()
        rows = self.listing()
        for name, prefix in cases:
            offset = names(rows).index(name)
            identifier = rows[offset]["id"]
            expected = {"offset": offset, "total": len(rows), "id": identifier}
            self.assertEqual(self.listing("--locate-prefix", prefix), expected)
            self.assertEqual(self.listing("--locate-prefix", prefix, "--after", identifier), expected)
        for prefix in ("name", "A*", "A?", "A!name.txtX", "ångstrom", "東京🌺", "%", "_"):
            self.assertEqual(
                self.listing("--locate-prefix", prefix), {"offset": None, "total": len(rows), "id": None}
            )

    def test_exact_sibling_identity_and_filtered_counts_on_misses(self):
        nested = self.root / "parent/nested"
        other = self.base / "other"
        (nested / "empty").mkdir(parents=True)
        for folder in (self.root, nested, other):
            self.write(folder / "Photo.JPG", "xy")
        for name in ("Photo2.jpg", "Photo10.jpg", "third.jpeg", "bundle.tar.gz", "text.txt"):
            self.write(nested / name, name)
        self.scan()
        other_id = self.scan(other)
        parent, outer = self.listing()
        folder = self.listing("--parent", parent["id"])[0]["id"]
        other_photo = self.listing(root=other_id)[0]["id"]

        def children(*args):
            return self.listing("--parent", folder, *args)

        rows = children()
        ids = {r["name"]: r["id"] for r in rows}
        photo = ids["Photo.JPG"]
        flags = ("--category", "images", "--extension", ".JpG", "--sort", "name", "--direction", "desc")
        filtered = children(*flags)
        self.assertEqual(names(filtered), ["Photo10.jpg", "Photo2.jpg", "Photo.JPG"])
        targets = [("--locate-end",), ("--locate", photo), ("--locate-name", "Photo.JPG")]
        for target in targets:
            self.assertEqual(children(*target, *flags), {"offset": 2, "total": 3})
            self.assertEqual(children("--category", "video", *target), {"offset": None, "total": 0})
            self.assertEqual(self.listing("--parent", rows[0]["id"], *target), {"offset": None, "total": 0})
        self.assertEqual(children("--type", "jpeg", "--locate-end"), {"offset": 3, "total": 4})
        self.assertEqual(
            children("--extension", "TAR.GZ", "--locate-name", "bundle.tar.gz"), {"offset": 0, "total": 1}
        )
        for after in (outer["id"], other_photo, 999999, ids["third.jpeg"], photo):
            self.assertEqual(
                children(*flags, "--locate-prefix", "ph", "--after", after),
                {"offset": 0, "total": 3, "id": filtered[0]["id"]},
            )
        self.assertEqual(
            children(*flags, "--locate-prefix", "ph", "--after", filtered[0]["id"]),
            {"offset": 1, "total": 3, "id": filtered[1]["id"]},
        )
        self.assertEqual(
            children("--type", "jpeg", "--locate-prefix", "thi"),
            {"offset": 3, "total": 4, "id": ids["third.jpeg"]},
        )
        self.assertEqual(
            children("--extension", "jpg", "--sort", "size", "--direction", "desc", "--locate-prefix", "thi"),
            {"offset": None, "total": 3, "id": None},
        )
        self.assertEqual(
            children("--category", "video", "--locate-prefix", "ph"), {"offset": None, "total": 0, "id": None}
        )
        self.assertEqual(
            self.listing("--parent", rows[0]["id"], "--locate-prefix", "ph", "--after", photo),
            {"offset": None, "total": 0, "id": None},
        )
        for target in [
            ("--locate", outer["id"]),
            ("--locate", other_photo),
            ("--locate", 999999),
            ("--locate-name", "photo.jpg"),
            ("--locate-name", "absent.jpg"),
            ("--locate-name", "third.jpeg"),
            ("--locate", ids["text.txt"]),
        ]:
            self.assertEqual(children(*flags, *target), {"offset": None, "total": 3})
        self.assertEqual(children("--locate-name", "absent"), {"offset": None, "total": len(rows)})
        self.assertEqual(children("--category", "documents", "--locate", photo), {"offset": None, "total": 1})
        for root, item in [(other_id, folder), (1, photo), (1, 999999)]:
            self.reject("list", root, "--parent", item, "--locate-end", error="FolderNotFound")

    def test_seek_options_are_exclusive_and_list_only(self):
        self.scan()
        modes = [("--locate", 1), ("--locate-name", "a"), ("--locate-end",), ("--locate-prefix", "a")]
        for mode in modes:
            self.reject("search", "", *mode)
            for conflict in [*modes, ("--limit", 1), ("--offset", 0)]:
                self.reject("list", 1, *mode, *conflict, error="Usage:")
            if mode != modes[-1]:
                self.reject("list", 1, *mode, "--after", 1, error="Usage:")
        self.reject("search", "", "--after", 1)
        for args in [
            ("--locate",),
            ("--locate", 0),
            ("--locate", -1),
            ("--locate", "x"),
            ("--locate-name",),
            ("--locate-name", ""),
            ("--locate-end", 1),
            ("--locate-prefix",),
            ("--locate-prefix", ""),
            ("--after", 1),
            ("--locate-prefix", "a", "--after"),
            ("--locate-prefix", "a", "--after", 1, "--after", 2),
        ]:
            self.reject("list", 1, *args, error="Usage:")
        for identifier in ("", 0, -1, "x", 9223372036854775808):
            self.reject("list", 1, "--locate-prefix", "a", "--after", identifier, error="Usage:")

    def test_deep_seek_in_legacy_index_is_read_only(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41'), (2, X'42');
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 100003)
            INSERT INTO entries(id, root_id, name, kind, extension, category, generation)
            SELECT 100004-i, 1, CAST(printf('part%d.txt', i) AS BLOB), 'file', 'txt', 'documents', 1 FROM n;
            INSERT INTO entries(id, root_id, name, kind, size, category, generation) VALUES
                (100004, 2, CAST('item2' AS BLOB), 'file', 5, 'other', 1),
                (100005, 2, 'Item2', 'file', 5, 'other', 1);
        """)
        with self.connection() as db:
            db.execute("BEGIN IMMEDIATE")
            position = self.listing("--locate", 3)
            self.assertEqual(position, {"offset": 100000, "total": 100003})
            start = position["offset"] // 256 * 256
            page = self.listing("--offset", start, "--limit", 256)
            self.assertEqual(page[position["offset"] - start]["id"], 3)
            # A near hit, a distant hit, wraparound and a miss with the entire
            # order available. The ID list does not hold the names themselves.
            request = {"root": 1, "page": {}}
            self.assertEqual(self.server([
                dict(request, page={"offset": start, "limit": 256}),
                dict(request, locate={"id": 3}),
                dict(request, locate={"name": "part100001.txt"}),
                dict(request, locate={"prefix": {"text": "part100001"}}),
                dict(request, locate={"prefix": {"text": "part", "after": 1}}),
                dict(request, locate={"prefix": {"text": "absent"}}),
            ]), [page, position, position, dict(position, id=3),
                 {"offset": 0, "total": 100003, "id": 100003},
                 {"offset": None, "total": 100003, "id": None}])
            self.assertEqual(
                self.listing("--locate-name", "part98765.txt"), {"offset": 98764, "total": 100003}
            )
            self.assertEqual(self.listing("--locate-end"), {"offset": 100002, "total": 100003})
            self.assertEqual(
                self.listing("--sort", "name", "--direction", "desc", "--locate", 3),
                {"offset": 2, "total": 100003},
            )
            for flags, offset, identifier in [
                (("PART100001",), 100000, 3),
                (("PART10000", "--after", 90004), 99999, 4),
                (("part", "--after", 4), 100000, 3),
                (("part10000", "--after", 1), 9999, 90004),
            ]:
                self.assertEqual(
                    self.listing("--locate-prefix", *flags),
                    {"offset": offset, "total": 100003, "id": identifier},
                )
            # Spelling breaks natural-order ties, ID breaks equal-size folded-name ties.
            self.assertEqual(self.listing("--locate-name", "Item2", root=2), {"offset": 0, "total": 2})
            self.assertEqual(self.listing("--locate-name", "item2", root=2), {"offset": 1, "total": 2})
            self.assertEqual(
                self.listing("--locate-prefix", "it", root=2), {"offset": 0, "total": 2, "id": 100005}
            )
            for direction in ("asc", "desc"):
                options = ("--sort", "size", "--direction", direction)
                self.assertEqual(
                    self.listing(*options, "--locate", 100005, root=2), {"offset": 1, "total": 2}
                )
                self.assertEqual(
                    self.listing(*options, "--locate-prefix", "it", "--after", 100004, root=2),
                    {"offset": 1, "total": 2, "id": 100005},
                )
            self.assertEqual(db.execute("PRAGMA user_version").fetchone()[0], 1)
