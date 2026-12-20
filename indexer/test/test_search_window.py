"""Cross the prefix/infix boundary and move in both directions in a single reader."""

import json
import os
import subprocess
import unittest

from fixture import ENGINE, EngineTest, argument


class SearchWindow(EngineTest):
    def setUp(self):
        super().setUp()
        self.legacy("""
            INSERT INTO roots(id,path) VALUES(1,X'41'),(2,X'42');
            INSERT INTO entries(id,root_id,name,kind,category,generation) VALUES
                (1,1,X'41','directory','other',1),(2,2,X'41','directory','other',1),
                (3,1,X'42','directory','other',1),(4,2,X'42','directory','other',1);
            INSERT INTO entries(root_id,name,kind,category,size,generation)
                VALUES(1,CAST('Å' AS BLOB),'file','other',7,1);
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<14999)
            INSERT INTO entries(root_id,parent_id,name,kind,category,extension,size,generation)
            SELECT root, CASE WHEN i % 101 = 0 THEN root WHEN i > 9000 THEN root+2 END,
                CAST(printf('%s%05d%s.%s', CASE
                WHEN i < 3101 THEN 'Åbc-'
                WHEN i % 2 = 0 THEN 'x-åBC-'
                ELSE 'notåbc-'
            END, i, CASE WHEN i % 20 = 3 THEN '-zxy' ELSE '' END,
                CASE WHEN i % 5 = 0 THEN 'log' ELSE 'txt' END) AS BLOB),
                'file','documents',CASE WHEN i % 5 = 0 THEN 'log' ELSE 'txt' END,i,1
            FROM n CROSS JOIN (SELECT 1 AS root UNION ALL SELECT 2);
        """)
        self.request("init")
        with self.connection() as db:
            self.data = [(row_id, root, name.decode().lower(), ext, size)
                         for row_id, root, name, ext, size in db.execute(
                             "SELECT id,root_id,name,extension,size FROM entries WHERE kind='file'")]

    def ordered(self, term, root=None, extension=None, minimum=0):
        term = term.lower()
        rows = [row for row in self.data if (root is None or root == row[1])
                and (extension is None or row[3] == extension)
                and term in row[2] and row[4] >= minimum]
        return [r[0] for r in sorted(rows, key=lambda row: (
            not row[2].startswith(term), row[2], row[0]))]

    def test_seek_forward_backward_and_across_tiers(self):
        requests = []
        expected = []
        for term, extension in [("Å", None), ("åB", None), ("Åbc", "txt"), ("", "txt"),
                                ("BC", None), (".", None), ("Åbc-", None)]:
            extra = {"extension": extension} if extension else {}
            ordered = self.ordered(term, extension=extension)
            requests.append({"term": term, "count": True, "page": {}, **extra})
            expected.append({"total": len(ordered)})
            for offset, limit in [
                (4095, 30), (4096, 507), (4596, 101), (4496, 101),
                (4959, 21), (6197, 17), (6201, 21), (6203, 21),
                (20_001, 501), (20_501, 101), (20_401, 101), (20_001, 401),
                (19_999, 515), (12_000, 1), (12_001, 1), (11_999, 1),
                (len(ordered) - 7, 20), (len(ordered), 1), (4096, 50),
            ]:
                requests.append({"term": term, "page": {"limit": limit, "offset": offset}, **extra})
                expected.append(ordered[offset:offset + limit])

        actual = self.server(requests)
        self.assertEqual(len(actual), len(requests))
        for query, items, result in zip(requests, expected, actual):
            with self.subTest(query=query):
                if query.get("count"):
                    self.assertEqual(result, items)
                else:
                    self.assertEqual([r["id"] for r in result], items)

    @unittest.skipUnless(os.name == "nt", "Windows bounded search sort")
    def test_totals_come_from_the_full_sort_and_expire_with_its_snapshot(self):
        with subprocess.Popen([ENGINE, "search-server", self.db],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def read(**request):
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                return json.loads(worker.stdout.readline())

            for column in ("modified", "size", "name", "category", "type", "extension"):
                page = {"sort": {"column": column, "direction": "desc"}, "limit": 17}
                for options in ({"term": "bc"}, {"term": "bc", "hideNoise": True},
                                {"term": "åcb-", "fuzzy": True}, {"term": "bc txt"}):
                    total = read(**options, count=True, page={})["total"]
                    self.assertGreater(total, 4096)
                    first = read(**options, page=page, includeTotal=True)
                    self.assertEqual(first["total"], total)
                    self.assertEqual(first["rows"], read(**options, page=page))
                    second = read(**options, page=dict(page, offset=16), includeTotal=True)
                    self.assertEqual(second["total"], total)
                    self.assertEqual(first["rows"][-1], second["rows"][0])

            query = dict(term="bc", page=page, includeTotal=True)
            self.assertEqual(read(**query)["total"], 30000)
            self.assertEqual(read(**query, minSize=14000)["total"], 2000)
            self.assertEqual(read(**query, scopeRoot=2)["total"], 15000)
            self.assertEqual(read(**query)["total"], 30000)
            self.offline(2)
            self.assertEqual(read(**query)["total"], 15000)
            self.assertEqual(read(**query, scopeRoot=2), {"rows": [], "total": 0})
            # A bounded prefix can fill the page without reaching the last hit.
            limited = read(term="åbc", page={"limit": 17}, includeTotal=True)
            self.assertEqual(len(limited["rows"]), 17)
            self.assertIsNone(limited["total"])

    def test_revision_scope_and_filter_changes_invalidate_anchors(self):
        with subprocess.Popen([ENGINE, "search-server", self.db],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def check(offset, root=None, minimum=0, include_offline=False, available=None):
                query = {"term": "å", "page": {"offset": offset, "limit": 101,
                                              "include_offline": include_offline}}
                if minimum:
                    query["minSize"] = minimum
                if root:
                    query["scopeRoot"] = root
                worker.stdin.write(argument(query).encode() + b"\n")
                worker.stdin.flush()
                hits = json.loads(worker.stdout.readline())
                expected = self.ordered("å", root or available, minimum=minimum)
                self.assertEqual([row["id"] for row in hits], expected[offset:offset + 101])

            check(6100)
            check(6200, root=2)
            check(6100, minimum=1000)
            check(6200)
            self.offline(2)
            check(6300, available=1)
            check(6400, include_offline=True)
            check(6500, available=1)
            with self.connection() as db:
                db.execute("UPDATE roots SET online = 1 WHERE id = 2")
            check(6600)
            check(6700)

    @unittest.skipUnless(os.name == "nt", "Windows ranked search totals")
    def test_ranked_totals_count_verified_hits_with_and_without_promotions(self):
        hits = self.ordered("zxy", extension="txt")
        # No filename contains the words in query order. Each matching
        # name has the same rank, with duplicates across the two roots.
        query = dict(term="txt zxy", includeTotal=True, page={"limit": 17})
        promoted = dict(query, recentIds=[hits[-1], hits[-2]], frequentIds=[1, 3])
        first, boosted, changed, normal, quiet, scoped, filtered = self.server([
            query, promoted, dict(promoted, recentIds=[hits[-3]]), query,
            dict(promoted, hideNoise=True), dict(promoted, scopeRoot=2),
            dict(promoted, minSize=12000),
        ])
        self.assertEqual(len(hits), 1500)
        self.assertEqual([row["id"] for row in first["rows"]], hits[:17])
        self.assertEqual([row["id"] for row in boosted["rows"][:2]], hits[:-3:-1])
        self.assertEqual(changed["rows"][0]["id"], hits[-3])
        self.assertEqual(first, normal)
        self.assertEqual(quiet, boosted)
        for page in (first, boosted, changed):
            self.assertEqual(page["total"], len(hits))
        self.assertEqual(scoped["total"], 750)
        self.assertTrue(all(row["rootId"] == 2 for row in scoped["rows"]))
        self.assertEqual(filtered["total"], 300)

        # The FTS filter for a typo admits candidates that still have to
        # pass one-edit verification before contributing to the count.
        fuzzy = dict(term="åcb-", fuzzy=True, recentIds=[hits[-1]])
        page, count = self.server([dict(fuzzy, page={"limit": 9}, includeTotal=True),
                                   dict(fuzzy, page={}, count=True)])
        self.assertEqual(page["total"], count["total"])
        self.assertGreater(page["total"], 9)

    def test_sorted_short_and_trigram_pages_respect_filters_and_offline_roots(self):
        self.offline(2)
        requests, expected = [], []
        for term in ("å", "åB", "Åbc", "åbc-", "TXT"):
            for include_offline, minimum in [(False, 0), (True, 9000)]:
                rows = [r for r in self.data if (include_offline or r[1] == 1)
                        and term.lower() in r[2] and r[4] >= minimum]
                rows.sort(key=lambda r: (-r[4], r[2], r[0]))
                page = {"sort": {"column": "size", "direction": "desc"},
                        "include_offline": include_offline}
                if minimum:
                    page["category"] = "documents"
                for offset in (0, 7, 500):
                    requests.append({"term": term, "minSize": minimum,
                                     "page": dict(page, offset=offset, limit=17)})
                    expected.append([r[0] for r in rows[offset:offset + 17]])
        actual = self.server(requests)
        self.assertEqual(len(actual), len(requests))
        for query, items, result in zip(requests, expected, actual):
            with self.subTest(query=query):
                self.assertEqual([r["id"] for r in result], items)

    def test_sorted_tail_preserves_ties_and_rechecks_edits_and_filters(self):
        with subprocess.Popen([ENGINE, "search-server", self.db],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def ask(request):
                worker.stdin.write(argument(request).encode() + b"\n")
                worker.stdin.flush()
                return json.loads(worker.stdout.readline())

            def check(direction, extension=None, root=None, minimum=0):
                rows = [r for r in self.data if "åbc" in r[2] and r[4] >= minimum
                        and (extension is None or r[3] == extension)
                        and (root is None or root == r[1])]
                self.assertGreater(len(rows), 2000)
                sign = 1 if direction == "asc" else -1
                rows.sort(key=lambda r: (sign * r[4], r[2], r[0]))
                page = {"sort": {"column": "size", "direction": direction}}
                request = {"term": "Åbc", "scopeRoot": root, "extension": extension,
                           "minSize": minimum, "page": page}
                self.assertEqual(ask({**request, "count": True}), {"total": len(rows)})
                for distance, limit in [(1, 1000), (502, 501), (603, 101), (4096, 1000),
                                        (4097, 101), (3850, 1000), (20, 7), (0, 1)]:
                    offset = len(rows) - distance
                    if offset < 0:
                        continue
                    actual = ask({**request, "page": {**page, "offset": offset, "limit": limit}})
                    self.assertEqual([r["id"] for r in actual],
                                     [r[0] for r in rows[offset:offset + limit]])

            check("desc")
            # Move the first pair to the end without changing the count.
            with self.connection() as db:
                db.execute("UPDATE entries SET size = 0 WHERE size = 14999")
            self.data = [(*r[:4], 0 if r[4] == 14999 else r[4]) for r in self.data]
            check("desc")
            check("asc", extension="txt")
            check("desc", root=1, minimum=12000)

    def test_promoted_files_remain_in_their_own_tier_across_jumps(self):
        with self.connection() as db:
            parents = dict(db.execute("SELECT id,parent_id FROM entries"))
        default = self.ordered("Å")
        recent = [default[i] for i in [28_000, 6100, 6050, 20_000, 0, 6190]]
        requests, expected = [], []
        for files, folders in [(recent, [1, 2]), (recent[::-1], [2, 1]),
                               ([], []), (recent, []), ([], [1]), ([], [3])]:
            def rank(row):
                file_id, _, name, _, _ = row
                tier = 0 if name == "å" else 1 if name.startswith("å") else 2
                if file_id in files:
                    priority = files.index(file_id)
                elif parents[file_id] in folders:
                    priority = 64 + folders.index(parents[file_id])
                else:
                    priority = 128
                return tier, priority, name, file_id

            ordered = [r[0] for r in sorted(self.data, key=rank)]
            for offset in (0, 99, 199, 1299, 3899, 4096, 4196, 6198, 6203, 6220, 6100, 14_000, 14_100, 25_001):
                requests.append({"term": "Å", "recentIds": files, "frequentIds": folders,
                                 "page": {"offset": offset, "limit": 101}})
                expected.append(ordered[offset:offset + 101])
        results = self.server(requests)
        self.assertEqual(len(results), len(requests))
        for query, items, result in zip(requests, expected, results):
            with self.subTest(query=query):
                self.assertEqual([r["id"] for r in result], items)

    @unittest.skipUnless(os.name == "nt", "Windows substring probes")
    def test_only_complete_unfiltered_postings_supply_substring_totals(self):
        hits = self.ordered("zxy")
        for term in ("zx", "ZxY", "zxy."):
            query = dict(term=term, page={"limit": 17}, includeTotal=True)
            page, last, scoped, filtered, promoted = self.server([
                query, dict(query, page={"offset": len(hits) - 13, "limit": 17}),
                dict(query, scopeRoot=1), dict(query, minSize=14000),
                dict(query, recentIds=[hits[-1]]),
            ])
            self.assertEqual(page["total"], len(hits))
            self.assertEqual([r["id"] for r in page["rows"]], hits[:17])
            self.assertEqual(last["total"], len(hits))
            self.assertEqual([r["id"] for r in last["rows"]], hits[-13:])
            self.assertIn(scoped["total"], (None, 750))
            self.assertIn(filtered["total"], (None, 100))
            self.assertEqual(promoted["total"], len(hits))
            self.assertEqual(promoted["rows"][0]["id"], hits[-1])

        # A dense list may fill the page from the filename index long
        # before the posting cursor runs out.
        dense = self.server([dict(term="bc", page={"limit": 17}, includeTotal=True)])[0]
        self.assertEqual(len(dense["rows"]), 17)
        self.assertIsNone(dense["total"])

    def test_sparse_order_keeps_exact_prefix_and_infix_tiers_across_jumps(self):
        for name in ("ZXY", "sub/zxy", "Zxy-Prefix.txt", "sub/ZxY-later.txt",
                     "a-zxy.bin", "sub/zxy-dir/other-zxy.txt"):
            self.write(name)
        self.scan()
        with self.connection() as db:
            hits = db.execute("SELECT id,parent_id,phlr_fold(name) FROM entries "
                              "WHERE instr(phlr_fold(name),'zxy') > 0").fetchall()
        self.assertEqual(len(hits), 1507)
        recent = [max(i for i, _, key in hits if key == name)
                  for name in ("other-zxy.txt", "zxy-prefix.txt", "zxy")]
        folder = next(i for i, _, key in hits if key == "zxy-dir")
        requests, expected = [], []
        for files, folders in [([], []), (recent, [folder, 3]), (recent[:1], [4, folder]), ([], [])]:
            def rank(row):
                item, parent, key = row
                tier = 0 if key == "zxy" else 1 if key.startswith("zxy") else 2
                priority = next((64 + n for n, f in enumerate(folders) if f in (item, parent)), 128)
                return tier, files.index(item) if item in files else priority, key, item

            ordered = [row[0] for row in sorted(hits, key=rank)]
            # Change preferences at Home, scroll into the substring
            # matches, then jump back across both tier boundaries.
            for offset in (0, 100, 1, 4, 1499, 0):
                requests.append(dict(term="ZxY", recentIds=files, frequentIds=folders,
                                     page=dict(offset=offset, limit=17)))
                expected.append(ordered[offset:offset + 17])
        replies = self.server([dict(term="ZxY", count=True, page={}), *requests])
        self.assertEqual(replies[0], {"total": len(hits)})
        self.assertEqual(len(replies), len(requests) + 1)
        for query, items, rows in zip(requests, expected, replies[1:]):
            with self.subTest(query=query):
                self.assertEqual([row["id"] for row in rows], items)

    def test_prefetched_prefix_end_is_not_the_end_of_the_search(self):
        self.write("ZXY")
        self.write("nested/zxy")
        for i in range(220):
            self.write(f"zxy-{i:03}.txt")
        self.scan()
        with self.connection() as db:
            hits = db.execute("SELECT id,phlr_fold(name) FROM entries "
                              "WHERE instr(phlr_fold(name),'zxy') > 0").fetchall()
        exact = sorted(i for i, name in hits if name == "zxy")
        prefixes = [i for i, name in sorted(hits, key=lambda row: row[1]) if name.startswith("zxy-")]
        infixes = self.ordered("zxy")
        self.assertEqual((len(exact), len(prefixes), len(infixes)), (2, 220, 1500))
        promoted = [infixes[-1], prefixes[-1], exact[-1]]
        expected = exact[::-1] + prefixes[-1:] + prefixes[:-1] + infixes[-1:] + infixes[:-1]
        # A second page can prefetch all remaining prefixes. The very
        # next request needs both prefixes and promoted substring matches.
        offsets = (0, 99, 0, 199, 299, 199, 0)
        requests = [dict(term="ZxY", recentIds=promoted, page=dict(offset=i, limit=102))
                    for i in offsets]
        replies = self.server([*requests, dict(term="ZxY", count=True, page={})])
        self.assertEqual(len(replies), len(requests) + 1)
        self.assertEqual(replies[-1], {"total": len(expected)})
        for offset, rows in zip(offsets, replies):
            self.assertEqual([row["id"] for row in rows], expected[offset:offset + 102])

    def test_dense_infix_paging_keeps_ties_and_rechecks_promotions_and_writes(self):
        self.write("BC")
        self.write("bc-first")
        self.scan()
        with self.connection() as db:
            hits = db.execute("SELECT id,root_id,parent_id,phlr_fold(name) FROM entries "
                              "WHERE instr(phlr_fold(name),'bc') > 0").fetchall()
        self.assertEqual(len(hits), 30002)
        recent = [max(i for i, _, _, key in hits if key.startswith(prefix))
                  for prefix in ("notåbc-03201", "x-åbc-14000", "bc-first")]
        with subprocess.Popen([ENGINE, "search-server", self.db],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
            def scroll(files, folders, *, offline=False, include_offline=False):
                def rank(row):
                    item, _, parent, key = row
                    tier = 0 if key == "bc" else 1 if key.startswith("bc") else 2
                    priority = files.index(item) if item in files else (
                        64 + folders.index(parent) if parent in folders else 128)
                    return tier, priority, key, item

                ordered = [i for i, root, _, _ in sorted(hits, key=rank)
                           if root != 2 or not offline or include_offline]
                # The desktop app repeats the last visible row and asks
                # for one lookahead. Scroll past the first cached window.
                for offset in (*range(99, 2500, 100), 199, 0):
                    page = dict(offset=offset, limit=102, include_offline=include_offline)
                    request = dict(term="bC", recentIds=files, frequentIds=folders, page=page)
                    worker.stdin.write(argument(request).encode() + b"\n")
                    worker.stdin.flush()
                    rows = json.loads(worker.stdout.readline())
                    self.assertEqual([r["id"] for r in rows], ordered[offset:offset + 102], request)

            scroll([], [])
            scroll(recent, [2, 1])
            scroll(recent[::-1], [1])
            self.offline(2)
            scroll(recent[::-1], [1], offline=True)
            scroll(recent, [2, 1], offline=True, include_offline=True)

    def test_sparse_infix_cache_follows_preferences_and_sibling_ties(self):
        requests, expected = [], []
        with self.connection() as db:
            parents = dict(db.execute("SELECT id,parent_id FROM entries"))
        for term in ("zx", "ZxY"):
            ids = self.ordered(term)
            self.assertEqual(len(ids), 1500)
            recent = [ids[i] for i in (963, 225, 1253, 357, 101)]
            for files, folders in [([], []), (recent, [1, 2]), (recent[::-1], [4]),
                                   ([], [3, 4]), ([], []), (recent, [])]:
                def priority(item):
                    if item in files:
                        return files.index(item)
                    if parents[item] in folders:
                        return 64 + folders.index(parents[item])
                    return 128

                ordered = sorted(ids, key=priority)
                for offset in (0, 100, 201, 740, 670, 100, 1441, 1500):
                    requests.append({"term": term, "recentIds": files, "frequentIds": folders,
                                     "page": {"offset": offset, "limit": 101}})
                    expected.append(ordered[offset:offset + 101])
        results = self.server(requests)
        self.assertEqual(len(results), len(requests))
        for query, items, result in zip(requests, expected, results):
            with self.subTest(query=query):
                self.assertEqual([r["id"] for r in result], items)
