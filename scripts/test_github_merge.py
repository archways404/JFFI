"""Exercise the GitHub merge form without posting to a repository or running hosted tests."""

import base64
import copy
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import github_merge as web
from scripts import release, versioning

ROOT = Path(__file__).resolve().parents[1]
REPO = "example/jffi"
BASE = "a" * 64
HEAD = "b" * 64
PREPARED = "c" * 64
MERGE = "d" * 64
TREE = "e" * 64
PR = {
    "number": 42, "state": "open", "body": "",
    "base": {"ref": "main", "sha": BASE, "repo": {"id": 11}},
    "head": {"ref": "feature/ui", "sha": HEAD, "repo": {"id": 11}},
}
FORM = {"pr": "42", "delivery": "beta", "version": "minor", "build": "auto"}


class Options(unittest.TestCase):
    def test_form_and_actual_markdown_template_agree_for_every_delivery(self):
        body = (ROOT / ".github/pull_request_template.md").read_text("utf-8")
        for mode, (title, _) in versioning.MODES.items():
            pr = dict(PR, body=body.replace(f"[ ] {title}", f"[x] {title}").replace("\n", "\r\n"))
            expected = web.Plan(42, BASE, mode, "1.0.0", 1 if mode == "skip" else 2)
            result = web.Plan.select(pr, {"delivery": "from-template"}, ("1.0.0", 1))
            self.assertEqual(result, expected)
            self.assertEqual(web.Plan.select(pr, dict(FORM, delivery=mode, version="keep"), ("1.0.0", 1)), expected)
            self.assertEqual(web.Plan.parse(result.message()), result)

    def test_exact_inputs_and_invalid_combinations(self):
        values = dict(FORM, version="exact", exact_version="2.3.4", build="exact", exact_build="81")
        self.assertEqual(web.Plan.select(PR, values, ("1.0.0", 2)), web.Plan(42, BASE, "beta", "2.3.4", 81))
        for bad in (dict(exact_version="patch"), dict(exact_build="next"), dict(exact_build=""),
                    dict(delivery="publish"), dict(exact_version="1.0.0\nmode=draft")):
            with self.assertRaises(ValueError):
                web.Plan.select(PR, dict(values, **bad), ("1.0.0", 2))
        template = (ROOT / ".github/pull_request_template.md").read_text("utf-8")
        checked = template.replace("[ ] Skip", "[X] Skip")
        for body in ("", template, checked * 2, checked.replace("[ ] Build", "[x] Build"),
                     checked.replace("Version = keep", "Version = patch\n- Version = major")):
            with self.assertRaises(ValueError):
                web.from_template(body)

    def test_workflow_only_prepares_from_a_trusted_release_branch(self):
        text = (ROOT / ".github/workflows/prepare.yml").read_text("utf-8")
        self.assertIn("workflow_dispatch:", text)
        self.assertIn("refs/heads/main", text)
        self.assertIn("refs/heads/master", text)
        self.assertIn("python -I scripts/github_merge.py", text)
        self.assertNotRegex(text, r"pull_request|secrets\.|jffi\.py (test|check)|unittest|inputs\.pr.*run:")
        for value in [*versioning.MODES, "from-template", "exact_version", "exact_build"]:
            self.assertIn(value, text)

    def test_importable_ruleset_matches_the_status_name_and_release_branches(self):
        config = json.loads((ROOT / "docs/require-local-tests.json").read_bytes())
        self.assertEqual(config["conditions"]["ref_name"]["include"], [f"refs/heads/{b}" for b in web.BRANCHES])
        params = config["rules"][0]["parameters"]
        self.assertEqual(params["required_status_checks"], [{"context": web.CONTEXT}])
        self.assertTrue(params["strict_required_status_checks_policy"])

    def test_gh_writes_only_explicit_json_to_the_named_repository(self):
        with patch.object(subprocess, "check_output", return_value=b'{"ok":true}') as run:
            response = web.api(REPO, "git/refs/heads/topic", "PATCH", sha=PREPARED, force=False)
        self.assertEqual(response, {"ok": True})
        self.assertEqual(run.call_args.args[0], [
            "gh", "api", "--method", "PATCH", f"repos/{REPO}/git/refs/heads/topic", "--input", "-"
        ])
        self.assertEqual(json.loads(run.call_args.kwargs["input"]), {"sha": PREPARED, "force": False})


class Preparation(unittest.TestCase):
    def setUp(self):
        self.pr = copy.deepcopy(PR)
        self.head = {"message": "A feature", "tree": {"sha": TREE}}
        self.prs = [self.pr, self.pr]
        self.listing = []
        self.blobs = {}
        for i, name in enumerate((*versioning.FILES, versioning.BADGE)):
            raw = (ROOT / name).read_bytes()
            self.listing.append(dict(path=name, sha=str(i), size=len(raw), type="blob", mode="100644"))
            self.blobs[str(i)] = dict(content=base64.b64encode(raw).decode(), encoding="base64")
        self.writes = []
        self.behind = 0
        self.enterContext(patch.object(web, "api", side_effect=self.api))

    def api(self, repo, path, method="GET", **fields):
        self.assertEqual(repo, REPO)
        if method != "GET":
            self.writes.append((path, method, fields))
            return {"sha": PREPARED}
        if path == "pulls/42":
            return self.prs.pop(0)
        if path == f"compare/{BASE}...{HEAD}?per_page=1":
            return dict(behind_by=self.behind, ahead_by=1)
        if path == f"git/commits/{HEAD}":
            return self.head
        if path == f"git/trees/{TREE}?recursive=1":
            return dict(truncated=False, tree=self.listing)
        if path.startswith("git/blobs/"):
            return self.blobs[path.split("/")[-1]]
        self.fail(f"Unexpected read of {path}")

    def prepare(self, **values):
        return web.prepare(REPO, "refs/heads/main", BASE, dict(FORM, **values))

    def test_only_selected_files_and_the_topic_branch_are_changed(self):
        plan, oid = self.prepare()
        self.assertEqual(oid, PREPARED)
        expected = versioning.select(*versioning.current(ROOT), "minor", "next")
        self.assertEqual((plan.version, plan.build), expected)
        tree, commit, update = self.writes
        self.assertEqual(tree[0:2], ("git/trees", "POST"))
        self.assertEqual(tree[2]["base_tree"], TREE)
        self.assertEqual({e["path"] for e in tree[2]["tree"]}, {*versioning.FILES, versioning.BADGE})
        self.assertEqual(commit, ("git/commits", "POST", dict(tree=PREPARED, parents=[HEAD], message=plan.message())))
        self.assertEqual(update, ("git/refs/heads/feature/ui", "PATCH", dict(sha=PREPARED, force=False)))

    def test_skip_records_options_without_changing_the_version(self):
        plan, _ = self.prepare(delivery="skip", version="keep")
        self.assertEqual(self.writes[0][0], "git/commits")
        self.assertEqual(self.writes[0][2]["tree"], TREE)
        self.assertEqual((plan.version, plan.build), versioning.current(ROOT))

    def test_identical_retries_are_no_ops(self):
        self.head["message"] = web.Plan(42, BASE, "package", *versioning.current(ROOT)).message()
        plan, head = self.prepare(delivery="package", version="keep", build="keep")
        self.assertEqual(plan.delivery, "package")
        self.assertEqual(head, HEAD)
        self.assertFalse(self.writes)

    def test_no_write_to_fork_protected_or_outdated_branch(self):
        for head in (dict(ref="main"), dict(ref="master"), dict(repo={"id": 12}), dict(repo=None)):
            self.prs = [dict(PR, head=dict(PR["head"], **head))]
            with self.assertRaises(ValueError):
                self.prepare()
        self.prs = [self.pr]
        self.behind = 1
        with self.assertRaisesRegex(RuntimeError, "Update"):
            self.prepare()
        self.assertFalse(self.writes)

    def test_never_follow_symlinks_or_update_a_moved_pr(self):
        self.listing[0]["mode"] = "120000"
        with self.assertRaisesRegex(ValueError, "regular"):
            self.prepare()
        self.assertFalse(self.writes)
        self.listing[0]["mode"] = "100644"
        self.prs = [self.pr, dict(PR, head=dict(PR["head"], sha="f" * 64))]
        with self.assertRaisesRegex(RuntimeError, "changed"):
            self.prepare()
        self.assertFalse(any(method == "PATCH" for _, method, _ in self.writes))


class Reporting(unittest.TestCase):
    def setUp(self):
        self.repo = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
                                     GIT_AUTHOR_NAME="Test", GIT_AUTHOR_EMAIL="test@example.invalid",
                                     GIT_COMMITTER_NAME="Test", GIT_COMMITTER_EMAIL="test@example.invalid"))
        self.git("init", "--object-format=sha1", "-q", "-b", "main")
        for path in versioning.FILES:
            target = self.repo / path
            target.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(ROOT / path, target)
        self.git("add", ".")
        self.git("commit", "-qm", "base")
        base = self.git("rev-parse", "HEAD")
        self.git("switch", "-q", "-c", "topic")
        self.plan = web.Plan(42, base, "draft", *versioning.current(self.repo))
        self.git("commit", "-qm", self.plan.message(), "--allow-empty")
        self.head = self.git("rev-parse", "HEAD")
        self.pr = dict(PR, base=dict(PR["base"], sha=base), head=dict(PR["head"], sha=self.head))
        self.results = []
        self.enterContext(patch.object(web, "api", side_effect=self.api))
        output = subprocess.check_output

        def command(args, **kwargs):
            if args[0] == "gh":
                self.assertEqual(args[1:3], ["repo", "view"])
                return REPO
            return output(args, **kwargs)
        self.enterContext(patch.object(subprocess, "check_output", side_effect=command))

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.repo, text=True).strip()

    def api(self, repo, path, method="GET", **fields):
        self.assertEqual(repo, REPO)
        if path == "pulls/42":
            return self.pr
        self.assertEqual((path, method), (f"statuses/{self.head}", "POST"))
        self.assertEqual(set(fields), {"state", "context", "description"})
        self.assertEqual(fields["context"], web.CONTEXT)
        self.results.append(fields["state"])

    def test_only_a_clean_matching_local_checkout_can_report_success(self):
        web.check_pr(self.repo, 42, lambda: self.assertEqual(self.results, ["pending"]))
        self.assertEqual(self.results, ["pending", "success"])
        (self.repo / "edit").write_text("pending")
        with self.assertRaisesRegex(RuntimeError, "clean"):
            web.check_pr(self.repo, 42, self.fail)
        self.assertEqual(self.results, ["pending", "success"])

    def test_failure_and_a_moving_base_are_reported_on_the_original_sha(self):
        def fail():
            raise RuntimeError("local failure")

        with self.assertRaisesRegex(RuntimeError, "local failure"):
            web.check_pr(self.repo, 42, fail)
        with self.assertRaisesRegex(RuntimeError, "base changed"):
            web.check_pr(self.repo, 42, lambda: self.pr["base"].update(sha="0" * 40))
        self.assertEqual(self.results, ["pending", "failure", "pending", "failure"])

    def test_hosted_check_is_rejected(self):
        with patch.dict(os.environ, GITHUB_ACTIONS="true"), self.assertRaisesRegex(RuntimeError, "own computer"):
            web.check_pr(self.repo, 42, self.fail)
        self.assertFalse(self.results)

    def test_only_a_previously_verified_release_commit_can_report_without_rerunning(self):
        receipt = self.repo / ".git/jffi-passed-tree"
        receipt.write_text(self.git("rev-parse", "HEAD^{tree}"))
        with self.assertRaisesRegex(RuntimeError, "clean main"):
            web.report_local(self.repo, receipt)
        self.git("switch", "-q", "main")
        self.git("merge", "--ff-only", "-q", "topic")
        tree = receipt.read_text()
        receipt.write_text("0" * 40)
        with self.assertRaisesRegex(RuntimeError, "passing local"):
            web.report_local(self.repo, receipt)
        receipt.write_text(tree)
        with patch.object(web, "api", return_value={"tree": {"sha": "0" * 40}}) as wrong:
            with self.assertRaisesRegex(RuntimeError, "match"):
                web.report_local(self.repo, receipt)
            wrong.assert_called_once()
        with patch.object(web, "api", side_effect=[{"tree": {"sha": tree}}, {}]) as calls:
            web.report_local(self.repo, receipt)
            self.assertEqual(calls.call_args.args, (REPO, f"statuses/{self.head}", "POST"))
            self.assertEqual(calls.call_args.kwargs["state"], "success")


class MergeDelivery(unittest.TestCase):
    def setUp(self):
        self.merged = dict(message="Merge pull request #42", parents=[{"sha": BASE}, {"sha": PREPARED}],
                           tree={"sha": TREE})
        self.pr = dict(PR, merged_at="today", merge_commit_sha=MERGE, head=dict(PR["head"], sha=PREPARED))
        self.candidate = dict(tree={"sha": TREE})
        self.status = dict(context=web.CONTEXT, state="success")
        self.responses = {
            f"git/commits/{MERGE}": self.merged,
            f"commits/{MERGE}/pulls": [self.pr],
            f"git/commits/{PREPARED}": self.candidate,
            f"commits/{PREPARED}/status": {"statuses": [self.status]},
        }
        self.enterContext(patch.object(web, "api", side_effect=lambda repo, path: self.responses[path]))
        self.current = versioning.current(ROOT)
        self.candidate["message"] = web.Plan(42, BASE, "beta", *self.current).message()

    def delivery(self):
        return web.merged_delivery(REPO, "main", MERGE)

    def test_normal_merge_and_squash_require_the_exact_tested_contents(self):
        self.assertEqual(self.delivery(), "beta")
        self.merged["parents"].pop()
        self.assertEqual(self.delivery(), "beta")
        self.merged["tree"]["sha"] = HEAD
        with self.assertRaisesRegex(RuntimeError, "differs"):
            self.delivery()

    def test_changed_base_unprepared_pr_or_wrong_status_never_releases(self):
        for state in ("failure", "pending", "error"):
            self.status["state"] = state
            with self.assertRaisesRegex(RuntimeError, "passing local"):
                self.delivery()
        self.status.update(state="success", context="unrelated")
        with self.assertRaisesRegex(RuntimeError, "passing local"):
            self.delivery()
        self.merged["parents"][0]["sha"] = HEAD
        with self.assertRaisesRegex(RuntimeError, "differs"):
            self.delivery()
        self.candidate["message"] = "untested"
        with self.assertRaisesRegex(ValueError, "Prepare"):
            self.delivery()

    def test_direct_push_and_local_merge_keep_their_own_flags(self):
        self.merged["message"] = f"Merge {PREPARED[:12]} into main\n\nJFFI v1.2.3 B7\n[beta]\n"
        self.assertEqual(self.delivery(), "")
        self.responses[f"commits/{MERGE}/pulls"] = []
        self.merged["parents"].pop()
        self.assertEqual(self.delivery(), "")
        self.merged["committer"] = {"email": "noreply@github.com"}
        with self.assertRaisesRegex(RuntimeError, "unique merged"):
            self.delivery()

    def test_planner_propagates_all_five_choices_and_never_uses_edited_pr_text(self):
        temp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        event = temp / "event.json"
        event.write_text(json.dumps({"after": MERGE, "deleted": False}))
        self.pr["body"] = "[beta] [skip release]"
        env = dict(GITHUB_REPOSITORY=REPO, GITHUB_ACTIONS="true", GITHUB_EVENT_NAME="push",
                   GITHUB_EVENT_PATH=str(event), GITHUB_REF="refs/heads/main", GITHUB_SHA=MERGE)
        self.enterContext(patch.dict(os.environ, env))
        self.enterContext(patch.object(sys, "argv", ["release.py", "plan"]))
        for delivery, expected in (("skip", "skip"), ("beta", "draft"), ("draft", "draft"),
                                   ("beta-package", "package"), ("package", "package")):
            output = temp / delivery
            os.environ["GITHUB_OUTPUT"] = str(output)
            self.candidate["message"] = web.Plan(42, BASE, delivery, *self.current).message()
            with patch.object(subprocess, "check_output", side_effect=[MERGE, b"Merge pull request #42"]):
                release.main()
            channel = "beta" if delivery.startswith("beta") else "stable"
            self.assertEqual(output.read_text(), f"mode={expected}\nchannel={channel}\ndelivery={delivery}\n")
