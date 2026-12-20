"""Verify first-page timing boundaries and correctness checks on a small index."""

import json
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest.mock import patch

import first_page


class FirstPage(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.db = Path(temp.name) / "index.sqlite"
        with closing(sqlite3.connect(self.db)) as db:
            db.executescript("""
                CREATE TABLE entries (id INTEGER PRIMARY KEY, name TEXT);
                CREATE TABLE roots (online INTEGER);
                INSERT INTO roots VALUES (1);
                INSERT INTO entries VALUES (1, 'config'), (2, 'CONFIG.txt'), (3, 'my-config');
            """)
        terms = patch.object(first_page, "TERMS", ("config",))
        terms.start()
        self.addCleanup(terms.stop)

    @patch.object(first_page.compare, "readers", return_value=["before", "after"])
    def test_two_fresh_pairs_alternate_and_exclude_warmups(self, readers):
        order = []

        def query(side, request):
            self.assertEqual(request, {"term": "config", "page": {"limit": 101}})
            order.append(side)
            return len(order), b'[{"id":1},{"id":2},{"id":3}]'

        with patch.object(first_page.compare, "query", query):
            result = first_page.measure([], self.db)
        self.assertEqual(readers.call_count, 2)
        self.assertEqual(order, ["before", "after", "after", "before"] * 11)
        self.assertEqual(result["results_per_query"], [3])
        self.assertEqual(len(result["before_ms"]), 20)
        self.assertEqual(len(result["after_ms"]), 20)
        self.assertEqual(result["before_ms"][0], [4])
        self.assertEqual(result["after_ms"][10], [26])

    @patch.object(first_page.compare, "readers", return_value=[0, 1])
    def test_reject_unequal_responses_and_shared_ranking_errors(self, _):
        good = b'[{"id":1},{"id":2},{"id":3}]'
        bad = b'[{"id":2},{"id":1},{"id":3}]'
        for pair in ((good, bad), (bad, bad)):
            with patch.object(first_page.compare, "query", side_effect=[(1, r) for r in pair]):
                with self.assertRaisesRegex(SystemExit, "disagree"):
                    first_page.measure([], self.db)

    def test_reject_unmatched_queries_and_disconnected_drives(self):
        with patch.object(first_page, "TERMS", ("absent",)):
            with self.assertRaisesRegex(SystemExit, "needs a match"):
                first_page.measure([], self.db)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE roots SET online = 0")
            db.commit()
        with self.assertRaisesRegex(SystemExit, "drives online"):
            first_page.measure([], self.db)
