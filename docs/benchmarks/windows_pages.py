"""Compare consecutive pages on two release engines using one synthetic index."""

import argparse
import hashlib
import json
import sqlite3
import subprocess
import tempfile
import time
from contextlib import closing
from pathlib import Path

import windows

WIDTH = 100
PAGES = 11
PAIRS = 8
ENTRIES = 110354

# Each case starts with a fresh reader, warmed only on the two top-level folders.
CASES = {
    "Folder by name": {"root": 1, "parent": 1},
    "Folder by date": {"root": 1, "parent": 1, "page": {"sort": {"column": "modified", "direction": "desc"}}},
    "Images in folder": {"root": 1, "parent": 1, "page": {"category": "images"}},
    "JPEGs by size": {"root": 1, "parent": 1, "extension": "jpg", "minSize": 8000,
                      "page": {"sort": {"column": "size", "direction": "desc"}}},
    "Albums by size": {"root": 1, "parent": 2, "page": {"sort": {"column": "size", "direction": "desc"}}},
    "All JPEGs": {"term": "", "extension": "jpg"},
    "All images": {"term": "", "page": {"category": "images"}},
    "Search by name": {"term": "photo", "page": {"sort": {"column": "name", "direction": "asc"}}},
    "Search by date": {"term": "photo", "page": {"sort": {"column": "modified", "direction": "desc"}}},
    "Search by relevance": {"term": "photo"},
}


def create(directory, engine):
    """Populate a legacy fixture, then let the engine build its normal indexes."""
    db = directory / "fixture.sqlite"
    empty = directory / "empty"
    empty.mkdir()
    schema = windows.HERE.parents[1] / "indexer/index/migrations/001_initial.sql"
    with closing(sqlite3.connect(db)) as connection:
        connection.executescript(schema.read_text(encoding="utf-8"))
        connection.executescript("""
            PRAGMA user_version=1;
            INSERT INTO roots(id,path) VALUES(1,X'41');
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,generation)
            VALUES(1,1,NULL,'Photos','directory','other',1),(2,1,NULL,'Albums','directory','other',1);
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<1199)
            INSERT INTO entries(id,root_id,parent_id,name,kind,category,generation,modified_ms)
            SELECT i+3,1,2,CAST(printf('Album-%d',i) AS BLOB),'directory','other',1,7300+i FROM n;
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<49151)
            INSERT INTO entries(root_id,parent_id,name,kind,size,modified_ms,extension,file_type,category,generation)
            SELECT 1,1,CAST(printf('Photo-%d.%s',i*1319%49152,CASE i%4 WHEN 0 THEN 'txt' ELSE 'jpg' END) AS BLOB),
                   'file',i*107%24071,i*13%7100,CASE i%4 WHEN 0 THEN 'txt' ELSE 'jpg' END,
                   CASE i%4 WHEN 0 THEN 'text' ELSE 'jpeg' END,CASE i%4 WHEN 0 THEN 'documents' ELSE 'images' END,1
            FROM n;
            WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<59999)
            INSERT INTO entries(root_id,parent_id,name,kind,size,modified_ms,extension,file_type,category,generation)
            SELECT 1,3+i%1200,CAST(printf('Capture-%d.log',i) AS BLOB),'file',i%15173,i,'log','text','documents',1
            FROM n;
        """)
    subprocess.run([engine, "scan", db, empty], check=True, stdout=subprocess.DEVNULL, timeout=60)
    with closing(sqlite3.connect(db)) as connection:
        if connection.execute("SELECT count(*) FROM entries").fetchone()[0] != ENTRIES:
            raise RuntimeError("Unexpected fixture size after migration.")
    return db


def encode(query, index):
    page = dict(query.get("page", {}), limit=WIDTH + 1, offset=WIDTH * index)
    return json.dumps(dict(query, page=page), separators=(",", ":")).encode()


def validate(replies):
    """Compare every field, including ancestor trails and the one-row lookahead."""
    if len(replies) != PAGES:
        raise ValueError("Incomplete run.")
    digest = hashlib.sha256()
    previous = None
    ids = set()
    for reply in replies:
        rows = json.loads(reply)
        if not isinstance(rows, list) or len(rows) != WIDTH + 1:
            raise ValueError("Missing or short page.")
        if previous is not None and previous != rows[0]:
            raise ValueError("Lookahead differs from the next page.")
        previous = rows[-1]
        ids.update(row["id"] for row in rows[:-1])
        digest.update(reply + b"\n")
    if len(ids) != WIDTH * PAGES or previous["id"] in ids:
        raise ValueError("Duplicate entry across pages.")
    return digest.hexdigest()


def read(engine, db, query):
    lines = [encode(query, i) for i in range(PAGES)]
    replies, times = [], []
    with windows.worker([engine, "search-server", db]) as reader:
        if len(json.loads(windows.request(reader, encode({"root": 1}, 0)))) != 2:
            raise RuntimeError("Warm-up did not return both fixture folders.")
        for line in lines:
            start = time.perf_counter_ns()
            reply = windows.request(reader, line)
            times.append(round((time.perf_counter_ns() - start) / 1000))
            replies.append(reply)
    return times, validate(replies)


def compare(before, after):
    runs = []
    hashes = {}
    with tempfile.TemporaryDirectory(prefix="jffi-pages-") as directory:
        db = create(Path(directory), before)
        snapshots = (db, windows.reader_snapshot(after, db))
        for pair in range(PAIRS):
            order = (1, 2) if pair % 4 in (0, 3) else (2, 1)
            cases = list(CASES)
            for build in order:
                samples = {}
                for name in cases[pair:] + cases[:pair]:
                    times, digest = read((before, after)[build - 1], snapshots[build - 1], CASES[name])
                    if hashes.setdefault(name, digest) != digest:
                        raise ValueError(f"Different results for {name}.")
                    samples[name] = times
                runs.append({"build": build, "samples_us": samples})
    return {"entries": ENTRIES, "page_width": WIDTH, "lookahead": 1, "pages": PAGES,
            "sha256": hashes, "runs": runs}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", required=True, type=Path)
    parser.add_argument("--after", required=True, type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.before.resolve(strict=True), args.after.resolve(strict=True))))


if __name__ == "__main__":
    main()
