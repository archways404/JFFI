"""The persistent worker must return the same pages as a fresh list command."""

import json
import subprocess

from fixture import ENGINE, EngineTest, argument, names


class FolderPages(EngineTest):
    def test_back_and_forward_recheck_rows_counts_and_removed_folders(self):
        for folder in ("Alpha", "Beta"):
            self.write(f"{folder}/Photo-1.jpg")
            self.write(f"{folder}/Note.txt")
        root = self.scan()
        folders = {row["name"]: row["id"] for row in self.listing(root=root)}
        a, b = folders["Alpha"], folders["Beta"]
        first = {"root": root, "parent": a, "page": {"limit": 101}}
        count = {"root": root, "parent": a, "locate": {"end": {}}, "page": {}}
        second = dict(first, parent=b)
        with subprocess.Popen([ENGINE, "search-server", self.db],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def ask(request):
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                return json.loads(worker.stdout.readline())

            initial = ask(first)
            self.assertEqual(names(initial), ["Note.txt", "Photo-1.jpg"])
            self.assertEqual(ask(count), {"offset": 1, "total": 2})
            self.assertNotEqual(ask(second), initial)
            self.assertEqual(ask(first), initial)
            self.assertEqual(names(ask(dict(first, extension="jpg"))), ["Photo-1.jpg"])
            self.assertEqual(names(ask(dict(first, page={"limit": 1}))), ["Note.txt"])
            self.assertEqual(names(ask(dict(first, page={"offset": 1}))), ["Photo-1.jpg"])
            self.assertEqual(ask(first), initial)
            with self.connection() as db:
                db.execute("UPDATE entries SET size = 12345 WHERE id = ?", (initial[0]["id"],))
            self.assertEqual(ask(first)[0]["size"], 12345)
            self.write("Alpha/Photo-2.jpg")
            self.scan()
            self.assertEqual(ask(count), {"offset": 2, "total": 3})
            self.assertEqual(names(ask(first)), ["Note.txt", "Photo-1.jpg", "Photo-2.jpg"])
            with self.connection() as db:
                db.execute("DELETE FROM entries WHERE parent_id = ?", (a,))
                db.execute("DELETE FROM entries WHERE id = ?", (a,))
            self.assertEqual(ask(first), {"error": "FolderNotFound"})
            self.assertEqual(ask(count), {"error": "FolderNotFound"})
            self.assertEqual(names(ask(second)), ["Note.txt", "Photo-1.jpg"])

    def test_reverse_search_pages_keep_ranking_nulls_and_ties_and_recount_after_sync(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,name,kind,category,generation)
            VALUES(1,1,'Left','directory','other',1),(2,2,'Right','directory','other',1);
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<4799)
            INSERT INTO entries(root_id,parent_id,name,kind,size,modified_ms,extension,file_type,category,generation)
            SELECT roots.id,roots.id,
                   CAST(printf(CASE WHEN i<50 THEN 'other-Test%d.jpg' ELSE 'Test%d.jpg' END,i) AS BLOB),
                   'file',CASE WHEN i%7<>0 THEN i%30 END,CASE WHEN i%9<>0 THEN i%111 END,
                   'jpg','jpeg','images',1
            FROM n CROSS JOIN roots;
        """)
        self.request("init")
        requests, expected = [], []

        def pages(term, total, criteria, options, cli):
            requests.append({"term": term, **criteria, "page": options, "count": True})
            expected.append({"total": total})
            for offset, limit in ((total - 215, 301), (total - 314, 100), (total, 1)):
                requests.append({"term": term, **criteria,
                                 "page": dict(options, offset=offset, limit=limit)})
                expected.append(self.search(term, *cli, "--offset", offset, "--limit", limit))

        # The last window starts with prefixes and ends in 100 infixes.
        pages("Test", 9600, {}, {}, [])
        pages('"Test"', 9600, {}, {}, [])
        pages("Test", 9600, {"extension": "jpg"}, {}, ["--extension", "jpg"])
        pages("", 9600, {}, {"category": "images"}, ["--category", "images"])
        pages("st", 4800, {"scopeRoot": 1, "scopeParent": 1}, {}, ["--scope-root", 1, "--scope-parent", 1])
        for column in ("name", "modified", "size", "category", "type", "extension"):
            for direction in ("asc", "desc"):
                pages("st", 9600, {}, {"sort": {"column": column, "direction": direction}},
                      ["--sort", column, "--direction", direction])
        self.assertEqual(self.server(requests), expected)
        with subprocess.Popen([ENGINE, "search-server", self.db], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def read(request):
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                return json.loads(worker.stdout.readline())

            self.assertEqual(read(requests[0]), {"total": 9600})
            self.assertEqual(read(requests[1]), expected[1])
            quoted = dict(requests[1], term='"Test"')
            self.assertEqual(read(quoted), expected[1])
            self.offline(2)
            self.assertEqual(read(quoted), [])
            self.assertEqual(read(requests[1]), [])
            self.assertEqual(read(requests[0]), {"total": 4800})
            self.assertEqual(read(dict(requests[0], page={"include_offline": True})), {"total": 9600})

    def test_dense_filter_continuation_keeps_case_insensitive_ties_and_trails(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES (1,X'41'), (2,X'42');
            WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i < 2500)
            INSERT INTO entries(id,root_id,name,kind,category,generation)
            SELECT i,1+i%2,printf('Folder-%d',i),'directory','other',1 FROM n;
            WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i < 10)
            INSERT INTO entries(root_id,parent_id,name,kind,size,extension,file_type,category,generation)
            SELECT root_id,id,CAST(printf(CASE WHEN id%3=0 THEN 'PHOTO-%d.JPG' ELSE 'photo-%d.jpg' END, i) AS BLOB),
                   'file',i,'jpg','jpeg','images',1 FROM entries CROSS JOIN n WHERE kind='directory';
        """)
        self.scan()
        requests, expected = [], []
        for field in ("category", "extension"):
            option = ["--category", "images"] if field == "category" else ["--extension", "jpg"]
            for offset, limit in [(0, 101), (100, 101), (175, 700), (2497, 8), (2500, 21),
                                  (12, 4), (24980, 31), (25000, 1), (200, 101)]:
                page = {"offset": offset, "limit": limit}
                request = {"term": "", "page": page}
                if field == "category":
                    page[field] = "images"
                else:
                    request[field] = "jpg"
                requests.append(request)
                expected.append(self.search("", *option, "--offset", offset, "--limit", limit))
        self.assertEqual(len(expected[3]), 8)
        self.assertEqual(len(expected[6]), 20)
        self.assertEqual(self.server(requests), expected)
        with subprocess.Popen([ENGINE, "search-server", self.db], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def read(request):
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                return json.loads(worker.stdout.readline())

            self.assertEqual(read(requests[0]), expected[0])
            self.offline(2)
            # The old anchor is no longer valid. Recompute the page from
            # the beginning against only the remaining online locations.
            after = self.search("", "--category", "images", "--offset", 100, "--limit", 101)
            self.assertNotEqual(after, expected[1])
            self.assertEqual(read(requests[1]), after)

    def test_filter_only_search_rechecks_availability_and_membership_after_commits(self):
        extra = self.base / "other"
        for root in (self.root, extra):
            for i in range(15):
                self.write(root / "album" / f"photo-{i}.jpg", bytes(i))
        self.scan()
        second = self.scan(extra)
        with subprocess.Popen([ENGINE, "search-server", self.db], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def images(offset, offline=False):
                request = {"term": "", "page": {"offset": offset, "category": "images", "include_offline": offline}}
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                rows = json.loads(worker.stdout.readline())
                cli = ["--category", "images", "--offset", offset]
                if offline:
                    cli.append("--include-offline")
                self.assertEqual(rows, self.search("", *cli))
                return rows

            self.assertEqual(len(images(1)), 29)
            self.offline(second)
            self.assertEqual(len(images(0)), 15)
            self.assertEqual(len(images(1)), 14)
            self.assertEqual(len(images(1, True)), 29)
            self.assertEqual(len(images(1)), 14)
            self.write("album/new.png")
            self.request("reindex", 1)
            self.assertEqual(images(0)[0]["name"], "new.png")
            self.assertEqual(len(images(1)), 15)

    def test_explicit_search_pages_preserve_terms_trails_ties_and_offline_scope(self):
        extra = self.base / "other"
        for root in (self.root, extra):
            for album in ("Left", "Right"):
                for i in range(13):
                    self.write(root / album / f"Sample-{i}.jpg", bytes(i % 3))
                    self.write(root / album / f"Export-{i}.png", bytes(i % 5))
        self.scan()
        second = self.scan(extra)
        left = self.items()["Left"]
        self.offline(second)
        requests, expected = [], []

        def compare(term, column, direction, criteria, options, cli):
            results = self.search(term, "--sort", column, "--direction", direction, *cli)
            for offset, limit in [(3, 5), (0, 3), (9, 21), (18, 12)]:
                page = {"sort": {"column": column, "direction": direction},
                        "offset": offset, "limit": limit, **options}
                requests.append({"term": term, **criteria, "page": page})
                expected.append(results[offset:offset + limit])

        for column in ("name", "modified", "size", "category", "type", "extension"):
            for direction in ("asc", "desc"):
                compare("Sample", column, direction, {}, {}, [])
                compare("Export", column, direction, {}, {}, [])
        compare("Export", "extension", "desc", {}, {"include_offline": True}, ["--include-offline"])
        compare("Export", "extension", "desc", {"scopeRoot": 1}, {}, ["--scope-root", 1])
        compare("Export", "extension", "desc", {"scopeRoot": 1, "scopeParent": left}, {},
                ["--scope-root", 1, "--scope-parent", left])
        compare("", "name", "asc", {"scopeRoot": 1, "scopeParent": left}, {},
                ["--scope-root", 1, "--scope-parent", left])
        # A direct listing can have the same location and filters, but
        # returns a different JSON shape and uses folder-first ordering.
        requests.append({"root": 1, "parent": left, "page": {
            "offset": 3, "sort": {"column": "name", "direction": "asc"}}})
        expected.append(self.listing("--parent", left, "--offset", 3))
        compare("", "size", "desc", {"extension": "jpg", "minSize": 1}, {},
                ["--extension", "jpg", "--min-size", 1])
        self.assertEqual(self.server(requests), expected)

    def test_paged_filters_and_all_sort_columns_match_fresh_reads(self):
        for i in range(64):
            self.write(f"Snap-{i}.{'jpg' if i % 2 else 'png'}", bytes(i % 11))
        for i in range(7):
            self.write(f"Set-{i}/nested/file.txt", bytes(i * 5))
        self.scan()
        requests, expected = [], []

        def check(column, direction, options, cli):
            page = {"sort": {"column": column, "direction": direction}, **options.get("page", {})}
            result = self.listing("--sort", column, "--direction", direction, *cli)
            for offset, limit in [(1, 13), (0, 7), (7, 3), (11, 33)]:
                requests.append({
                    "root": 1, **options, "page": {**page, "offset": offset, "limit": limit},
                })
                expected.append(result[offset:offset + limit])

        for column in ("name", "size", "modified", "type", "category", "extension"):
            for direction in ("asc", "desc"):
                check(column, direction, {}, [])
        # Alternate equal-length strings while the JSON decoder reuses memory.
        # A stale view keyed by the address of a borrowed string can look valid.
        for ext in (".jpg", ".png", ".JPG"):
            check("name", "asc", {"extension": ext}, ["--extension", ext])
        for kind in ("jpeg", "png", "jpeg"):
            check("size", "asc", {"page": {"file_type": kind}}, ["--type", kind])
        for lower, upper in [(1, 8), (3, 8), (3, 9)]:
            check("modified", "desc", {"minSize": lower, "maxSize": upper},
                  ["--min-size", lower, "--max-size", upper])
        check("type", "asc", {"page": {"category": "documents"}}, ["--category", "documents"])
        check("type", "asc", {"page": {"category": "images"}}, ["--category", "images"])
        self.assertEqual(self.server(requests), expected)

    def test_folder_size_order_expires_when_nested_files_change(self):
        self.write("small/child.txt", b"xx")
        self.write("large/data.txt", b"1234567")
        self.write("after.txt", b"123")
        self.scan()
        with subprocess.Popen([ENGINE, "search-server", self.db], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def sizes():
                request = {"root": 1, "page": {"sort": {"column": "size"}, "offset": 1}}
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                return [(row["name"], row["size"]) for row in json.loads(worker.stdout.readline())]

            self.assertEqual(sizes(), [("large", 7), ("after.txt", 3)])
            self.write("small/deeper/extra.txt", bytes(20))
            self.request("reindex", 1)
            self.assertEqual(sizes(), [("small", 22), ("after.txt", 3)])
            with self.connection() as db:
                self.assertEqual(db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone(), (0, 0, 0))

    def test_worker_preserves_natural_order_and_does_not_mix_views(self):
        for parent in ("Photos", "Audio"):
            for i in range(124):
                self.write(f"{parent}/{parent}-{i}.jpg", bytes(i))
            self.write(f"{parent}/Set-10/file")
            self.write(f"{parent}/Set-2/file")
            self.write(f"{parent}/sample.txt")
        self.scan()
        folders = self.items()
        photos, audio = folders["Photos"], folders["Audio"]
        requests, expected = [], []

        def page(folder, offset, direction="asc", limit=17):
            requests.append({
                "root": 1, "parent": folder,
                "page": {"offset": offset, "limit": limit, "sort": {"column": "name", "direction": direction}},
            })
            expected.append(self.listing("--parent", folder, "--offset", offset, "--limit", limit,
                                         "--sort", "name", "--direction", direction))

        page(photos, 100)
        page(photos, 0)
        page(photos, 60, limit=1000)
        page(photos, 1, "desc")
        page(photos, 25, "desc")
        page(audio, 5, "desc")
        page(photos, 12)
        for option, cli in [
            ({"extension": "jpg", "minSize": 40}, ("--extension", "jpg", "--min-size", 40)),
            ({"page": {"category": "documents"}}, ("--category", "documents")),
            ({"page": {"file_type": "jpeg"}}, ("--type", "jpeg")),
            ({"page": {"sort": {"column": "size", "direction": "desc"}}}, ("--sort", "size", "--direction", "desc")),
        ]:
            requests.append({"root": 1, "parent": photos, **option, "page": {"offset": 1, **option.get("page", {})}})
            expected.append(self.listing("--parent", photos, "--offset", 1, *cli))
        page(photos, 119)
        page(photos, 127)
        page(photos, 2**63 - 1)
        self.assertEqual(self.server(requests), expected)

    def test_one_worker_tracks_commits_without_holding_a_read_transaction(self):
        for i in range(148):
            self.write(f"part-{i}.txt")
        self.scan()
        with subprocess.Popen([ENGINE, "search-server", self.db], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def check(offset):
                payload = {"root": 1, "page": {"limit": 35, "offset": offset}}
                worker.stdin.write(argument(payload).encode() + b"\n")
                worker.stdin.flush()
                rows = json.loads(worker.stdout.readline())
                self.assertEqual(rows, self.listing("--offset", offset, "--limit", 35))
                return names(rows)

            check(100)
            self.assertEqual(check(0)[0], "part-0.txt")
            (self.root / "part-0.txt").rename(self.root / "part-999.txt")
            self.request("reindex", 1)
            self.assertEqual(check(0)[0], "part-1.txt")
            self.assertEqual(check(140)[-1], "part-999.txt")
            self.write("first.txt")
            self.request("reindex", 1)
            self.assertEqual(check(100)[0], "part-100.txt")
            (self.root / "first.txt").unlink()
            self.write("part-120.txt", b"new length")
            self.request("reindex", 1)
            self.assertEqual(check(100)[0], "part-101.txt")
            with self.connection() as db:
                self.assertEqual(db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone(), (0, 0, 0))
            check(108)

    def test_worker_extends_the_order_across_page_sizes_and_sorts(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41'), (2, X'42');
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i < 8191)
            INSERT INTO entries(root_id, name, kind, category, generation)
            SELECT 1, CAST(printf('File-%d', (i*787)%8192) AS BLOB), 'file', 'other', 1 FROM n;
            INSERT INTO entries(root_id, name, kind, category, generation)
            VALUES (2, 'A', 'file', 'other', 1), (2, 'B', 'file', 'other', 1);
        """)
        requests, expected = [], []
        for direction in ("asc", "desc"):
            numbers = list(range(8192))
            if direction == "desc":
                numbers.reverse()
            for offset, limit in (
                (100, 101), (410, 101), (412, 101), (1010, 901), (1900, 901),
                (0, 1000), (4050, 100), (8100, 101), (8192, 1), (12, 100),
            ):
                requests.append({"root": 1, "page": {
                    "sort": {"column": "name", "direction": direction},
                    "offset": offset, "limit": limit,
                }})
                expected.append([f"File-{i}" for i in numbers[offset:offset + limit]])
        requests.extend([{"root": 2, "page": {"offset": 1}}, {"root": 1, "page": {"offset": 1, "limit": 1}}])
        expected.extend([["B"], ["File-1"]])
        self.assertEqual(list(map(names, self.server(requests))), expected)

    def test_scrolling_and_locating_mixed_siblings_matches_a_fresh_sort(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41');
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i < 431)
            INSERT INTO entries(root_id, name, kind, size, modified_ms, extension, file_type, category, generation)
            SELECT 1, CAST(printf(CASE WHEN i%3=0 THEN '%s-東京%05d' ELSE '%s-東京%d' END,
                                  stem, (i*97)%432) AS BLOB),
                   CASE WHEN i%7=0 THEN 'directory' WHEN i%11=0 THEN 'sym_link' ELSE 'file' END,
                   CASE WHEN i%7=0 OR i%5<>0 THEN i%13 END, CASE WHEN i%8<>0 THEN i%17-9 END,
                   CASE i%4 WHEN 0 THEN 'JPG' WHEN 1 THEN 'jpg' WHEN 2 THEN 'txt' END,
                   CASE WHEN i%4<2 THEN 'jpeg' WHEN i%4=2 THEN 'txt' END,
                   CASE WHEN i%4<2 THEN 'images' WHEN i%4=2 THEN 'documents' ELSE 'other' END, 1
            FROM n CROSS JOIN (SELECT 'Photo' AS stem UNION ALL SELECT 'photo');
        """)
        for column in ("name", "modified", "size", "type", "extension", "category"):
            for direction in ("asc", "desc"):
                sort = {"column": column, "direction": direction}
                rows = self.listing("--limit", 1000, "--sort", column, "--direction", direction)
                self.assertEqual(len(rows), 864)
                pages = [(0, 17), (100, 101), (604, 101), (0, 1000), (850, 101), (864, 1)]
                requests = [{"root": 1, "page": {"sort": sort, "offset": start, "limit": limit}}
                            for start, limit in pages]
                expected = [rows[start:start + limit] for start, limit in pages]
                requests.append({"root": 1, "page": {"sort": sort}, "locate": {"id": rows[623]["id"]}})
                expected.append({"offset": 623, "total": len(rows)})
                self.assertEqual(self.server(requests), expected)

        # Older indexes need a subtree sum for directories without a stored size.
        with self.connection() as db:
            db.execute("UPDATE entries SET size = NULL WHERE id = 1")
            db.execute("""INSERT INTO entries(root_id, parent_id, name, kind, size, category, generation)
                          VALUES (1, 1, 'child', 'file', 1234, 'other', 1)""")
        page = {"sort": {"column": "size", "direction": "desc"}}
        results = self.server([{"root": 1, "page": dict(page, offset=400)}, {"root": 1, "page": page}])
        self.assertEqual(results[1][0]["size"], 1234)
        self.assertEqual(results[1], self.listing("--sort", "size", "--direction", "desc"))

    def test_filtered_pages_and_positions_follow_only_matching_siblings(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41');
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<5999)
            INSERT INTO entries(root_id, name, kind, size, modified_ms, extension, file_type, category, generation)
            SELECT 1, CAST(printf('Frame-%d%s', i, CASE WHEN i%5=0 THEN '' ELSE '.jpg' END) AS BLOB),
                   CASE WHEN i%5=0 THEN 'directory' ELSE 'file' END, 5999-i, i,
                   CASE WHEN i%5<>0 THEN 'jpg' END, CASE WHEN i%5<>0 THEN 'jpeg' END,
                   CASE WHEN i%5=0 THEN 'other' ELSE 'images' END, 1 FROM n;
        """)
        requests, expected = [], []
        for direction in ("asc", "desc"):
            indices = list(range(6000))
            if direction == "desc":
                indices.reverse()
            folders = [i for i in indices if i % 5 == 0]
            files = [i for i in indices if i % 5 != 0]
            for column, filters, page, order in [
                ("name", {}, {"category": "images"}, files),
                ("name", {"modifiedFrom": 700}, {}, [i for i in folders + files if i >= 700]),
                ("size", {"extension": "JPG", "minSize": 1100}, {}, [i for i in reversed(files) if 5999-i >= 1100]),
                ("modified", {}, {"file_type": "jpeg"}, files),
                ("name", {"minSize": 6000}, {}, []),
            ]:
                listing = {"root": 1, **filters}
                page = {**page, "sort": {"column": column, "direction": direction}}
                for offset in (0, 100, 1200, 2800, 4700, 0):
                    requests.append({**listing, "page": dict(page, offset=offset, limit=101)})
                    expected.append([i + 1 for i in order[offset:offset + 101]])
                requests.append({**listing, "page": page, "locate": {"end": {}}})
                expected.append({"offset": len(order) - 1 if order else None, "total": len(order)})
        actual = self.server(requests)
        self.assertEqual([[r["id"] for r in rows] if isinstance(rows, list) else rows for rows in actual], expected)

    def test_prefetched_and_full_orders_keep_the_same_filename_ties(self):
        # The beginning looks sorted. Later rows include earlier timestamps,
        # nulls and names that differ only by ASCII case. Sampled scan order
        # must never determine the membership or tie order of a page.
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41');
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<4095)
            INSERT INTO entries(root_id, name, kind, size, modified_ms, category, generation)
            SELECT 1, CAST(printf('%s-%04d', CASE WHEN i%2=0 THEN 'Åb' ELSE 'ÅB' END,
                                  CASE WHEN i<2048 THEN i/2 ELSE 3071-i/2 END) AS BLOB),
                   'file', (i/2)%3, CASE WHEN i<2048 THEN i/4 WHEN i%7<>0 THEN 2000-i/2 END,
                   'other', 1 FROM n;
        """)
        requests, expected = [], []
        with self.connection() as db:
            for column, field in (("modified", "modified_ms"), ("size", "size")):
                for direction in ("asc", "desc"):
                    order = [row[0] for row in db.execute(
                        f"SELECT id FROM entries ORDER BY {field} {direction} NULLS LAST, "
                        "lower(CAST(name AS TEXT)), id")]
                    sort = {"column": column, "direction": direction}
                    for offset in (0, 100, 1200, 2000, 3000, 4050, 0):
                        requests.append({"root": 1, "page": {"limit": 101, "offset": offset, "sort": sort}})
                        expected.append(order[offset:offset + 101])
        self.assertEqual([[row["id"] for row in rows] for rows in self.server(requests)], expected)

    def test_oversized_and_empty_folders_still_page_normally(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41'), (2, X'42');
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i < 131072)
            INSERT INTO entries(root_id, name, kind, category, size, generation)
            SELECT 1, printf('File-%d', i), 'file', 'other', i%17, 1 FROM n;
        """)
        req = {"root": 1, "page": {"offset": 131071, "limit": 3}}
        boundary = {"root": 1, "page": {"offset": 131070, "limit": 2}}
        empty = {"root": 2, "page": {"offset": 100, "limit": 5}}
        rows = self.server([req, boundary, req, empty, {**empty, "page": {"offset": 0}}, {**req, "root": 2}])
        self.assertEqual(names(rows[0]), ["File-131071", "File-131072"])
        self.assertEqual(names(rows[1]), ["File-131070", "File-131071"])
        self.assertEqual(rows[0], rows[2])
        self.assertEqual(rows[3:], [[], [], []])

        # A window that contains the last item may lack earlier siblings.
        # Locate must use absolute ranks and never count just the cached IDs.
        locate = {"root": 1, "page": {}, "locate": {"end": {}}}
        results = self.server([req, locate, dict(locate, locate={"id": 2}),
                               {"root": 1, "page": {"offset": 2**63 - 1, "limit": 4}}, boundary])
        self.assertEqual(results, [rows[0], {"offset": 131072, "total": 131073},
                                   {"offset": 1, "total": 131073}, [], rows[1]])

        sizes = sorted(range(131073), key=lambda i: (-(i % 17), f"file-{i}"))
        for column, order in (("name", range(131072, -1, -1)), ("size", sizes)):
            sort = {"column": column, "direction": "desc"}
            offsets = [131050, 131024, 131072, 104235, 0, 8100, 8180, 33000, 64000, 131072, 70000]
            pages = [{"root": 1, "page": {"offset": i, "limit": 55, "sort": sort}} for i in offsets]
            expected = [[f"File-{i}" for i in order[o:o + 55]] for o in offsets]
            self.assertEqual(list(map(names, self.server(pages))), expected)
            # Explicitly sorted searches can share the same bounded order
            # because this fixture has only files with distinct ASCII names.
            search = [{"term": "File", "page": p["page"]} for p in pages]
            self.assertEqual(list(map(names, self.server(search))), expected)
