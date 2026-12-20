"""Contract tests for the filename matcher, independent of the GUI."""
import unicodedata
from fixture import EngineTest, names


class Matching(EngineTest):
    def test_scrolling_verifies_history_and_matching_settings_before_reusing_ids(self):
        for path in (".git/A budget final", "left/B budget final", "right/C budget final",
                     "right/D budegt final"):
            self.write(path)
        self.scan()
        a, b, c = self.search("budget final")
        query = dict(term="budget final", page={"limit": 1})
        recent = [c["id"], b["id"]]
        folders = [b["parentId"], c["parentId"]]
        requests = [
            query, dict(query, hideNoise=True), dict(query, recentIds=recent),
            dict(query, recentIds=recent[::-1]), dict(query, frequentIds=folders),
            dict(query, frequentIds=folders[::-1]), dict(query, page={"offset": 3, "limit": 1}),
            dict(query, page={"offset": 3, "limit": 1}, fuzzy=True),
            dict(query, page={"limit": 4}, fuzzy=True, hideNoise=True), query,
        ]
        typo, = self.search("budegt final")
        self.assertEqual(self.server(requests),
                         [[a], [b], [c], [b], [b], [c], [], [typo], [b, c, typo], [a]])

    def test_sorted_search_windows_match_sql_across_ties_and_missing_values(self):
        self.legacy("INSERT INTO roots(id,path) VALUES(1,X'41'),(2,X'42');")
        # Mix exact duplicates across roots with canonically equivalent
        # names and digit runs. Only a name sort compares digits naturally.
        with self.connection() as db:
            for i in reversed(range(40)):
                for prefix in ("Å", "A\u030a", "å", "Z", "東" * 180):
                    name = f"sample-{prefix}-{i}".encode()
                    for root in (1, 2):
                        db.execute(
                            "INSERT INTO entries(root_id,name,kind,category,size,modified_ms,generation) "
                            "VALUES(?,?,'file','other',?,?,1)",
                            (root, name, i % 4 if i % 7 else None, i % 5 - 2 if i % 3 else None))
        self.request("init")
        for column in ("name", "size", "modified"):
            for direction in ("asc", "desc"):
                with self.subTest(column=column, direction=direction):
                    expected = self.search("sample", "--sort", column, "--direction", direction,
                                           "--limit", 1000)
                    self.assertEqual(len(expected), 400)
                    sort = dict(column=column, direction=direction)
                    offsets = (0, 7, 77, 84, 191, 266, 337, 395, 400, 0)
                    requests = [dict(term="sample", page=dict(sort=sort, limit=7, offset=i))
                                for i in offsets]
                    self.assertEqual(self.server(requests), [expected[i:i + 7] for i in offsets])

    def test_trigram_collisions_still_check_the_original_folded_name(self):
        self.legacy("INSERT INTO roots(id,path) VALUES(1,X'41');")
        values = ["ab" + ch + "z" for ch in ("\ufffd", "\ufffe", "\uffff")]
        with self.connection() as db:
            db.executemany(
                "INSERT INTO entries(root_id,name,kind,category,generation) "
                "VALUES(1,?,'file','other',1)", [(n.encode(),) for n in values])
        self.request("init")
        for value in values:
            for quiet in (False, True):
                query = dict(term=value[:3], hideNoise=quiet, page={"sort": {"column": "name"}})
                rows, count = self.server([query, dict(query, count=True)])
                self.assertEqual(names(rows), [value])
                self.assertEqual(count, {"total": 1})

    def test_expanding_and_long_unicode_names_keep_the_same_query_and_index_keys(self):
        # The query owns its folded key. Indexing and ranking use a scratch
        # buffer, including when normalization expands a combining character.
        values = ["a" + "\u0344" * 63, "b" + "\u0344" * 126, "c" + "東" * 180, "d" + "É" * 300]
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41');
            INSERT INTO entries(id,root_id,name,kind,category,generation)
                VALUES(1,1,X'466F6C646572','directory','other',1);
        """)
        with self.connection() as db:
            db.executemany(
                "INSERT INTO entries(root_id,parent_id,name,kind,category,generation) "
                "VALUES(1,1,?,'file','other',1)", [(n.encode(),) for n in values])
        self.request("init")
        for name in values:
            query = dict(term=name, page={"limit": 1})
            for rows in self.server([query, dict(query, scopeRoot=1, scopeParent=1), dict(query, fuzzy=True)]):
                self.assertEqual(names(rows), [name])

    def test_unicode_case_and_canonical_forms_keep_the_original_name(self):
        for name in ("Årsrapport.pdf", "CAFE\u0301.txt", "資料/ΑΘΉΝΑ.txt", "nord/Å.txt"):
            self.write(name)
        self.scan()
        for term, expected in (("årsrapport", "Årsrapport.pdf"), ("A\u030ars", "Årsrapport.pdf"),
                               ("café", "CAFÉ.txt"), ("É", "CAFÉ.txt"), ("αθήνα", "ΑΘΉΝΑ.txt"),
                               ("å.", "Å.txt")):
            with self.subTest(term=term):
                rows = self.search(term)
                self.assertEqual([unicodedata.normalize("NFC", n) for n in names(rows)], [expected])
                self.assertEqual(self.search(term, "--count"), {"total": 1})
        original = self.search("café")[0]["name"]
        self.assertIn(original, [p.name for p in self.root.iterdir()])
        (self.root / original).rename(self.root / "RÉSUMÉ.txt")
        self.request("reindex", 1)
        self.assertEqual(self.search("café"), [])
        self.assertEqual(len(self.search("résumé")), 1)

    def test_words_may_be_separated_or_reordered_with_phrase_first(self):
        for name in ("Budget 2026 final.pdf", "Budget final.pdf", "Final-BUDGET.pdf",
                     "Budget.xls", "final.pdf", "Budget and final.txt", "prefix Budget final.pdf"):
            self.write(name)
        self.scan()
        expected = ["Budget final.pdf", "prefix Budget final.pdf",
                    "Budget 2026 final.pdf", "Final-BUDGET.pdf"]
        self.assertEqual(names(self.search("budget final", "--extension", "pdf")), expected)
        self.assertEqual(names(self.search('"budget final"')), expected[:2])
        self.assertEqual(set(names(self.search("final   budget", "--extension", ".PDF"))), set(expected))
        self.assertEqual(self.search("budget final", "--count"), {"total": 5})

    def test_typo_tolerance_is_explicit_and_never_outranks_literal_results(self):
        for name in ("budget.txt", "sub/My budget.xlsx", "bduget.txt", "budgget.txt",
                     "bug et.txt", "bodget.txt", "bujet.txt", "budet.txt", "bqdgxt.txt", "get.txt"):
            self.write(name)
        self.scan()
        exact = names(self.search("budget"))
        self.assertEqual(exact, ["budget.txt", "My budget.xlsx"])
        result = names(self.search("budget", "--fuzzy"))
        self.assertEqual(result[:2], exact)
        self.assertEqual(set(result[2:]), {"bduget.txt", "budgget.txt", "bodget.txt", "budet.txt"})
        self.assertEqual(names(self.search("bqd", "--fuzzy")), ["bqdgxt.txt"])
        self.assertEqual(names(self.search('"budget"', "--fuzzy")), exact)

    def test_literal_word_shortcuts_agree_with_the_full_matcher(self):
        self.legacy("INSERT INTO roots(id,path) VALUES(1,X'41');")
        words = ("Report", "report final", "final report", "Reprot", 'a"b', '"a"b"',
                 "Été", "E\u0301te\u0301.txt", "Éta", "Étés", "a b", "a and b")
        with self.connection() as db:
            db.executemany(
                "INSERT INTO entries(root_id,name,kind,category,generation) "
                "VALUES(1,?,'file','documents',1)", [(n.encode(),) for n in words])
        requests = []
        for term in ('"report"', "REP", "E\u0301té", '"été"', "étés", '"a"b"', '"a b"', '"a" "b"'):
            query = dict(term=term, fuzzy=True, page={})
            requests.extend([query, dict(query, count=True), dict(query, recentIds=[3, 2]),
                             dict(query, page=dict(limit=1, offset=1), hideNoise=True),
                             dict(query, page=dict(sort=dict(column="name", direction="desc")))])
        # A legacy reader runs the matcher on every name. Compare pages,
        # priority ordering and counts after the filename indexes are built.
        expected = self.server(requests)
        self.assertEqual(names(expected[0]), ["Report", "report final", "final report"])
        self.request("init")
        self.assertEqual(self.server(requests), expected)

    def test_quoted_phrases_can_be_combined_with_other_words(self):
        for name in ("Client budget final.pdf", "Budget 2026 final client.pdf",
                     "Budget final for Client.pdf", "Client bugdet final.pdf", "Shared budget final.pdf"):
            self.write(name)
        self.scan()
        expected = ["Client budget final.pdf", "Budget final for Client.pdf"]
        self.assertEqual(names(self.search('client "budget final"')), expected)
        self.assertEqual(names(self.search('"budget final" "client"')), expected[::-1])
        self.assertEqual(names(self.search('clinet "budget final"', "--fuzzy")), expected[::-1])
        self.assertEqual(self.search('clinet "budget final"', "--fuzzy", "--count"), {"total": 2})

    def test_fuzzy_candidates_cover_every_edit_including_middle_transpositions(self):
        words = ["file", "hello", "budget", "outside", "longerword", "résumer"]
        for word in words:
            variants = {word[:i] + s + word[i+1:] for i in range(len(word)) for s in ("~", "")}
            variants |= {word[:i] + "~" + word[i:] for i in range(len(word))}
            variants |= {word[:i] + word[i+1] + word[i] + word[i+2:] for i in range(len(word)-1)}
            for i, variant in enumerate(sorted(variants)):
                self.write(f"{word}/{i}_{variant}.stage")
        self.scan()
        for parent in self.listing():
            word = parent["name"]
            with self.subTest(word=word):
                found = self.search(word, "--fuzzy", "--scope-root", 1, "--scope-parent", parent["id"])
                self.assertEqual(set(names(found)), set(names(self.listing("--parent", parent["id"]))))

    def test_fuzzy_prefixes_and_swaps_at_the_word_mask_boundary(self):
        self.legacy("")
        words = ["aaaa", "abba", *[("abcde" * 7)[:n] for n in (31, 32, 33)]]
        cases = []
        with self.connection() as db:
            for root, word in enumerate(words, 1):
                db.execute("INSERT INTO roots(id,path) VALUES(?,?)", (root, str(root).encode()))
                hits = {word, word[1:], word[:-1], word[1::-1] + word[2:], word[:-2] + word[-2:][::-1],
                        word[:2] + "X" + word[2:], word[:2] + "東" + word[3:], "dir-" + word + ".dat"}
                misses = {word[1:-1], word[:1] + "__" + word[3:]}
                db.executemany("INSERT INTO entries(root_id,name,kind,category,generation) "
                               "VALUES(?,?,'file','other',1)",
                               [(root, name.encode()) for name in sorted(hits | misses)])
                cases.append((dict(term=word, fuzzy=True, scopeRoot=root, page={}), hits))
        # The legacy reader checks every name. The indexed one can narrow
        # candidates but must still reject names that need a second edit.
        for indexed in (False, True):
            if indexed:
                self.request("init")
            for (query, expected), rows in zip(cases, self.server([q for q, _ in cases]), strict=True):
                with self.subTest(indexed=indexed, query=query):
                    self.assertEqual(set(names(rows)), expected)

    def test_worker_count_paging_scope_explicit_sort_and_offline(self):
        for i in range(12):
            self.write(f"plans/{i}/Budget {i} final.pdf", bytes(i + 1))
        self.write("else/Budget final.pdf", bytes(6))
        self.write("plans/extra/Budget 1 final.txt", bytes(6))
        self.scan()
        parent = next(e["id"] for e in self.listing() if e["name"] == "plans")
        query = dict(term="bugdet final", fuzzy=True, scopeRoot=1, scopeParent=parent,
                     minSize=5, extension="pdf", page={"sort": {"column": "size", "direction": "desc"}})
        pages = [dict(query, page=dict(query["page"], offset=i, limit=3)) for i in (0, 3, 6, 9)]
        count, *groups = self.server([dict(query, count=True), *pages])
        self.assertEqual(count, {"total": 8})
        rows = [r for page in groups for r in page]
        self.assertEqual([row["size"] for row in rows], list(range(12, 4, -1)))
        self.assertTrue(all(row["trail"][0]["id"] == parent for row in rows))
        self.offline(1)
        self.assertEqual(self.server([query]), [[]])
        self.assertEqual(self.server([dict(query, page=dict(query["page"], include_offline=True))]), [rows])

    def test_priority_respects_match_quality_totals_manual_order_and_page_boundaries(self):
        for i in range(250):
            self.write(f"dir-{i:03d}/report-{i:03d}.txt")
        self.write("report")
        self.write("My report")
        self.scan()
        regular = self.search("report", "--limit", 300)
        ids = {row["name"]: row["id"] for row in regular}
        folder = regular[249]["trail"][-1]["id"]
        request = dict(term="report", recentIds=[ids["My report"], ids["report-240.txt"]],
                       frequentIds=[folder], page={})
        options = [dict(request, page={"limit": 16, "offset": i}) for i in range(0, 256, 16)]
        count, *groups = self.server([dict(request, count=True), *options])
        self.assertEqual(count, {"total": len(regular)})
        rows = [r for g in groups for r in g]
        self.assertEqual(names(rows[:4]), ["report", "report-240.txt", "report-248.txt", "report-000.txt"])
        self.assertEqual(rows[-1]["name"], "My report")
        self.assertEqual(sorted(names(rows)), sorted(names(regular)))
        sorted_query = dict(request, page={"sort": {"column": "name"}})
        self.assertEqual(self.server([sorted_query])[0], self.search("report", "--sort", "name"))
        self.assertEqual(self.server([dict(request, term="dir-")])[0][0]["id"], folder)
        self.assertEqual(self.server([dict(request, term="report", recentIds=[], frequentIds=[])])[0], regular[:100])

    def test_noise_exclusions_follow_directory_renames_without_hiding_similarly_named_files(self):
        for folder in ("node_modules", ".git", ".cache", "__pycache__", "DerivedData", "Caches", ".venv"):
            self.write(f"Project/{folder}/nested/report.pdf")
        self.write("Project/other/report.pdf")
        self.write("Project/node_modules-old/report.pdf")
        self.write("Project/other/.cache")
        self.scan()
        quiet = dict(term="report", hideNoise=True, page={})
        rows, count, normal, direct, folder = self.server([
            quiet, dict(quiet, count=True), dict(quiet, hideNoise=False),
            dict(quiet, term=".cache"), dict(quiet, term="node_modules"),
        ])
        self.assertEqual(count, {"total": 2})
        self.assertEqual({r["trail"][-1]["name"] for r in rows}, {"other", "node_modules-old"})
        self.assertEqual(len(normal), 9)
        self.assertEqual([r["kind"] for r in direct], ["file"])
        self.assertEqual(names(folder), ["node_modules-old"])
        self.assertEqual(names(self.search("", "--hide-noise", "--extension", "pdf")), ["report.pdf"] * 2)
        (self.root / "Project/node_modules").rename(self.root / "Project/published")
        self.request("reindex", 1)
        self.assertEqual(self.server([dict(quiet, count=True)]), [{"total": 3}])

    def test_filter_only_pages_respect_visibility_and_fall_back_for_late_hits(self):
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,generation)
                VALUES(1,1,NULL,X'416C6C','directory','other',1),
                      (2,1,1,X'2E676974','directory','other',1);
            WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<9000)
            INSERT INTO entries(root_id,parent_id,name,kind,size,modified_ms,extension,file_type,category,generation)
                SELECT 1,CASE WHEN i%3=0 THEN 2 ELSE 1 END,
                       CAST(printf('photo-%04d.jpg',i) AS BLOB),'file',i,i,'jpg','jpeg','images',1 FROM n;
            INSERT INTO entries(root_id,name,kind,size,modified_ms,extension,file_type,category,generation)
                VALUES(2,X'412E6A7067','file',1,1,'jpg','jpeg','images',1);
        """)
        self.request("init")
        with self.connection() as db:
            db.execute("UPDATE roots SET online=0 WHERE id=2")
        for quiet in (True, False):
            for bounds, offset in [({"minSize": 5}, 18), ({"modifiedFrom": 8990}, 3), ({"minSize": 8999}, 0)]:
                page = dict(limit=7, offset=offset, category="images", file_type="jpeg")
                request = dict(term="", hideNoise=quiet, page=page, **bounds)
                rows, scoped, total = self.server([
                    request, dict(request, scopeRoot=1, scopeParent=1),
                    dict(request, count=True, page=dict(category="images", file_type="jpeg")),
                ])
                start = next(iter(bounds.values()))
                visible = [i for i in range(start, 9001) if not quiet or i % 3]
                self.assertEqual(names(rows), [f"photo-{i:04}.jpg" for i in visible[offset:offset+7]])
                self.assertEqual(rows, scoped)
                self.assertEqual(total, {"total": len(visible)})
        page = dict(limit=3, category="images", include_offline=True)
        first, = self.server([dict(term="", hideNoise=True, page=page)])
        self.assertEqual(names(first), ["A.jpg", "photo-0001.jpg", "photo-0002.jpg"])

    def test_large_frequent_folders_get_independent_filtered_windows(self):
        # A scoped search uses the general matcher. Compare it to the fast
        # global page with two large folders, a small one and a recent file.
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41');
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,generation)
                VALUES(1,1,NULL,X'416C6C','directory','other',1),
                      (2,1,1,X'41','directory','other',1),
                      (3,1,1,X'5A','directory','other',1),
                      (4,1,1,X'42','directory','other',1);
            WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<4200)
            INSERT INTO entries(root_id,parent_id,name,kind,size,category,generation)
                SELECT 1,id,cast(printf('Report-%s-%04d.txt',name,i) AS BLOB),'file',
                       i,'documents',1 FROM entries CROSS JOIN n WHERE id IN (2,3,4)
                       AND (id<>4 OR i<=5);
        """)
        self.request("init")
        with self.connection() as db:
            recent, = db.execute("SELECT id FROM entries WHERE parent_id=2 AND size=4199").fetchone()
        request = dict(term="report", recentIds=[recent], frequentIds=[4, 3, 2],
                       minSize=3, hideNoise=True, page={"limit": 7})
        pages = [dict(request, page={"offset": offset, "limit": 7})
                 for offset in (0, 7, 14, 200)]
        for page in pages:
            fast, reference = self.server([page, dict(page, scopeRoot=1, scopeParent=1)])
            self.assertEqual(fast, reference)
            self.assertEqual(len(fast), 7)
        first, = self.server([request])
        self.assertEqual([row["trail"][-1]["id"] for row in first], [2, 4, 4, 4, 3, 3, 3])

    def test_infix_windows_preserve_prefixes_promotions_and_late_matches(self):
        # Compare with an unindexed scan. Some terms fill a page early,
        # others need matches beyond a long stretch of unrelated names.
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41');
            INSERT INTO entries(id,root_id,name,kind,category,generation) VALUES
                (1,1,'Left','directory','other',1),(2,1,'Right','directory','other',1);
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<34999)
            INSERT INTO entries(root_id,parent_id,name,kind,category,generation)
            SELECT 1, CASE WHEN i%200=0 THEN 2 ELSE 1 END,
                   CAST(printf(CASE WHEN i<8 THEN 'Qz-%d'
                                    WHEN i<36 THEN 'A-QZ-%d'
                                    WHEN i<1600 THEN 'B-sample-%d'
                                    ELSE 'Z-qz-%d' END, i) AS BLOB),
                   'file','other',1 FROM n;
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<39999)
            INSERT INTO entries(root_id,parent_id,name,kind,category,generation)
            SELECT 1,1,CAST(printf(CASE WHEN i IN (6597,31173) THEN 'C-%05d-Qz'
                                       WHEN i<34400 THEN 'C-%05d'
                                       ELSE 'Z-Eé-%05d' END, i) AS BLOB),'file','other',1 FROM n;
            INSERT INTO entries(root_id,parent_id,name,kind,category,generation) VALUES
                (1,1,CAST('Eé' AS BLOB),'file','other',1),
                (1,1,CAST('Eé-Eé' AS BLOB),'file','other',1),
                (1,1,CAST('A-Eé' AS BLOB),'file','other',1),
                (1,2,CAST('A-Eé' AS BLOB),'file','other',1);
        """)
        requests = [
            dict(term=term, page={"limit": limit}, **preferences)
            for term in ("Qz", "sample", "-qz-2", "z-qz", "qz-259", "missing", "-qz-", "EE\u0301")
            for limit in (17, 101, 1000)
            for preferences in ({}, {"recentIds": [26002, 1600, 7], "frequentIds": [2]})
        ]
        reference = self.server(requests)
        # The 1,594 earlier A/B names place these hits on the last row
        # of the first two probes. They match "Qz" but not "-qz-".
        self.assertEqual(names(reference[2])[36:38], ["C-06597-Qz", "C-31173-Qz"])
        self.assertEqual(len(reference[4]), 1000)
        self.assertEqual(reference[5][8]["id"], 26002)
        # A sparse posting list replaces an incomplete name scan. Keep both
        # equal names in ID order and never count a repeated prefix twice.
        self.assertEqual(names(reference[-6])[:4], ["Eé", "Eé-Eé", "A-Eé", "A-Eé"])
        self.request("init")
        for request, want, got in zip(requests, reference, self.server(requests), strict=True):
            with self.subTest(request=request):
                self.assertEqual(got, want)

    def test_bad_history_does_not_change_results_or_crash_the_worker(self):
        self.write("report.pdf")
        self.scan()
        base = dict(term="report", page={})
        invalid = [dict(base, recentIds=[-1]), dict(base, frequentIds=list(range(1, 200))),
                   dict(root=1, page={}, fuzzy=True), dict(root=1, page={}, hideNoise=True)]
        *errors, rows = self.server(invalid + [base])
        for response in errors:
            self.assertIn("InvalidArguments", str(response))
        self.assertEqual(names(rows), ["report.pdf"])

    def test_short_prefix_and_count_use_the_same_unicode_key_all_the_way_through(self):
        for name in ["Cafe\u0301.txt", "CAFE.csv", "Åland.txt", "A\u030akaar.txt",
                     "Ångström.txt", "Åre.txt", "Zebra.txt", "ÿland.txt", "🧭.txt"]:
            self.write("Folder/" + name)
        self.scan()
        folder = self.listing()[0]["id"]
        for term, expected in (("cafe", 1), ("CAFÉ", 1), ("e\u0301", 1), ("Å", 4),
                               ("å", 4), ("A\u030A", 4), ("ÿ", 1), ("🧭", 1)):
            with self.subTest(term=term):
                for args in ([], ["--scope-root", 1, "--scope-parent", folder], ["--hide-noise"]):
                    rows = self.search(term, *args)
                    self.assertEqual(len(rows), expected)
                    self.assertEqual(self.search(term, *args, "--count"), {"total": expected})
                    pages = [dict(term=term, page={"offset": i, "limit": 1}, hideNoise=True)
                             for i in range(expected + 1)]
                    self.assertEqual([x for page in self.server(pages) for x in page], rows)

    def test_legacy_read_only_then_upgrade_keeps_ids_names_and_folders(self):
        values = ("ÅRSRAPPORT.pdf", "CAFE\u0301.txt", "Budget 2026 final.pdf")
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41');
            INSERT INTO entries(id,root_id,name,kind,category,generation)
                VALUES(1,1,X'466F6C646572','directory','other',1);
        """)
        with self.connection() as db:
            db.executemany(
                "INSERT INTO entries(root_id,parent_id,name,kind,size,category,generation) "
                "VALUES(1,1,?,'file',43,'documents',1)", [(n.encode(),) for n in values])
        for version in (1, 14):
            with self.connection() as db:
                self.assertEqual(db.execute("PRAGMA user_version").fetchone()[0], version)
            for i, term in enumerate(("årsrapport", "café", "budget final")):
                row, = self.search(term)
                self.assertEqual((row["id"], row["name"], row["size"]), (i + 2, values[i], 43))
                self.assertEqual(row["trail"][0]["id"], 1)
            if version == 1:
                with self.connection() as db:
                    self.assertEqual(db.execute("PRAGMA user_version").fetchone()[0], 1)
                self.request("init")

    def test_short_fuzzy_words_can_swap_the_central_pair_even_with_fts_syntax(self):
        for name in ["fiel.txt", "phtoos.jpg", "fiel phtoos.txt", "other",
                     "ænør.txt", "file photos.txt", "fiel photos.txt", "a(β).txt"]:
            self.write(name)
        self.scan()
        self.assertEqual(set(names(self.search("file photos", "--fuzzy"))),
                         {"fiel phtoos.txt", "file photos.txt", "fiel photos.txt"})
        self.assertEqual(names(self.search("æønr", "--fuzzy")), ["ænør.txt"])
        self.assertEqual(names(self.search("aβ()", "--fuzzy")), ["a(β).txt"])
        self.assertEqual(names(self.search('"file photos"', "--fuzzy")), ["file photos.txt"])

    def test_noise_filter_stops_at_explicit_scope_and_never_promotes_a_hidden_hit(self):
        self.write(".cache/package/report.pdf")
        self.write("clean/report.pdf")
        self.scan()
        regular = self.search("report")
        hidden = next(row for row in regular if row["trail"][0]["name"] == ".cache")
        req = dict(term="report", recentIds=[hidden["id"]], hideNoise=True, page={"limit": 1})
        scoped = dict(req, scopeRoot=1, scopeParent=hidden["trail"][0]["id"])
        global_rows, local_rows, normal = self.server([req, scoped, dict(req, hideNoise=False)])
        self.assertEqual(global_rows[0]["trail"][0]["name"], "clean")
        self.assertEqual(local_rows, [hidden])
        self.assertEqual(normal, [hidden])
