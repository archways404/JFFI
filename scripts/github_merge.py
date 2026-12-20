"""Prepare a same-repository PR on GitHub and confirm its final commit locally."""

import base64
import json
import os
import re
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
if __name__ == "__main__":
    sys.path.insert(0, str(ROOT))
from scripts import versioning

CONTEXT = "JFFI / local tests"
BRANCHES = ("main", "master")
OID = r"(?:[a-f0-9]{40}|[a-f0-9]{64})"


def api(repo, resource, method="GET", **fields):
    """Pass all API input as JSON, never through a shell."""
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", repo):
        raise ValueError("Expected owner/repository")
    command = ["gh", "api", "--method", method, f"repos/{repo}/{resource}"]
    data = None
    if fields:
        command += ["--input", "-"]
        data = json.dumps(fields).encode()
    return json.loads(subprocess.check_output(command, input=data))


def pull(repo, number):
    if not re.fullmatch(r"[1-9][0-9]*", str(number)):
        raise ValueError("Enter a pull request number")
    pr = api(repo, f"pulls/{number}")
    head, base = pr["head"], pr["base"]
    if (pr["state"] != "open" or pr["number"] != int(number) or base["ref"] not in BRANCHES
            or head["ref"] in BRANCHES or not head["repo"] or head["repo"]["id"] != base["repo"]["id"]):
        raise ValueError("Choose an open PR from a topic branch in this repository targeting main or master")
    return pr


def from_template(body):
    start, end = "<!-- jffi-options -->", "<!-- /jffi-options -->"
    if body.count(start) != 1 or body.count(end) != 1:
        raise ValueError("Use the release options block from the pull request template")
    if body.index(end) < body.index(start):
        raise ValueError("Check the order of the release options markers")
    block = body.split(start)[1].split(end)[0].replace("\r\n", "\n")
    checked = [text.strip() for text in re.findall(r"(?m)^- \[[xX]\] (.+)$", block)]
    modes = [key for key, (title, _) in versioning.MODES.items() if checked == [title]]
    if len(modes) != 1:
        raise ValueError("Check exactly one delivery option in the pull request")

    def field(name):
        values = re.findall(rf"(?m)^- {name} *= *([^\n]+)$", block)
        if len(values) != 1:
            raise ValueError(f"Enter one {name} in the pull request")
        return values[0].strip()

    return modes[0], field("Version"), field("Build")


@dataclass(frozen=True)
class Plan:
    number: int
    base: str
    delivery: str
    version: str
    build: int

    @classmethod
    def select(cls, pr, inputs, current):
        mode = inputs["delivery"]
        if mode == "from-template":
            mode, change, build = from_template(pr["body"] or "")
        else:
            change, build = inputs["version"], inputs["build"]
            if change == "exact":
                change = inputs.get("exact_version", "").strip()
                versioning.parts(change)
            if build == "exact":
                build = inputs.get("exact_build", "").strip()
                versioning.build_number(build)
        if mode not in versioning.MODES:
            raise ValueError("Unknown delivery option")
        if build == "auto":
            build = "keep" if mode == "skip" else "next"
        version, number = versioning.select(*current, change, build)
        return cls(pr["number"], pr["base"]["sha"], mode, version, number)

    def message(self):
        return (f"Prepare JFFI v{self.version} B{self.build} for PR #{self.number} ({self.delivery})\n\n"
                f"JFFI-Plan: {self.number} {self.base} {self.delivery} {self.version} {self.build}")

    @classmethod
    def parse(cls, message):
        match = re.search(rf"\n\nJFFI-Plan: ([1-9][0-9]*) ({OID}) ([a-z-]+) ([0-9.]+) ([1-9][0-9]*)\Z",
                          message.rstrip("\n"))
        if not match or match[3] not in versioning.MODES:
            raise ValueError("Run Prepare pull request on the current PR before merging")
        versioning.parts(match[4])
        return cls(int(match[1]), match[2], match[3], match[4], versioning.build_number(match[5]))


def version_changes(repo, tree, plan):
    # Copy only fixed, regular blobs to an empty directory. Do not execute code,
    # apply filters, or follow paths from a PR while holding the workflow token.
    listing = api(repo, f"git/trees/{tree}?recursive=1")
    if listing["truncated"]:
        raise RuntimeError("The pull request tree is incomplete")
    entries = {item["path"]: item for item in listing["tree"]}
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        for name in (*versioning.FILES, versioning.BADGE):
            entry = entries.get(name)
            if not entry or entry["mode"] != "100644" or entry["type"] != "blob" or entry["size"] > 2_000_000:
                raise ValueError(f"Expected a regular version file at {name}")
            blob = api(repo, f"git/blobs/{entry['sha']}")
            if blob["encoding"] != "base64":
                raise ValueError("Expected a base64 Git blob")
            (root / name).parent.mkdir(exist_ok=True, parents=True)
            (root / name).write_bytes(base64.b64decode(blob["content"]))
        changed = versioning.update(root, plan.version, plan.build)
        return [{"path": name, "mode": "100644", "type": "blob",
                 "content": (root / name).read_bytes().decode("utf-8")} for name in changed]


def prepare(repo, ref, sha, inputs):
    pr = pull(repo, inputs["pr"].strip())
    if ref != "refs/heads/" + pr["base"]["ref"] or sha != pr["base"]["sha"]:
        raise RuntimeError("Select the current PR target branch and re-run preparation")
    head = pr["head"]["sha"]
    comparison = api(repo, f"compare/{sha}...{head}?per_page=1")
    if comparison["behind_by"] or not comparison["ahead_by"]:
        raise RuntimeError("Update the pull request branch with its base before preparing it")
    # Use the release branch as the baseline, so retries never double-increment.
    plan = Plan.select(pr, inputs, versioning.current(ROOT))
    commit = api(repo, f"git/commits/{head}")
    tree = commit["tree"]["sha"]
    changes = version_changes(repo, tree, plan)
    if not changes and commit["message"].rstrip("\n") == plan.message():
        return plan, head
    if changes:
        tree = api(repo, "git/trees", "POST", base_tree=tree, tree=changes)["sha"]
    candidate = api(repo, "git/commits", "POST", message=plan.message(), tree=tree, parents=[head])["sha"]
    fresh = pull(repo, plan.number)
    if any(fresh[k]["sha"] != pr[k]["sha"] or fresh[k]["ref"] != pr[k]["ref"] for k in ("head", "base")):
        raise RuntimeError("The PR changed during preparation. Review it and retry.")
    if inputs["delivery"] == "from-template" and fresh["body"] != pr["body"]:
        raise RuntimeError("The PR description changed during preparation. Review it and retry.")
    branch = quote(pr["head"]["ref"], safe="/")
    api(repo, f"git/refs/heads/{branch}", "PATCH", sha=candidate, force=False)
    return plan, candidate


def local_repository(root):
    if os.environ.get("GITHUB_ACTIONS") == "true":
        raise RuntimeError("Report local tests from your own computer")
    return subprocess.check_output(
        ["gh", "repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner"], cwd=root, text=True
    ).strip()


def report_local(root, receipt):
    """Report a previously checked local merge staged on a temporary remote branch."""
    repo = local_repository(root)

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, encoding="utf-8").strip()

    head = git("rev-parse", "HEAD")
    tree = git("rev-parse", f"{head}^{{tree}}")
    if (git("branch", "--show-current") not in BRANCHES or git("status", "--porcelain")
            or not receipt.is_file() or receipt.read_text("ascii").strip() != tree):
        raise RuntimeError("Report only a clean main or master commit with passing local tests")
    if api(repo, f"git/commits/{head}")["tree"]["sha"] != tree:
        raise RuntimeError("The staged GitHub commit does not match the tested tree")
    api(repo, f"statuses/{head}", "POST", context=CONTEXT, state="success",
        description=f"Local tests passed on {sys.platform}")
    print(f"Reported passing local tests for {head[:12]} in {repo}.")


def check_pr(root, number, run_checks):
    """Run the same suite as a local merge, reporting only the result for this SHA."""
    repo = local_repository(root)

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, encoding="utf-8").strip()

    head = git("rev-parse", "HEAD")
    plan = Plan.parse(git("log", "-1", "--format=%B"))

    def verify():
        pr = pull(repo, number)
        if pr["head"]["sha"] != head or git("rev-parse", "HEAD") != head or git("status", "--porcelain"):
            raise RuntimeError("Check out the exact prepared PR commit in a clean checkout")
        if (pr["base"]["sha"] != plan.base or number != plan.number
                or versioning.current(root) != (plan.version, plan.build)):
            raise RuntimeError("The PR or its base changed. Update the branch and prepare it again.")
        subprocess.run(["git", "merge-base", "--is-ancestor", plan.base, head], cwd=root, check=True)

    def report(state):
        api(repo, f"statuses/{head}", "POST", context=CONTEXT, state=state,
            description=f"PR #{number} local tests {state} on {sys.platform}")

    verify()
    print(f"Checking {repo} PR #{number} at {head[:12]} · {versioning.MODES[plan.delivery][0]}", flush=True)
    report("pending")
    try:
        run_checks()
        verify()
    except (Exception, KeyboardInterrupt):
        report("failure")
        raise
    report("success")
    print(f"Reported passing local tests for {head[:12]}. You can now merge this PR on GitHub.")


def merged_delivery(repo, branch, sha):
    """Only accept a GitHub PR plan for the exact tested tree and base."""
    merged = api(repo, f"git/commits/{sha}")
    parents = [entry["sha"] for entry in merged["parents"]]
    web_commit = merged.get("committer", {}).get("email") == "noreply@github.com"
    # A local merge already evaluated the combined tree and wrote the selected flags.
    if not web_commit and len(parents) == 2 and re.fullmatch(
        rf"Merge {parents[1][:12]} into {branch}\n\nJFFI v[0-9.]+ B[0-9]+\n.+", merged["message"].strip()
    ):
        return ""
    related = api(repo, f"commits/{sha}/pulls")
    matches = [pr for pr in related if pr.get("merged_at") and pr["merge_commit_sha"] == sha
               and pr["base"]["ref"] == branch]
    if not matches and len(parents) < 2 and not web_commit:
        return ""  # A direct push keeps the original commit flag behavior.
    if len(matches) != 1 or len(parents) not in (1, 2):
        raise RuntimeError("No unique merged PR for this commit. Skipping release preparation.")
    pr = matches[0]
    head = pr["head"]["sha"]
    candidate = api(repo, f"git/commits/{head}")
    plan = Plan.parse(candidate["message"])
    if (plan.number != pr["number"] or parents[0] != plan.base or (len(parents) == 2 and parents[1] != head)
            or candidate["tree"]["sha"] != merged["tree"]["sha"]
            or versioning.current(ROOT) != (plan.version, plan.build)):
        raise RuntimeError("The merge differs from the prepared PR. Refusing to package it.")
    if plan.delivery != "skip":
        states = api(repo, f"commits/{head}/status")["statuses"]
        status = next((s for s in states if s["context"] == CONTEXT), None)
        if not status or status["state"] != "success":
            raise RuntimeError("The prepared commit has no passing local test result")
    return plan.delivery


def main():
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("GITHUB_EVENT_NAME") != "workflow_dispatch":
        raise RuntimeError("Use the Prepare pull request form in GitHub Actions")
    inputs = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())["inputs"]
    plan, head = prepare(os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_REF"], os.environ["GITHUB_SHA"], inputs)
    with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as summary:
        print(f"## PR #{plan.number} · v{plan.version} B{plan.build}", file=summary)
        print(f"{versioning.MODES[plan.delivery][0]} after merge.\n", file=summary)
        print(f"Review commit `{head}` and run locally in a clean clone.\n", file=summary)
        print(f"```sh\ngh pr checkout {plan.number}\npython jffi.py check-pr {plan.number}\n```\n", file=summary)
        print(f"Wait for **{CONTEXT}** to pass. Use **Create a merge commit** or **Squash and merge**.", file=summary)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, RuntimeError) as error:
        sys.exit(str(error))
