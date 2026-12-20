import json
import os
import subprocess

from fixture import ENGINE, EngineTest, argument, names


class Search(EngineTest):
    def test_scoped_ranked_pages_follow_edits_and_scope_changes_in_one_reader(self):
        for folder in ("primary", "secondary"):
            for i in range(80):
                self.write(f"{folder}/{'match' if i < 40 else 'also-match'}-{i:02}.txt")
        self.scan()
        primary, secondary = [self.request("lookup-folder", self.root / folder)["trail"][-1]["id"]
                              for folder in ("primary", "secondary")]
        with subprocess.Popen([ENGINE, "search-server", self.db], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def read(offset, parent=primary, term="match"):
                query = {"term": term, "scopeRoot": 1, "scopeParent": parent,
                         "page": {"offset": offset, "limit": 7}}
                worker.stdin.write(argument(query).encode() + b"\n")
                worker.stdin.flush()
                return json.loads(worker.stdout.readline())

            for offset in (32, 39, 46, 0, 79, 80):
                self.assertEqual(read(offset), self.search(
                    "match", "--scope-root", 1, "--scope-parent", primary, "--offset", offset, "--limit", 7))
            self.assertEqual(names(read(39))[:2], ["match-39.txt", "also-match-40.txt"])
            self.assertEqual(names(read(39, secondary)[0]["trail"]), ["secondary"])
            self.assertEqual(names(read(39, term="also")), ["also-match-79.txt"])
            old_page = read(39)
            (self.root / "primary/match-00.txt").unlink()
            self.request("reindex", 1)
            self.assertEqual(read(38), old_page)
            self.assertEqual(names(read(39))[0], "also-match-40.txt")

    def restore_v10(self):
        with self.connection() as db:
            db.executescript("""
                DROP TRIGGER folder_size_insert;
                DROP TRIGGER folder_size_delete;
                DROP TRIGGER folder_size_change;
                DROP TRIGGER folder_size_move;
                DROP TABLE folder_deltas;
                DROP TABLE access_retries;
                UPDATE entries SET size=NULL WHERE kind='directory';
                DROP INDEX entries_extension_order;
                PRAGMA user_version=10;
            """)

    def test_existing_readers_follow_the_extension_index_upgrade_and_later_edits(self):
        for i in range(25):
            self.write(f"album-{i}/Photo.JPG", bytes(i + 1))
            self.write(f"album-{i}/also-photo.jpg", bytes(i + 1))
        self.scan()
        self.restore_v10()
        requests = [
            {"term": term, "extension": ".JPG", "minSize": 5, "page": {"offset": offset, "limit": 7}}
            for term in ("", "photo", "ot") for offset in (0, 7, 18, 21, 22, 38, 42, 1000000)
        ]
        reference = self.server(requests)
        self.assertEqual(len(reference[2]), 7)
        self.assertEqual(names(reference[10]), ["Photo.JPG"] * 3 + ["also-photo.jpg"] * 4)
        self.assertEqual(names(reference[11]), ["also-photo.jpg"] * 7)
        with subprocess.Popen([ENGINE, "search-server", self.db], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def read(request):
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                return json.loads(worker.stdout.readline())

            self.assertEqual(read(requests[0]), reference[0])
            with self.connection() as db:
                self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (10,))
            self.request("init")
            self.assertEqual([read(q) for q in requests], reference)
            with self.connection() as db:
                self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (14,))
                self.assertEqual(db.execute("PRAGMA quick_check").fetchone(), ("ok",))
            self.assertEqual(read(requests[0]), reference[0])
            old = self.root / reference[0][0]["trail"][0]["name"] / "also-photo.jpg"
            old.rename(old.with_suffix(".png"))
            self.request("reindex", 1)
            updated = self.search("", "--extension", "jpg", "--min-size", 5, "--limit", 7)
            self.assertNotEqual(updated, reference[0])
            self.assertEqual(read(requests[0]), updated)
            self.assertEqual(names(read(dict(requests[0], extension="png"))), ["also-photo.png"])

    def test_short_filtered_queries_match_full_scan_even_when_only_infixes_qualify(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES (1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,name,kind,category,generation)
            VALUES(1,1,'Left','directory','other',1),(2,2,'Right','directory','other',1);
        """)
        # Give all extension fragments plenty of false positives. Include
        # single characters, overlapping tokens, quotes and mixed UTF-8 widths.
        with self.connection() as db, db:
            db.execute("BEGIN")
            db.executemany("""
                INSERT INTO entries(root_id,parent_id,name,kind,size,modified_ms,extension,category,generation)
                VALUES(?,?,?,'file',?,?,?,'other',1)
            """, [(1 + i % 2, 1 + i % 2, f'part-{i:04d}-{tail}.{ext}'.encode(), i, 1000+i, ext)
                  for ext in ("html", "ht", "h", "htmlx", "xcml", "写真", 'a"b', "tar.gz")
                  for i in range(2200)
                  for tail in ["XX" if i % 3 == 0 else 'é📷あ"_AbcDef']])
        requests = []
        for term, ext in [("_", "HTML"), ("l", "html"), ("t", "ht"), ("xx", "h"), ("h", "h"),
                          ("abcdef", "h"), ("é📷", "写真"), ("あ", "写真"), ('"', 'a"b'), ("ab", "tar.gz")]:
            requests.extend([
                {"term": term, "extension": ext, "page": {"offset": 3, "limit": 4}},
                {"term": term, "extension": ext, "scopeRoot": 2, "minSize": 10, "modifiedBefore": 1550,
                 "page": {"offset": 11, "limit": 7}},
                {"term": term, "extension": ext, "page": {"offset": 600, "limit": 100}},
            ])
        expected = self.server(requests)
        self.assertTrue(all(len(rows) == 4 for rows in expected[::3]))
        self.scan()
        self.assertEqual(self.server(requests), expected)

    def test_filtered_prefix_window_fills_only_complete_ranked_pages(self):
        # Compare with a schema that has neither filename nor trigram indexes.
        # The first window includes other roots, equal names, and rows that
        # the size/extension filters must skip before applying the offset.
        self.legacy("""
            INSERT INTO roots(id,path) VALUES (1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,name,kind,category,generation)
            VALUES(1,1,'Photos','directory','other',1),(2,2,'Shared','directory','other',1);
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<4399)
            INSERT INTO entries(root_id,parent_id,name,kind,size,modified_ms,extension,file_type,category,generation)
            SELECT roots.id, roots.id, CAST(printf('Photo-%04d.%s',i,CASE i%4 WHEN 0 THEN 'txt' ELSE 'JPG' END) AS BLOB),
                   'file',i%50,1000+i,CASE i%4 WHEN 0 THEN 'txt' ELSE 'jpg' END,
                   CASE i%4 WHEN 0 THEN 'text' ELSE 'jpeg' END,CASE i%4 WHEN 0 THEN 'documents' ELSE 'images' END,1
            FROM n CROSS JOIN roots;
            INSERT INTO entries(root_id,parent_id,name,kind,size,modified_ms,extension,file_type,category,generation)
            VALUES(1,1,'first-photo-infix.jpg','file',14,1510,'jpg','jpeg','images',1);
        """)
        requests = []
        for offset, limit in [(0, 101), (0, 512), (1, 512), (52, 18), (411, 101), (900, 301), (6599, 3)]:
            for scope in ({}, {"scopeRoot": 1}, {"scopeRoot": 1, "scopeParent": 1}):
                page = {"offset": offset, "limit": limit}
                requests.append(dict(term="PHoto", extension=".JpG", page=page, **scope))
                requests.append(dict(term="p", extension="txt", page=page, **scope))
                requests.append(dict(term="pho", extension="jpg", minSize=10, maxSize=28,
                                     modifiedFrom=1100, modifiedBefore=2100,
                                     page=dict(page, category="images", file_type="jpeg"), **scope))
        requests.append({"term": "Photo", "extension": "jpg", "modifiedFrom": 5100,
                         "page": {"limit": 101, "offset": 4}})
        expected = self.server(requests)
        self.assertEqual(len(expected[0]), 101)
        self.assertEqual(names(expected[-10])[-1], "first-photo-infix.jpg")
        self.assertEqual(len(expected[-1]), 101)
        self.scan()
        self.assertEqual(self.server(requests), expected)
        self.restore_v10()
        self.assertEqual(self.server(requests), expected)
        self.request("init")
        self.offline(2)
        self.assertEqual(self.server([requests[0], dict(requests[0], page={"limit": 101, "include_offline": True})]),
                         [expected[3], expected[0]])

    def test_filtered_name_pages_finish_prefixes_before_infixes(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41'),(2,X'42');
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<24999)
            INSERT INTO entries(root_id,name,kind,category,size,generation)
            SELECT 1, CAST(printf('Red-%05d.txt',i) AS BLOB), 'file','documents',i,1 FROM n;
            INSERT INTO entries(root_id,name,kind,category,file_type,size,generation) VALUES
                (1,'RED','file','images','jpeg',10,1),
                (1,'red-zz.jpg','file','images','jpeg',20,1),
                (2,'red-zz.jpg','file','images','jpeg',20,1),
                (1,'a-red.jpg','file','images','jpeg',30,1),
                (1,'b-red.jpg','file','images','jpeg',40,1),
                (1,'z-red.jpg','file','other','jpeg',50,1);
        """)
        # Compare with a complete walk. A prefix beyond the probe limit
        # still outranks an infix at the very start of filename order.
        requests = [
            dict(term=term, page=dict(filters, offset=offset, limit=2), minSize=10)
            for filters in (dict(file_type="jpeg"), dict(category="images"),
                            dict(category="images", file_type="jpeg"), dict(file_type="missing"))
            for term in ("R", "rE", "RED", "red-z", "ed.jpg")
            for offset in (0, 1, 2, 4)
        ]
        expected = self.server(requests)
        self.assertEqual(names(expected[0]), ["RED", "red-zz.jpg"])
        self.assertEqual(names(expected[2]), ["red-zz.jpg", "a-red.jpg"])
        self.request("init")
        self.assertEqual(self.server(requests), expected)
        recent = expected[3][-1]["id"]
        ranged = dict(term="ed.jpg", page=dict(file_type="jpeg", limit=2), recentIds=[recent])
        first, next_page, other, total = self.server([
            ranged, dict(ranged, hideNoise=True, page=dict(ranged["page"], offset=1)),
            dict(ranged, page=dict(category="images", limit=2)),
            dict(term="RED", page=dict(file_type="jpeg"), count=True, hideNoise=True),
        ])
        self.assertEqual(names(first), ["z-red.jpg", "a-red.jpg"])
        self.assertEqual(names(next_page), ["a-red.jpg", "b-red.jpg"])
        self.assertEqual(names(other), ["a-red.jpg", "b-red.jpg"])
        self.assertEqual(total, {"total": 6})
        self.offline(2)
        self.assertEqual(names(self.server([requests[2]])[0]), ["a-red.jpg", "b-red.jpg"])

    def test_combined_name_and_extension_probes_verify_the_full_spelling(self):
        self.legacy("INSERT INTO roots(id,path) VALUES (1,X'41');")
        samples = [
            ("alpha-report-007.JPG", "jpg"), ("report-007.jpg", "jpg"), ("REPort-other-007.jpg", "jpg"),
            ("report-007.jpeg", "jpeg"), ("report-007.jpg.bak", "bak"), ("report-007.tar.gz", "tar.gz"),
            ("high-東京編🌸.写真", "写真"), ('quotes-a"b-c"d.x"y', 'x"y'), ("ab%_def.xy", "xy"),
            ("a.aaaa", "aaaa"), ("aaa.aa", "aa"), ("other.X", "x"),
        ]
        # Ensure each extension clears the small-posting shortcut. Give
        # two terms exactly 4,095 and 4,096 candidates before the real
        # substring check. The latter must fall back without losing the hit.
        for ext in sorted({ext for _, ext in samples}):
            samples.extend((f"unused-{i}.{ext}", ext) for i in range(520))
        for suffix, count in (("xxx", 4094), ("yyy", 4095)):
            samples.extend((f"rep-{i}-{suffix}.jpg", "jpg") for i in range(count))
            samples.append((f"last-report-{suffix}.jpg", "jpg"))
        with self.connection() as db, db:
            db.execute("BEGIN")
            db.executemany("""
                INSERT INTO entries(root_id,name,kind,size,extension,category,generation)
                VALUES(1,?,'file',1,?,'other',1)
            """, [(name.encode(), ext) for name, ext in samples])
        requests = [
            {"term": term, "extension": ext, "page": page}
            for term, ext in [("report-007", "jpg"), ("RePoRT-007", "tar.gz"), ("東京編🌸", "写真"),
                              ('a"b-c"d', 'x"y'), ("ab%_def", "xy"), ("aaa", "aa"), ("other", "x"),
                              ("aaa", "aaaa"), ("absent", "jpg"), ("report-xxx", "jpg"), ("report-yyy", "jpg")]
            for page in [{}, {"offset": 1, "limit": 1}, {"sort": {"column": "name"}}]
        ]
        expected = self.server(requests)
        self.assertEqual(names(expected[0]), ["report-007.jpg", "alpha-report-007.JPG"])
        self.assertEqual(names(expected[-6]), ["last-report-xxx.jpg"])
        self.assertEqual(names(expected[-3]), ["last-report-yyy.jpg"])
        self.scan()
        self.assertEqual(self.server(requests), expected)
        self.restore_v10()
        self.assertEqual(self.server(requests), expected)

    def test_long_name_candidates_keep_literal_matches_ranking_and_scope(self):
        # The old schema has no full-text index and supplies a direct-walk
        # reference. Populate enough siblings to engage the scoped planner.
        self.legacy("""
            INSERT INTO roots(id,path) VALUES (1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,generation) VALUES
                (1,1,NULL,'parent','directory','other',1),
                (2,1,1,'inner','directory','other',1),
                (3,1,NULL,'sibling','directory','other',1);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<4200)
            INSERT INTO entries(root_id,parent_id,name,kind,category,generation)
            SELECT 1, 1, CAST(printf('filler-%04d',i) AS BLOB),'file','other',1 FROM n;
        """)
        files = [
            (1, 1, "ABCDEF"), (1, 2, "abcdef-2.txt"), (1, 2, "abcdef-10.txt"),
            (1, 1, "inside-ABCDEF.txt"), (1, 3, "abcdef-outside.txt"), (2, None, "abcdef.txt"),
            (1, 2, "abc-def.txt"), (1, 2, "def-abc.txt"), (1, 2, "abc-abc.txt"),
            (1, 2, 'before-a"bC"D-after'), (1, 2, "before-星雲の写真集-after"),
            (1, 2, "🎵前半📂後半🎵.txt"), (1, 2, "abcdefabcdef"), (1, 2, "aaaaaa"),
            (1, 2, "aaa-aaa"), (1, 2, "xyz%_*"), (1, 2, "xyz---%_*"),
        ]
        with self.connection() as db:
            db.executemany("""
                INSERT INTO entries(id,root_id,parent_id,name,kind,size,modified_ms,extension,file_type,category,generation)
                VALUES (?,?,?,?,'file',?,?,'txt','txt','documents',1)
            """, [(2**32 + i, r, p, name.encode(), i, i + 100) for i, (r, p, name) in enumerate(files)])
        queries = [
            {"term": term, "page": page, **scope}
            for term in ('abcDEF', 'a"bc"d', "星雲の写真集", "前半📂後半🎵", "aaaaaa", "xyz%_*", "not-here")
            for page in ({}, {"limit": 2, "offset": 1},
                         {"limit": 3, "offset": 3}, {"sort": {"column": "name", "direction": "desc"}})
            for scope in ({}, {"scopeRoot": 1}, {"scopeRoot": 1, "scopeParent": 1})
        ]
        queries.append({"term": "ABCDEF", "scopeRoot": 1, "scopeParent": 1,
                        "minSize": 1, "maxSize": 4, "modifiedFrom": 101, "modifiedBefore": 104,
                        "page": {"category": "documents", "sort": {"column": "size"}}})
        expected = self.server(queries)
        self.assertTrue(all(isinstance(rows, list) for rows in expected))
        self.assertEqual(len(expected[0]), 7)
        self.assertEqual(len(expected[-1]), 3)
        self.scan()
        actual = self.server(queries)
        self.assertEqual(len(actual), len(expected))
        for query, want, got in zip(queries, expected, actual):
            with self.subTest(query=query):
                self.assertEqual(got, want)

    def test_long_name_probe_overflow_keeps_late_matches(self):
        # Each pair has a different number of rows containing both trigrams.
        # Only the last row in each group contains them in order and adjacent.
        self.legacy("""
            INSERT INTO roots(id,path) VALUES (1,X'41');
            INSERT INTO entries(id,root_id,name,kind,category,generation)
                VALUES (1,1,'parent','directory','other',1);
        """)
        groups = [("one", 511), ("two", 512), ("six", 650)]
        with self.connection() as db, db:
            db.execute("BEGIN")
            for term, count in groups:
                files = [f"abc-{i}-{term}" for i in range(count - 1)] + [f"last-abc{term}.txt"]
                db.executemany("""
                    INSERT INTO entries(root_id,parent_id,name,kind,category,generation)
                    VALUES (1,1,?,'file','documents',1)
                """, [(name.encode(),) for name in files])
        self.scan()
        for term, _ in groups:
            for flags in ((), ("--scope-root", 1, "--scope-parent", 1)):
                self.assertEqual(names(self.search(f"abc{term}", *flags)), [f"last-abc{term}.txt"])

    def test_scoped_fast_paths_match_the_unindexed_walk_across_pages(self):
        # Plenty of earlier prefixes outside the scope. A page may need
        # a mix of early matches, later prefixes, and infix matches.
        self.legacy("""
            INSERT INTO roots(id,path) VALUES (1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,generation) VALUES
                (1,1,NULL,'a-prefix','directory','other',1),
                (2,1,1,'inner','directory','other',1),
                (3,1,NULL,'sibling','directory','other',1);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<6000)
            INSERT INTO entries(root_id,parent_id,name,kind,size,extension,file_type,category,generation)
            SELECT 1, CASE WHEN i % 10=0 THEN 2 WHEN i<1500 THEN 3 ELSE 1 END,
                CAST(printf('a-%05d.png',i) AS BLOB),'file',i,'png','png','images',1 FROM n;
            INSERT INTO entries(root_id,parent_id,name,kind,size,extension,file_type,category,generation) VALUES
                (1,1,'last-a-part.pdf','file',6,'pdf','pdf','documents',1),
                (1,2,'other-A.pdf','file',8,'pdf','pdf','documents',1),
                (1,3,'other-A.pdf','file',3,'pdf','pdf','documents',1),
                (2,NULL,'other-A.pdf','file',10,'pdf','pdf','documents',1);
        """)
        requests = [
            {"term": term, "scopeRoot": 1, "scopeParent": 1,
             "page": {"limit": limit, "offset": offset, **options}, **filters}
            for term, limit, offset, filters, options in [
                ("a", 9, 3, {}, {}),
                ("a", 120, 25, {}, {}),
                ("a", 900, 0, {}, {}),
                ("a", 200, 4550, {}, {}),
                ("a", 91, 37, {"extension": "png", "minSize": 49}, {"category": "images"}),
                ("other-A", 2, 0, {}, {}),
                ("01", 100, 1, {}, {}),
                ("A", 2, 0, {"extension": "pdf"}, {"sort": {"column": "size"}}),
                ("", 5, 0, {"extension": "pdf"}, {"sort": {"column": "name"}}),
                ("", 20, 0, {"extension": "png"}, {}),
                ("zz-missing", 2, 0, {}, {}),
            ]
        ]
        requests.extend([
            {"term": "", "page": {"category": "documents", "limit": 4}},
            {"term": "", "page": {"category": "images", "limit": 50, "offset": 124}},
            {"term": "", "page": {"category": "images", "file_type": "pdf"}},
            {"term": "", "minSize": 19, "page": {"limit": 40}},
        ])
        expected = self.server(requests)
        self.assertTrue(all(isinstance(rows, list) for rows in expected))
        self.assertEqual(len(expected[1]), 120)
        self.assertEqual(names(expected[5]), ["other-A.pdf"])
        self.scan()  # Migrates the populated database and builds its filename indexes.
        for request, want, actual in zip(requests, expected, self.server(requests)):
            with self.subTest(query=request):
                self.assertEqual(actual, want)

    def test_scoped_probes_continue_after_a_partial_candidate_page(self):
        # A gap between IDs can occur after other drives are indexed.
        self.legacy("""
            INSERT INTO roots(id,path) VALUES (1,X'41');
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,generation) VALUES
                (1,1,NULL,'target','directory','other',1),
                (2,1,1,'inner','directory','other',1),
                (500000,1,NULL,'elsewhere','directory','other',1);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<28000)
            INSERT INTO entries(root_id,parent_id,name,kind,extension,file_type,category,generation)
            SELECT 1, CASE WHEN i % 2=0 THEN 500000 WHEN i % 3=0 THEN 2 ELSE 1 END,
                CAST(printf('item-%05d.png',i) AS BLOB),'file','png','png','images',1 FROM n;
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1200)
            INSERT INTO entries(root_id,parent_id,name,kind,extension,file_type,category,generation)
            SELECT 1, CASE WHEN i % 2=0 THEN 500000 ELSE 2 END,
                CAST(printf('song-%05d.mp3',i) AS BLOB),'file','mp3','mp3','audio',1 FROM n;
        """)
        self.scan()
        scope = ("--scope-root", 1, "--scope-parent", 1)
        for flag, value in [("--extension", "png"), ("--category", "images")]:
            rows = self.search("", *scope, flag, value, "--offset", 200, "--limit", 300)
            self.assertEqual(names(rows), [f"item-{i:05d}.png" for i in range(401, 1001, 2)])
        audio = self.search("", *scope, "--category", "audio", "--offset", 550, "--limit", 100)
        self.assertEqual(names(audio), [f"song-{i:05d}.mp3" for i in range(1101, 1201, 2)])
        deep = self.search("item-", *scope, "--offset", 3000, "--limit", 100)
        self.assertEqual(names(deep), [f"item-{i:05d}.png" for i in range(6001, 6201, 2)])
        # Half of the candidates are outside the target. Cross the original
        # 24,576-name probe boundary, then exhaust the prefix list mid-page.
        for offset in (12500, 13970, 14000):
            page = self.search("item-", *scope, "--offset", offset, "--limit", 100)
            expected = range(2 * offset + 1, min(2 * offset + 201, 28001), 2)
            self.assertEqual(names(page), [f"item-{i:05d}.png" for i in expected])
            for item, number in zip(page, expected):
                trail = ["target", "inner"] if number % 3 == 0 else ["target"]
                self.assertEqual(names(item["trail"]), trail)
        images = self.search("", "--category", "images", "--offset", 500, "--limit", 200)
        self.assertEqual(names(images), [f"item-{i:05d}.png" for i in range(501, 701)])

    def overlapping(self):
        self.write("Top/Needle sibling/needle-outside.psd", "")
        folder = self.root / "Top/Needle"
        for name, size in [
            ("needle", 1),
            ("Needle-10.PSD", 3),
            ("needle-2.psd", 8),
            ("a-needle.psd.bak", 6),
            ("Children/needle-1.psd", 4),
            ("Children/b-needle.Psd", 5),
            ("Children/東京%.psd", 2),
        ]:
            self.write(folder / name, b"x" * size)
        self.scan()
        self.trail = self.request("lookup-folder", folder / "Children")["trail"]
        self.inner = self.scan(folder)
        self.parent = self.trail[1]["id"]
        self.scope = ("--scope-root", 1, "--scope-parent", self.parent)

    def scoped(self, term, *flags):
        return self.search(term, *self.scope, *flags)

    def test_scoped_ranking_trails_filters_and_pages(self):
        self.overlapping()
        all_hits = self.search("NEEDLE")
        for root in (1, self.inner):
            self.assertEqual(
                self.search("NEEDLE", "--scope-root", root), [r for r in all_hits if r["rootId"] == root]
            )
        hits = self.scoped("NEEDLE")
        self.assertEqual(
            names(hits),
            ["needle", "needle-1.psd", "Needle-10.PSD", "needle-2.psd", "a-needle.psd.bak", "b-needle.Psd"],
        )
        self.assertEqual(
            hits,
            [r for r in all_hits if r["rootId"] == 1 and any(f["id"] == self.parent for f in r["trail"])],
        )
        self.assertEqual(hits[1]["trail"], self.trail)
        self.assertEqual(self.scoped("ne", "--offset", 3, "--limit", 2), hits[3:5])
        self.assertEqual(names(self.scoped("東京%")), ["東京%.psd"])
        self.assertEqual(names(self.scoped("child")), ["Children"])
        images = ("--category", "images", "--extension", ".PsD", "--type", "psd")
        self.assertEqual(
            names(self.scoped("", *images)),
            ["b-needle.Psd", "needle-1.psd", "Needle-10.PSD", "needle-2.psd", "東京%.psd"],
        )
        self.assertEqual(
            names(self.scoped("needle", *images, "--sort", "name", "--offset", 2, "--limit", 2)),
            ["needle-2.psd", "Needle-10.PSD"],
        )
        self.assertEqual(
            names(self.search("needle", "--scope-root", 1, "--sort", "name")),
            [
                "a-needle.psd.bak",
                "b-needle.Psd",
                "Needle",
                "needle",
                "Needle sibling",
                "needle-1.psd",
                "needle-2.psd",
                "Needle-10.PSD",
                "needle-outside.psd",
            ],
        )
        self.assertEqual(
            names(
                self.scoped(
                    "needle", *images, "--sort", "size", "--direction", "desc", "--limit", 2, "--offset", 1
                )
            ),
            ["b-needle.Psd", "needle-1.psd"],
        )
        self.assertEqual(self.scoped("", "--extension", "psd", "--category", "code"), [])
        self.assertEqual(
            names(self.search("ne", "--scope-root", 1, "--extension", "psd", "--offset", 3, "--limit", 2)),
            ["needle-outside.psd", "b-needle.Psd"],
        )

    def test_extensions_are_exact_and_independent_of_type(self):
        (self.root / "folder.jpg").mkdir()
        for name in (
            "a.jpeg",
            "b.jpe",
            "c.JPG",
            "item-10.jpg",
            "item-2.Jpg",
            "c.jpg.tmp",
            ".jpg",
            "code.c",
            "a.tar.GZ",
            "b.gz",
            "x.Weird",
        ):
            self.write(name, name)
        self.scan()

        def extension(value, *args):
            return names(self.search("", "--extension", value, *args))

        self.assertEqual(
            names(self.listing("--type", "jpeg", "--extension", ".JPG")),
            ["c.JPG", "item-2.Jpg", "item-10.jpg"],
        )
        self.assertEqual(
            names(self.listing("--extension", "jpg", "--limit", 1, "--offset", 1)), ["item-2.Jpg"]
        )
        self.assertEqual(
            names(self.listing("--extension", "jpg", "--sort", "size", "--direction", "desc", "--limit", 1)),
            ["item-10.jpg"],
        )
        self.assertEqual(extension("JpG"), ["c.JPG", "item-10.jpg", "item-2.Jpg"])
        self.assertEqual(
            extension("JPG", "--sort", "name", "--direction", "desc", "--limit", 1, "--offset", 1),
            ["item-2.Jpg"],
        )
        self.assertEqual(extension("jpeg", "--type", "jpeg"), ["a.jpeg"])
        self.assertEqual(extension("jpg", "--type", "png"), [])
        for ext, filename in [("C", "code.c"), ("tar.gz", "a.tar.GZ"), ("gz", "b.gz"), ("weird", "x.Weird")]:
            self.assertEqual(extension(ext), [filename])
        file = self.search("c.jpg", "--extension", "jpg")[0]
        self.request("rename", 1, file["id"], "c.JPEG")
        self.assertEqual(extension("jpeg"), ["a.jpeg", "c.JPEG"])
        self.assertEqual(self.search("c.jpg", "--extension", "jpg"), [])

    def test_dense_matches_elsewhere_do_not_affect_pages_before_or_after_migration(self):
        self.legacy("""
            INSERT INTO roots(id, path) VALUES (1, X'41'), (2, X'42');
            INSERT INTO entries(id, root_id, parent_id, name, kind, extension, category, generation) VALUES
                (1, 1, NULL, 'Target', 'directory', NULL, 'other', 1), (2, 1, 1, 'needle-z.TXT', 'file', 'txt', 'documents', 1),
                (3, 1, 1, 'x-needle.txt', 'file', 'txt', 'documents', 1), (4, 1, NULL, 'needle-y.psd', 'file', 'psd', 'images', 1);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 30000)
            INSERT INTO entries(root_id, name, kind, extension, category, generation)
            SELECT CASE WHEN i <= 5000 THEN 1 ELSE 2 END,
                CAST(printf(CASE WHEN i <= 5000 THEN 'z%05d.txt' ELSE 'needle-%05d.txt' END, i) AS BLOB),
                'file', 'txt', 'documents', 1 FROM n;
        """)

        def ids(term, *args):
            return [r["id"] for r in self.search(term, "--scope-root", 1, *args)]

        for migrate in (False, True):
            if migrate:
                self.scan()
            self.assertEqual(ids("needle", "--limit", 2, "--offset", 1), [2, 3])
            self.assertEqual(ids("needle", "--extension", "txt"), [2, 3])
            self.assertEqual(ids("ne", "--extension", "psd"), [4])
            self.assertEqual(ids("", "--extension", "txt", "--limit", 1, "--offset", 1), [3])
            self.assertEqual(ids("needle", "--scope-parent", 1, "--limit", 1, "--offset", 1), [3])

    def test_offline_policy_and_worker_recovery(self):
        self.overlapping()
        file = self.listing("--parent", self.parent, "--extension", "psd")[0]
        hits = self.scoped("", "--extension", "psd")
        self.offline()
        self.assertEqual(self.scoped("", "--extension", "psd"), [])
        self.assertEqual(self.scoped("", "--include-offline", "--extension", "psd"), hits)
        inner = self.search("", "--scope-root", self.inner, "--extension", "psd")
        self.assertEqual(self.search("", "--extension", "psd"), inner)
        self.reject("search", "", "--scope-parent", self.parent)
        self.reject("search", "", "--scope-root", 0)
        self.reject("list", 1, "--scope-root", self.inner)
        self.reject("list", 1, "--extension", ".")
        query = {"term": "", "scopeRoot": 1, "scopeParent": self.parent, "extension": "psd", "page": {}}
        listing = {"root": 1, "parent": self.parent, "extension": ".PSD", "page": {"limit": 1}}
        batch = self.server(
            [
                dict(query, scopeRoot=None),
                dict(query, scopeRoot=-1),
                dict(query, scopeParent=0),
                dict(listing, scopeRoot=1),
                dict(query, parent=self.parent),
                dict(query, extension=""),
                dict(query, scopeRoot=99999),
                dict(query, scopeRoot=self.inner),
                dict(query, scopeParent=file["id"]),
                dict(query, scopeParent=99999),
                query,
                listing,
                dict(query, page={"include_offline": True, "limit": 2, "offset": 1}),
                {"term": "", "scopeRoot": self.inner, "extension": "psd", "page": {}},
            ]
        )
        self.assertEqual(
            batch,
            [
                *[{"error": "InvalidArguments"}] * 6,
                {"error": "RootNotFound"},
                *[{"error": "FolderNotFound"}] * 3,
                [],
                [file],
                hits[1:3],
                inner,
            ],
        )

    def test_short_name_ranking_pagination_filters_and_updates(self):
        expected = ["zq", "Zq-first.txt", "a-zq.txt", "b-zq.js"]
        for name in [*expected, "a-檔案.txt", "b-檔.txt"]:
            self.write(name)
        self.scan()
        self.assertEqual(names(self.search("ZQ")), expected)
        for offset, limit in [(0, 3), (1, 2), (2, 2)]:
            self.assertEqual(
                names(self.search("zq", "--limit", limit, "--offset", offset)),
                expected[offset : offset + limit],
            )
        self.assertEqual(names(self.search("zq", "--category", "code")), ["b-zq.js"])
        self.assertEqual(names(self.search("檔")), ["a-檔案.txt", "b-檔.txt"])
        self.assertEqual(names(self.search("檔案")), ["a-檔案.txt"])
        self.assertEqual(self.search("qz"), [])
        page, invalid, unicode = self.server(
            [
                {"term": "zq", "page": {"limit": 2, "offset": 2}},
                {"term": "zq", "page": {"limit": 0}},
                {"term": "檔案", "page": {}},
            ]
        )
        self.assertEqual(names(page), expected[2:])
        self.assertEqual(invalid, {"error": "InvalidArguments"})
        self.assertEqual(names(unicode), ["a-檔案.txt"])
        self.request("rename", 1, self.search("b-zq.js")[0]["id"], "b-qz.js")
        self.assertEqual(names(self.search("qz")), ["b-qz.js"])
        (self.root / "a-zq.txt").unlink()
        self.request("reindex", 1)
        self.assertEqual(names(self.search("zq")), expected[:2])

    def test_natural_digit_runs_are_compared_before_paging(self):
        folders = ["Folder-2", "folder-02", "Folder-10"]
        files = [
            "0.txt",
            "00.txt",
            "a2-2.txt",
            "A02-3.txt",
            "a2-10.txt",
            "Huge-" + "9" * 60 + ".txt",
            "Huge-1" + "0" * 60 + ".txt",
            "Sample-2.txt",
            "sample-02.txt",
            "Sample-10.txt",
            "東京2.txt",
            "東京10.txt",
        ]
        for name in reversed(folders):
            (self.root / name).mkdir()
        for name in reversed(files):
            self.write(name, "")
        self.scan()
        self.assertEqual(names(self.listing()), folders + files)
        for direction in ("asc", "desc"):
            expected = folders + files if direction == "asc" else folders[::-1] + files[::-1]
            options = ("--sort", "name", "--direction", direction)
            pages = []
            for offset in range(0, len(expected), 4):
                pages.extend(names(self.listing(*options, "--limit", 4, "--offset", offset)))
            self.assertEqual(pages, expected)
            self.assertEqual(
                names(self.listing(*options, "--category", "documents")), expected[len(folders) :]
            )
            self.assertEqual(
                names(self.search("", *options, "--category", "documents")), expected[len(folders) :]
            )
        lexical = ["sample-02.txt", "Sample-10.txt", "Sample-2.txt"]
        self.assertEqual(names(self.search("sample-")), lexical)
        self.assertEqual(
            names(self.search("sample-", "--sort", "name", "--direction", "desc")),
            ["Sample-10.txt", "sample-02.txt", "Sample-2.txt"],
        )
        self.assertEqual(names(self.search("sample-", "--sort", "size")), lexical)
        self.assertEqual(
            [n for n in names(self.listing("--sort", "size")) if n.lower().startswith("sample-")], lexical
        )

    def test_equal_names_keep_id_order_across_roots_and_directions(self):
        self.overlapping()
        self.offline()
        expected = ["b-needle.Psd", "needle-1.psd", "needle-2.psd", "Needle-10.PSD"]
        options = ("ne", "--category", "images", "--sort", "name")
        self.assertEqual(names(self.search(*options)), expected)
        requests = []
        pages = []
        for direction in ("asc", "desc"):
            rows = self.search(*options, "--include-offline", "--direction", direction)
            ordered = [*expected, "needle-outside.psd"]
            if direction == "desc":
                ordered.reverse()
            pairs = [
                (name, root)
                for name in ordered
                for root in ([1] if name == "needle-outside.psd" else [1, self.inner])
            ]
            self.assertEqual([(r["name"], r["rootId"]) for r in rows], pairs)
            for offset in range(0, len(rows), 3):
                page = {
                    "sort": {"column": "name", "direction": direction},
                    "category": "images",
                    "include_offline": True,
                    "limit": 3,
                    "offset": offset,
                }
                requests.append({"term": "ne", "page": page})
                pages.append(rows[offset : offset + 3])
        self.assertEqual(self.server(requests), pages)

    def test_column_sort_applies_to_the_entire_result(self):
        self.write("A-large/nested/payload", "large payload")
        self.write("Z-small/payload", "x")
        for name, content, stamp in [
            ("needle.txt", "x", 1600000000),
            ("a-needle.css", "yyyy", 1700000000),
            ("z-needle.js", "zzz", 1650000000),
        ]:
            os.utime(self.write(name, content), (stamp, stamp))
        self.scan()
        ascending = self.listing("--sort", "size")
        self.assertEqual(
            names(ascending), ["Z-small", "A-large", "needle.txt", "z-needle.js", "a-needle.css"]
        )
        self.assertEqual([r["size"] for r in ascending[:2]], [1, 13])
        by_size = ("--sort", "size", "--direction", "desc", "--limit", 2)
        expected = ["a-needle.css", "z-needle.js", "needle.txt"]
        self.assertEqual(names(self.listing(*by_size, "--offset", 2)), expected[:2])
        self.assertEqual(names(self.listing("--sort", "modified", "--direction", "desc"))[2:], expected)
        self.assertEqual(names(self.listing("--sort", "type"))[2:], expected)
        self.assertEqual(self.search("needle")[0]["name"], "needle.txt")
        self.assertEqual(names(self.search("needle", *by_size)), expected[:2])
        self.assertEqual(names(self.search("needle", *by_size, "--offset", 2)), expected[2:])
        descending = names(self.search("n", "--sort", "name", "--direction", "desc"))
        self.assertEqual(
            [n for n in descending if "needle" in n], ["z-needle.js", "needle.txt", "a-needle.css"]
        )
        self.assertEqual(names(self.search("", "--category", "code", "--sort", "extension")), expected[:2])
