"""Counts for indexed searches must agree with the rows, before pagination."""

import json
import subprocess
import unicodedata

from fixture import ENGINE, EngineTest, argument


class SearchTotals(EngineTest):
    def test_empty_term_count_tracks_short_names_folders_and_reindex(self):
        self.request("init")
        with subprocess.Popen([ENGINE, "search-server", self.db],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def check(expected, include_offline=False, **filters):
                request = dict(term="", count=True, page={"include_offline": include_offline}, **filters)
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                self.assertEqual(json.loads(worker.stdout.readline()), {"total": expected}, request)

            check(0)
            first = self.write("x")
            self.write("Å")
            child = self.write("d/y")
            root = self.scan()
            # Each entry counts even when no name is long enough to make
            # a trigram. The same reader must see later commits.
            check(4)
            child.unlink()
            first.rename(self.root / "example.txt")
            self.request("reindex", root)
            check(3)
            check(1, extension="txt")
            other = self.base / "Other"
            other.mkdir()
            (other / "z").touch()
            second = self.scan(other)
            check(4)
            check(3, scopeRoot=root)
            self.offline(second)
            check(3)
            check(4, include_offline=True)
            self.request("remove-root", root)
            check(0)
            check(1, include_offline=True)
            self.request("remove-root", second)
            check(0, include_offline=True)

    def test_short_totals_count_each_filename_once_across_reindex(self):
        first = self.write("aaaaa.TXT")
        second = self.write("aAa-AAA.txt")
        self.write("ÅåÅå.log")
        root = self.scan()
        with subprocess.Popen([ENGINE, "search-server", self.db],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def check():
                names = [unicodedata.normalize("NFC", path.name.lower()) for path in self.root.iterdir()]
                for term in ("a", "AA", "aaa", "AAAA", "Å", "åÅ", "Ååå", "txt", ".", "x", "zzz"):
                    request = dict(term=term, count=True, page={})
                    worker.stdin.write(argument(request).encode() + b"\n")
                    worker.stdin.flush()
                    expected = sum(term.lower() in name for name in names)
                    self.assertEqual(json.loads(worker.stdout.readline()), {"total": expected}, term)

            check()
            first.rename(self.root / "other.bin")
            second.unlink()
            self.request("reindex", root)
            check()
            self.write("aaaAAA.txt")
            self.request("reindex", root)
            check()

    def compare_rows(self, requests):
        replies = self.server([q for request in requests for q in (request, dict(request, count=True))])
        self.assertEqual(len(replies), 2 * len(requests))
        for query, rows, result in zip(requests, replies[::2], replies[1::2]):
            with self.subTest(query=query):
                self.assertIsInstance(rows, list)
                self.assertLess(len(rows), 100)
                self.assertEqual(result, {"total": len(rows)})

    def test_file_type_alone_includes_every_saved_category_and_preserves_visibility(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,name,kind,category,generation)
                VALUES(1,1,'.GiT','directory','other',1);
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,file_type,size,generation) VALUES
                (2,1,NULL,'a.jpg','file','images','jpeg',10,1),
                (3,1,NULL,'b.jpg','file','other','jpeg',20,1),
                (4,1,NULL,'c.jpg','file','legacy','jpeg',30,1),
                (5,1,1,'d.jpg','file','images','jpeg',40,1),
                (6,2,NULL,'e.jpg','file','images','jpeg',50,1),
                (7,1,NULL,'f.png','file','images','png',60,1);
        """)
        self.request("init")
        self.offline(2)
        for quiet in (False, True):
            for include_offline in (False, True):
                page = {"file_type": "jpeg", "include_offline": include_offline}
                query = dict(term="", hideNoise=quiet, page=page)
                expected = [2, 3, 4] + ([] if quiet else [5]) + ([6] if include_offline else [])
                rows, total, sorted_rows, images, missing = self.server([
                    query, dict(query, count=True),
                    dict(query, minSize=20, page=dict(page, sort={"column": "size", "direction": "desc"})),
                    dict(query, count=True, page=dict(page, category="images")),
                    dict(query, count=True, page=dict(page, file_type="missing")),
                ])
                self.assertEqual([row["id"] for row in rows], expected)
                self.assertEqual(total, {"total": len(expected)})
                self.assertEqual([row["id"] for row in sorted_rows], list(reversed(expected[1:])))
                self.assertEqual(images, {"total": len(expected) - 2})
                self.assertEqual(missing, {"total": 0})

    def test_scopes_filters_and_unicode_follow_the_rows_before_and_after_migration(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,generation) VALUES
                (1,1,NULL,'Photos','directory','other',1),
                (2,1,1,'Inner','directory','other',1),
                (3,1,NULL,'Photo.jpg','sym_link','other',1),
                (4,2,NULL,'Other','directory','other',1);
        """)
        with self.connection() as db, db:
            db.execute("BEGIN")
            db.executemany("""
                INSERT INTO entries(root_id,parent_id,name,kind,size,modified_ms,extension,file_type,category,generation)
                VALUES(?,?,?,'file',?,?,?,?,?,1)
            """, [(2 if parent == 4 else 1, parent, name.encode(), size, i, ext, kind, category)
                  for parent in (None, 1, 2, 4)
                  for i, (name, size, ext, kind, category) in enumerate((
                      ('Photo.JPG', 12, 'jpg', 'jpeg', 'images'),
                      ('other-PHOTO.jpg', 10, 'jpg', 'jpeg', 'images'),
                      ('photo.png', 9, 'png', 'png', 'images'),
                      ('xxxyy.東京', None, '東京', None, 'other'),
                      ('%_a"b_😀📷_-plus.txt', 1, 'txt', 'txt', 'documents'),
                      ('report.tar.gz', -1, 'tar.gz', 'tar.gz', 'archives'),
                      ('ÄÅä.txt', 0, 'txt', 'txt', 'documents'),
                  ))])
        requests = []
        for term in ('', 'p', 'PH', 'Photo', 'oto', '東京', '😀', '😀📷', 'Åä', 'Ä', '%', '_',
                     'x', 'xx', 'a"', '"b', '"', 'a"b', 'tar.gz', 'y.', 'nothing'):
            for scope in ({}, {"scopeRoot": 1}, {"scopeRoot": 1, "scopeParent": 1}):
                for filters, page in (
                    ({}, {}), ({"extension": ".JPG"}, {}), ({}, {"category": "images", "file_type": "jpeg"}),
                    ({"minSize": 10, "maxSize": 12, "modifiedFrom": 1, "modifiedBefore": 4}, {}),
                    ({"extension": "tar.gz"}, {"sort": {"column": "size", "direction": "desc"}}),
                ):
                    requests.append(dict(term=term, page=page, **filters, **scope))
        self.compare_rows(requests)
        self.request("init")
        self.compare_rows(requests)
        self.offline(2)
        self.compare_rows(requests)
        self.compare_rows([dict(q, page=dict(q["page"], include_offline=True)) for q in requests])
        self.assertEqual(self.search("photo", "--scope-root", 2, "--count"), {"total": 0})
        self.assertEqual(self.search("photo", "--scope-root", 2, "--include-offline", "--count"), {"total": 3})
        self.assertEqual(self.search("photo", "--extension", "jpg", "--count"), {"total": 6})
        self.assertEqual(self.search("photo", "--scope-root", 1, "--scope-parent", 1, "--count"), {"total": 6})

    def test_total_is_independent_of_cached_page_and_rechecks_later_writes(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41');
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<24999)
            INSERT INTO entries(root_id,name,kind,category,extension,file_type,generation)
            SELECT 1, CAST(printf('Report-%05d.txt',i) AS BLOB), 'file', 'documents', 'txt',
                   CASE WHEN i % 10 = 0 THEN 'txt' END, 1 FROM n;
            INSERT INTO entries(root_id,name,kind,category,file_type,generation)
            VALUES(1,'Log.bin','file','other','txt',1);
        """)
        self.request("init")
        query = {"term": "report", "page": {"sort": {"column": "name"}}}
        rows, total, next_rows, mixed, single, category, other = self.server([
            dict(query, page=dict(query["page"], offset=100, limit=101)),
            dict(query, count=True),
            dict(query, page=dict(query["page"], offset=200, limit=101)),
            dict(query, term="t", extension="txt", count=True),
            dict(query, term="t", count=True),
            dict(query, term="t", page={"category": "documents"}, count=True),
            dict(query, term="t", page={"category": "documents", "file_type": "jpeg"}, count=True),
        ])
        self.assertEqual(total, {"total": 25000})
        self.assertEqual(category, total)
        self.assertEqual(other, {"total": 0})
        self.assertEqual(total, mixed)
        self.assertEqual(total, single)
        # A dense short term can start from the type index. Names still
        # have to match, even for an entry with the right type.
        typed = dict(term="RE", page={"file_type": "txt"}, count=True)
        self.assertEqual(self.server([typed, dict(typed, term="rt-")]), [{"total": 2500}] * 2)
        self.assertEqual(rows[-1], next_rows[0])
        self.assertEqual(self.search("report", "--count"), total)
        self.write("New Report.txt")
        self.scan()
        self.assertEqual(self.search("report", "--count"), {"total": 25001})

    def test_text_sorts_match_sqlite_nocase_and_place_missing_values_last(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41'),(2,X'42');
            INSERT INTO entries(root_id,name,kind,category,extension,file_type,generation) VALUES
                (1,'Report','directory','other',NULL,NULL,1),
                (1,'Report-link','sym_link','other',NULL,NULL,1),
                (1,'Report-z.TXT','file','documents','TXT','TXT',1),
                (1,'Report-a.txt','file','documents','txt','txt',1),
                (2,'Report-a.txt','file','documents','Txt','txt',1),
                (1,'Report-b.Å','file','other','Å',NULL,1),
                (1,'Report-c.å','file','other','å',NULL,1),
                (1,'Report-d.tar.gz','file','archives','tar.gz','tar.gz',1),
                (1,'Report-e.tar','file','archives','tar','tar',1),
                (1,'Report-plain','file','other',NULL,NULL,1);
        """)
        self.request("init")
        for column in ("type", "extension", "category"):
            for direction in ("asc", "desc"):
                with self.subTest(column=column, direction=direction):
                    # The one-shot command orders through SQLite. Ask a single
                    # worker for overlapping windows and the unpaged count.
                    expected = self.search("report", "--sort", column, "--direction", direction)
                    self.assertEqual(len(expected), 10)
                    sort = dict(column=column, direction=direction)
                    requests = [dict(term="report", page=dict(sort=sort, limit=3, offset=i))
                                for i in range(0, 10, 2)]
                    pages = self.server([*requests, dict(term="report", page={}, count=True)])
                    self.assertEqual(pages[-1], {"total": len(expected)})
                    for i, rows in zip(range(0, 10, 2), pages[:-1]):
                        self.assertEqual(rows, expected[i:i + 3])

    def test_sort_fallback_never_publishes_a_partial_heap_count(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41');
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<199)
            INSERT INTO entries(root_id,name,kind,category,modified_ms,generation)
            SELECT 1, CAST(printf('Report-%05d.txt',i) AS BLOB), 'file', 'documents', i, 1 FROM n;
            INSERT INTO entries(root_id,name,kind,category,modified_ms,extension,file_type,generation)
            VALUES(1, CAST('Report-' || printf('%03000d',1) AS BLOB), 'file', 'documents', 'legacy',
                   X'4142', printf('z%03000d',1), 1);
        """)
        self.request("init")
        for column in ("name", "modified", "extension", "type"):
            direction = "asc" if column == "name" else "desc"
            page = {"sort": {"column": column, "direction": direction}, "limit": 4}
            for quiet in (False, True):
                query = dict(term="report", page=page, hideNoise=quiet)
                expected = self.search("report", "--sort", column, "--direction", direction,
                                       "--limit", 4, *(["--hide-noise"] if quiet else []))
                result, count = self.server([dict(query, includeTotal=True),
                                             dict(query, page={"sort": page["sort"]}, count=True)])
                self.assertEqual(result["rows"], expected)
                self.assertIn(result["total"], (None, 201))
                self.assertEqual(count, {"total": 201})

    def test_ambiguous_request_is_rejected_without_breaking_the_worker(self):
        self.write("test.txt")
        self.scan()
        count = {"term": "t", "count": True, "page": {}}
        malformed = [
            {"root": 1, "count": True, "page": {}},
            dict(count, page={"offset": 1}), dict(count, page={"limit": 1}),
            dict(count, locate={"end": {}}), dict(count, read={"roots": {}}),
            dict(count, scopeParent=1), dict(count, maxSize=-1),
            dict(count, includeTotal=True), {"root": 1, "page": {}, "includeTotal": True},
            {"read": {"roots": {}}, "includeTotal": True},
        ]
        self.assertEqual(self.server([*malformed, count, dict(count, scopeRoot=999),
                                      dict(count, scopeRoot=1, scopeParent=999)]),
                         [{"error": "InvalidArguments"}] * len(malformed)
                         + [{"total": 1}, {"error": "RootNotFound"}, {"error": "FolderNotFound"}])
        for flags in [("--count",), ("--offset", 0), ("--limit", 100)]:
            self.reject("search", "t", "--count", *flags, error="Usage:")
        self.reject("list", 1, "--count", error="Usage:")
