"""Compare warm name and extension requests on the same saved entries."""

import json
import random
import sqlite3
import time
from contextlib import closing

import windows

ROUNDS = 10
SEED = 38491
FIRST = (
    ("photo", "jpg"), ("s", "png"), ("icon", "png"), ("p", "png"),
    ("f", "jpg"), ("capture", "png"), ("config", "json"), ("config", "toml"),
    ("readme", "md"), ("index", "js"), ("index", "html"), ("file", "pdf"),
    ("setup", "exe"), ("project", "csproj"), ("notes", "txt"), ("report", "pdf"),
    ("test", "rs"), ("test", "py"), ("data", "json"), ("data", "xml"),
    ("build", "js"), ("lib", "dll"), ("icon", "ico"), ("ph", "png"),
    ("message", "txt"), ("log", "txt"), ("quartzsun", "txt"), ("velvetmoon", "jpg"),
    ("riverstone", "txt"), ("ambercedar", "txt"), ("phlr-no-such-name-839", "txt"),
    ("config", "phlrmissing"),
)
LATER = (
    ("s", "png"), ("x", "txt"), ("l", "html"), ("f", "jpg"),
    ("pr", "ts"), ("in", "js"), ("ui", "svg"), ("te", "py"),
    ("config", "json"), ("test", "rs"), ("read", "md"), ("icon", "png"),
    ("lib", "dll"), ("new", "js"), ("data", "xml"), ("index", "html"),
)


def cases():
    for term, extension in FIRST:
        yield {"term": term, "extension": extension, "page": {"offset": 0, "limit": 101}}
    for term, extension in LATER:
        yield {"term": term, "extension": extension, "minSize": 128, "maxSize": 131072,
               "page": {"offset": 100, "limit": 101}}
        yield {"term": term, "extension": extension, "modifiedFrom": 1612213110000,
               "page": {"offset": 400, "limit": 101}}


def reference(db, queries):
    """Check ranking, bounds and pagination independently of both search indexes."""
    query = """
        SELECT id FROM entries NOT INDEXED
        WHERE kind='file' AND extension=:extension
          AND instr(lower(CAST(name AS TEXT)), :term)>0
          AND (:minSize IS NULL OR size>=:minSize)
          AND (:maxSize IS NULL OR size<:maxSize)
          AND (:modifiedFrom IS NULL OR modified_ms>=:modifiedFrom)
        ORDER BY CASE WHEN lower(CAST(name AS TEXT))=:term THEN 0
                      WHEN instr(lower(CAST(name AS TEXT)), :term)=1 THEN 1 ELSE 2 END,
                 lower(CAST(name AS TEXT)), id
        LIMIT :limit OFFSET :offset
    """
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as connection:
        if connection.execute("SELECT count(*),sum(online) FROM roots").fetchone() != (1, 1):
            raise ValueError("Expected one online drive.")
        return [[row[0] for row in connection.execute(query, {
            "minSize": None, "maxSize": None, "modifiedFrom": None, **request, **request["page"]
        })] for request in queries]


def compare(before, after, db):
    updated = windows.reader_snapshot(after, db)
    queries = list(cases())
    expected = reference(db, queries)
    encoded = [json.dumps(q, separators=(",", ":")).encode() for q in queries]
    samples = [[], []]
    rng = random.Random(SEED)
    with windows.worker([before, "search-server", db]) as left, \
            windows.worker([after, "search-server", updated]) as right:
        for iteration in range(ROUNDS + 1):
            times = [[None] * len(queries) for _ in range(2)]
            for index in rng.sample(range(len(queries)), len(queries)):
                first = None
                for build in ((0, 1) if iteration % 2 else (1, 0)):
                    reader = (left, right)[build]
                    start = time.perf_counter_ns()
                    reply = windows.request(reader, encoded[index])
                    times[build][index] = round((time.perf_counter_ns() - start) / 1000)
                    rows = json.loads(reply)
                    if not isinstance(rows, list) or [r["id"] for r in rows] != expected[index]:
                        raise RuntimeError(f"Result order differs from the direct scan for query {index}.")
                    if first is not None and first != reply:
                        raise RuntimeError(f"Builds returned different metadata for query {index}.")
                    first = reply
            if iteration:
                for build in (0, 1):
                    samples[build].append(times[build])
    # Never include paths, file metadata, row IDs or per-term hit counts.
    return {"columns": queries, "seed": SEED, "first_page_columns": len(FIRST),
            "db_bytes": [db.stat().st_size, updated.stat().st_size],
            "before_us": samples[0], "after_us": samples[1]}
