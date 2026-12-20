"""Compare warm, unscoped filename searches on a private copy of a saved index."""

import argparse
from contextlib import ExitStack, closing
import json
from pathlib import Path
import random
import sqlite3
import tempfile

import compare


COMMON = ("readme", "config", "icon", "report", "notes", "project", "data", "test")
FILENAMES = (".gitignore", "readme.md", "package.json", "cargo.toml", "license", "makefile", "info.plist", "index.html")
TERMS = COMMON + FILENAMES
PAGE = 101


def reference(db, terms):
    """Rank the fixed ASCII queries directly from the entries table outside the timer."""
    with compare.readonly(db) as connection:
        query = """
            SELECT id FROM entries NOT INDEXED
            WHERE instr(lower(CAST(name AS TEXT)), ?1) > 0
            ORDER BY CASE WHEN lower(CAST(name AS TEXT)) = ?1 THEN 0
                          WHEN instr(lower(CAST(name AS TEXT)), ?1) = 1 THEN 1 ELSE 2 END,
                     lower(CAST(name AS TEXT)), id LIMIT ?2
        """
        return {
            term: [row[0] for row in connection.execute(query, (term, PAGE))]
            for term in terms
        }


def measure(engines, snapshot):
    with compare.readonly(snapshot) as db:
        if db.execute("SELECT 1 FROM roots WHERE online = 0 LIMIT 1").fetchone():
            raise SystemExit("Use an index with all its drives online.")
        entries = db.execute("SELECT count(*) FROM entries").fetchone()[0]
    expected = reference(snapshot, TERMS)
    if not all(expected.values()):
        raise SystemExit("Every test term needs a match in the saved index.")
    rng = random.Random(926)
    runs = [[], []]
    for pair in range(2):
        with ExitStack() as stack:
            workers = compare.readers(stack, engines, snapshot)
            for i in range(11):
                samples = [{}, {}]
                for term in rng.sample(TERMS, len(TERMS)):
                    request = {"term": term, "page": {"limit": PAGE}}
                    responses = []
                    for side in ((0, 1) if (pair + i) % 2 == 0 else (1, 0)):
                        samples[side][term], response = compare.query(workers[side], request)
                        responses.append(response)
                    if responses[0] != responses[1] or [row["id"] for row in json.loads(responses[0])] != expected[term]:
                        raise SystemExit("The readers or reference order disagree. Discarding the comparison.")
                if i:
                    for side in range(2):
                        runs[side].append([samples[side][term] for term in TERMS])
    return {
        "snapshot_entries": entries, "columns": TERMS,
        "results_per_query": [len(expected[t]) for t in TERMS],
        "before_ms": runs[0], "after_ms": runs[1],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, default=compare.ENGINE)
    parser.add_argument("--database", type=Path, required=True)
    args = parser.parse_args()
    engines = [engine.resolve(strict=True) for engine in (args.before, args.after)]
    with tempfile.TemporaryDirectory() as tmp:
        snapshot = Path(tmp) / "index.sqlite"
        with compare.readonly(args.database) as source, closing(sqlite3.connect(snapshot)) as db:
            source.backup(db)
        print(json.dumps(measure(engines, snapshot), indent=2))


if __name__ == "__main__":
    main()
