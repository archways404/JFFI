"""Exercise the installed hooks against real Git repositories with a disposable remote."""

import os
import shutil
import subprocess
import tempfile
import unittest
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

from scripts import local_checks as local
from scripts import versioning

ROOT = Path(__file__).resolve().parents[1]


class Versions(unittest.TestCase):
    def test_select_independent_build_and_version(self):
        for choice, expected in (("keep", "1.2.3"), ("patch", "1.2.4"), ("minor", "1.3.0"),
                                 ("major", "2.0.0"), ("3.2.1", "3.2.1")):
            self.assertEqual(versioning.select("1.2.3", 9, choice, "next"), (expected, 10))
        self.assertEqual(versioning.select("1.2.3", 8, "keep", "keep"), ("1.2.3", 8))
        self.assertEqual(versioning.select("1.2.3", 8, "keep", "30"), ("1.2.3", 30))
        for bad in ("1.2", "v1.2.3", "0.01.2", "3.4.5-rc.2", "65536.0.0", "stable\n"):
            with self.assertRaises(ValueError):
                versioning.select("1.2.3", 4, bad, "next")
        for bad in ("0", "1.2", "-1", "10000", "002"):
            with self.assertRaises(ValueError):
                versioning.select("1.2.3", 4, "keep", bad)

    def test_metadata_match(self):
        version, number = versioning.current(ROOT)
        self.assertEqual((ROOT / versioning.BADGE).read_text("utf-8"), versioning.version_badge(version, number))
        self.assertEqual(versioning.tag(version, number, "a" * 64, True), f"v{version}beta-b{number}.gaaaaaaaaaaaa")
        sha = "96715da19e0c" + "0" * 52
        self.assertEqual(versioning.label("1.0.0", 1, sha), "v1.0.0:b1.g96715da19e0c")
        self.assertEqual(versioning.label("1.0.0", 1, sha, True), "v1.0.0beta:b1.g96715da19e0c")


class LocalGate(unittest.TestCase):
    def git(self, *args, fail=False):
        result = subprocess.run(["git", *args], cwd=self.repo, capture_output=True, encoding="utf-8", errors="replace")
        self.assertEqual(result.returncode == 0, not fail, (args, result.stderr, result.stdout))
        return (result.stderr if fail else result.stdout).strip()

    def commit(self, name):
        (self.repo / name).write_text(name, encoding="utf-8")
        self.git("add", name)
        self.git("commit", "-q", "-m", name)

    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.repo = root / "example checkout"
        self.repo.mkdir()
        self.enterContext(patch.dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
                                     GIT_AUTHOR_NAME="Test", GIT_AUTHOR_EMAIL="test@example.invalid",
                                     GIT_COMMITTER_NAME="Test", GIT_COMMITTER_EMAIL="test@example.invalid"))
        self.enterContext(redirect_stdout(StringIO()))
        self.branch = "master" if self._testMethodName.endswith("master") else "main"
        fmt = "sha256" if self.branch == "master" else "sha1"
        self.git("init", "-q", "-b", self.branch, "--object-format=" + fmt)
        self.git("init", "-q", "--bare", "--object-format=" + fmt, str(root / "remote.git"))
        self.git("remote", "add", "origin", str(root / "remote.git"))
        for path in (*versioning.FILES, "scripts/verify-tree.sh"):
            dest = self.repo / path
            dest.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(ROOT / path, dest)
        versioning.update(self.repo, "1.2.3", 8)
        self.git("add", ".")
        self.commit("base")
        self.base = self.git("rev-parse", "HEAD")
        self.git("switch", "-q", "-c", "topic")
        self.commit("feature")
        self.git("switch", "-q", self.branch)
        self.suites = self.enterContext(patch.object(local, "run_suites"))

    def command(self, *args):
        local.main(list(args), self.repo, None)

    def test_interactive_beta_merge_and_pushing_only_tested_contents(self):
        self.command("install-hooks")
        for flag in ("--ff-only", "--no-ff", "--squash"):
            self.assertIn("jffi.py merge", self.git("merge", flag, "--no-edit", "topic", fail=True))
            self.assertEqual(self.git("status", "--porcelain"), "")
            self.assertEqual(self.git("rev-parse", "HEAD"), self.base)
        self.assertIn("local tests", self.git("push", "origin", "topic:main", fail=True))
        self.git("push", "origin", "topic")
        with patch("builtins.input", side_effect=["5", "minor", "24", "y"]):
            self.command("merge", "topic")
        self.suites.assert_called_once()
        self.assertEqual(versioning.current(self.repo), ("1.3.0", 24))
        self.assertIn("[beta]", self.git("log", "-1", "--format=%B"))
        self.assertEqual(self.git("rev-parse", "HEAD^1"), self.base)
        self.assertEqual(self.git("rev-parse", "HEAD^2"), self.git("rev-parse", "topic"))
        self.git("push", "origin", "main")
        self.commit("another")
        self.assertIn("local tests", self.git("push", "origin", "main", fail=True))
        self.assertIn("local tests", self.git("push", "origin", "HEAD:master", fail=True))

    def test_failed_checks_block_commit_and_allow_retry_on_master(self):
        self.commit("independent")
        parent = self.git("rev-parse", "HEAD")
        self.suites.side_effect = subprocess.CalledProcessError(1, ["test"])
        with self.assertRaises(subprocess.CalledProcessError):
            self.command("merge", "topic", "--version", "patch", "--release", "package")
        self.assertEqual(self.git("rev-parse", "HEAD"), parent)
        self.assertEqual(versioning.current(self.repo), ("1.2.4", 9))
        self.git("commit", "-m", "unchecked merge", fail=True)
        self.git("commit", "--no-verify", "-m", "unchecked merge", fail=True)
        self.assertEqual(self.git("rev-parse", "HEAD"), parent)
        self.suites.side_effect = None
        with patch("builtins.input", side_effect=["", "", "", "yes"]):
            self.command("merge", "--continue")
        self.assertEqual(versioning.current(self.repo), ("1.2.4", 9))
        self.assertEqual(self.suites.call_count, 2)
        self.assertIn("[package only]", self.git("log", "-1", "--format=%B"))
        self.git("push", "origin", "master")

    def test_declining_fresh_merge_restores_clean_checkout(self):
        with patch("builtins.input", side_effect=["3", "major", "", "no"]):
            with self.assertRaises(local.MergeCancelled):
                self.command("merge", "topic")
        self.assertEqual(self.git("rev-parse", "HEAD"), self.base)
        self.assertEqual(self.git("status", "--porcelain"), "")
        self.assertFalse((self.repo / ".git/MERGE_HEAD").exists())
        self.suites.assert_not_called()

    def test_conflict_requires_resolution_then_checks_combined_files(self):
        (self.repo / "feature").write_text("different")
        self.git("add", "feature")
        self.git("commit", "-qm", "conflict")
        with self.assertRaises(subprocess.CalledProcessError):
            self.command("merge", "topic")
        with self.assertRaisesRegex(RuntimeError, "Resolve"):
            self.command("merge", "--continue", "--release", "draft")
        self.suites.assert_not_called()
        (self.repo / "feature").write_text("resolved")
        self.git("add", "feature")
        self.command("merge", "--continue", "--release", "draft")
        self.assertEqual(versioning.current(self.repo), ("1.2.3", 9))
        self.assertEqual(self.git("show", "HEAD:feature"), "resolved")
        self.assertIn("[stable]", self.git("log", "-1", "--format=%B"))
        self.suites.assert_called_once()

    def test_allow_only_upstream_sync_and_leave_topic_branches_alone(self):
        self.git("push", "-u", "origin", "main", "topic")
        self.command("install-hooks")
        self.assertIn("jffi.py merge", self.git("pull", "--ff-only", "origin", "topic", fail=True))
        self.assertEqual(self.git("status", "--porcelain"), "")
        self.assertEqual(self.git("rev-parse", "HEAD"), self.base)
        self.git("switch", "-q", "-c", "experiment")
        self.git("merge", "--ff-only", "topic")
        latest = self.git("rev-parse", "HEAD")
        self.git("switch", "-q", "main")
        self.git("-C", "../remote.git", "update-ref", "refs/heads/main", latest)
        self.git("pull", "--ff-only")
        self.assertEqual(self.git("rev-parse", "HEAD"), latest)
        self.suites.assert_not_called()

    def test_failures_and_changed_files_invalidate_results(self):
        self.command("install-hooks")
        passed = local.common(self.repo) / "jffi-passed-tree"
        self.command("check")
        self.assertEqual(passed.read_text().strip(), self.git("rev-parse", "HEAD^{tree}"))
        self.suites.side_effect = RuntimeError("failed")
        with self.assertRaisesRegex(RuntimeError, "failed"):
            self.command("check")
        self.assertFalse(passed.exists())
        self.suites.side_effect = lambda *_: (self.repo / "base").write_text("dirty")
        with self.assertRaisesRegex(RuntimeError, "Stage"):
            self.command("check")
        self.git("add", "base")
        self.suites.side_effect = lambda *_: self.commit("concurrent")
        with self.assertRaisesRegex(RuntimeError, "changed"):
            self.command("check")
        self.assertFalse(passed.exists())

    def test_installer_preserves_custom_hooks(self):
        hooks = self.repo / ".git/hooks"
        hooks.mkdir(exist_ok=True)
        user_hook = hooks / "pre-push"
        user_hook.write_text("custom")
        with self.assertRaisesRegex(RuntimeError, "Existing Git hook"):
            self.command("install-hooks")
        self.assertEqual(user_hook.read_text(), "custom")
        self.assertFalse((hooks / "reference-transaction").exists())
        self.git("config", "core.hooksPath", "local-hooks")
        with self.assertRaisesRegex(RuntimeError, "custom"):
            self.command("install-hooks")
        self.assertFalse((self.repo / "local-hooks").exists())

    def test_missing_or_unresolved_hook_is_never_installed(self):
        script = self.repo / "scripts/verify-tree.sh"
        for source in ("", script.read_text("utf-8") + "\n<<<<<<< branch\n"):
            script.write_text(source)
            with self.assertRaisesRegex(RuntimeError, "Review"):
                self.command("install-hooks")
            self.assertFalse((self.repo / ".git/hooks/pre-push").exists())


if __name__ == "__main__":
    unittest.main()
