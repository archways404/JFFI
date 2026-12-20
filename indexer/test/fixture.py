"""Small, isolated fixtures for exercising the installed engine protocol."""

import json
import os
import sqlite3
import subprocess
import tempfile
import time
import unicodedata
import unittest
from contextlib import closing
from pathlib import Path

ENGINE = Path(os.environ["JFFI_TEST_ENGINE"]).resolve()
MIGRATIONS = Path(__file__).resolve().parents[1] / "index" / "migrations"


def names(entries):
    return [entry["name"] for entry in entries]


def argument(value):
    if isinstance(value, (dict, list)):
        return json.dumps(value, ensure_ascii=False, separators=(",", ":"), default=os.fspath)
    return str(value)


class EngineTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="jffi-test-")
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.db = self.base / "index.sqlite"
        self.root = self.base / "Folder"
        self.root.mkdir()

    def invoke(self, action, *args, data=None, env=None, ok=True):
        command = [ENGINE, action]
        if action not in ("drives", "check-disk-access"):
            command.append(self.db)
        command.extend(map(argument, args))
        result = subprocess.run(
            command,
            check=False,
            input=None if data is None else argument(data),
            capture_output=True,
            encoding="utf-8",
            timeout=60,
            env=env,
        )
        self.assertEqual(result.returncode, 0 if ok else 1, (action, args, result.stderr))
        return result

    def request(self, action, *args, **kwargs):
        return json.loads(self.invoke(action, *args, **kwargs).stdout)

    def reject(self, action, *args, error=None, **kwargs):
        result = self.invoke(action, *args, ok=False, **kwargs)
        self.assertEqual(result.stdout, "")
        if error is not None:
            self.assertIn(error, result.stderr)
        return result.stderr

    def server(self, requests):
        data = "".join(argument(line) + "\n" for line in requests)
        output = self.invoke("search-server", data=data).stdout
        return [json.loads(line) for line in output.splitlines()]

    def connection(self):
        db = sqlite3.connect(self.db, isolation_level=None)
        # A few tests inject missing sizes or stale kinds directly. SQLite
        # recompiles the partial extension index even if its key is unchanged.
        # Real writes go through the engine, which registers this function.
        def fold(name):
            text = name.decode() if isinstance(name, bytes) else name
            return unicodedata.normalize("NFC", text.lower())

        db.create_function("phlr_fold", 1, fold, deterministic=True)
        return closing(db)

    def legacy(self, sql):
        with self.connection() as db:
            db.executescript((MIGRATIONS / "001_initial.sql").read_text(encoding="utf-8"))
            db.executescript("PRAGMA user_version=1;\n" + sql)

    def scan(self, root=None):
        return self.request("scan", root or self.root)["rootId"]

    def listing(self, *args, root=1):
        return self.request("list", root, *args)

    def search(self, term, *args):
        return self.request("search", term, *args)

    def write(self, name, data=b"x"):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data if isinstance(data, bytes) else data.encode())
        return path

    def start_worker(self, *args):
        log = self.base / "sync.log"
        with log.open("ab") as output:
            child = subprocess.Popen(
                [ENGINE, "sync", self.db, *args],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=output,
                env=dict(os.environ, JFFI_TRACE="events"),
            )

        def close():
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=10)

        self.addCleanup(close)
        return child, lambda: log.read_text(encoding="utf-8")

    def wait_for(self, predicate, failure, timeout=15):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if predicate():
                return
            time.sleep(0.15)
        self.fail(failure)

    def offline(self, root=1):
        with self.connection() as db:
            db.execute("UPDATE roots SET online = 0 WHERE id = ?", [root])

    def directory_link(self, target, link):
        if os.name == "nt":
            subprocess.run(["cmd", "/c", "mklink", "/J", link, target], check=True, capture_output=True)
        else:
            link.symlink_to(target, target_is_directory=True)

    def items(self, *args, root=1):
        return {r["name"]: r["id"] for r in self.listing(*args, root=root)}
