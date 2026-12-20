"""Local verification and the interactive maintainer merge command."""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from scripts import versioning
from scripts.versioning import MODES

HOOKS = ("reference-transaction", "pre-commit", "pre-merge-commit", "pre-push")


def git(root, *args):
    return subprocess.check_output(["git", *args], cwd=root, encoding="utf-8").strip()


def common(root):
    if Path(git(root, "rev-parse", "--show-toplevel")).resolve() != root.resolve():
        raise RuntimeError("Run this command in a JFFI Git checkout")
    return Path(git(root, "rev-parse", "--path-format=absolute", "--git-common-dir"))


def install_hooks(root):
    directory = common(root) / "hooks"
    if subprocess.run(["git", "config", "--get", "core.hooksPath"], cwd=root,
                      stdout=subprocess.DEVNULL).returncode != 1:
        raise RuntimeError("This checkout has a custom core.hooksPath. Preserve it and integrate the JFFI hooks manually.")
    if directory.is_symlink() or getattr(directory, "is_junction", lambda: False)():
        raise RuntimeError("Cannot install into a redirected hooks directory")
    directory.mkdir(exist_ok=True)
    source = (root / "scripts/verify-tree.sh").read_bytes().replace(b"\r\n", b"\n")
    signature = b"#!/bin/sh\n# JFFI local checks "
    if not source.startswith(signature) or b"<<<<<<< " in source:
        raise RuntimeError("Review scripts/verify-tree.sh before installing hooks")
    for name in HOOKS:
        path = directory / name
        if path.is_symlink() or (path.exists() and not path.read_bytes().startswith(signature)):
            raise RuntimeError(f"Existing Git hook at {path}. No hooks were changed.")
    for name in HOOKS:
        path = directory / name
        if path.exists() and path.read_bytes() == source and os.access(path, os.X_OK):
            continue
        with tempfile.NamedTemporaryFile(dir=directory, delete=False) as file:
            file.write(source)
        staged = Path(file.name)
        try:
            staged.chmod(0o755)
            staged.replace(path)
        finally:
            staged.unlink(missing_ok=True)
    print("Installed JFFI merge and push checks for this repository.")


def staged_tree(root):
    if git(root, "ls-files", "-u"):
        raise RuntimeError("Resolve merge conflicts and stage the resolutions first")
    if (subprocess.run(["git", "diff", "--quiet", "--"], cwd=root).returncode
            or git(root, "ls-files", "--others", "--exclude-standard")):
        raise RuntimeError("Stage your changes and remove or ignore untracked files before checking")
    return git(root, "write-tree")


def run_suites(root, build_engine):
    env = dict(os.environ, PYTHONUTF8="1")
    env.pop("JFFI_TEST_ENGINE", None)

    def run(*args):
        print("+ python", *args, flush=True)
        if args == ("-m", "unittest", "discover", "-s", "scripts"):
            # The disposable repositories exercise failing merges, and the signing
            # tests simulate trusted credentials. Only show those logs on failure.
            result = subprocess.run([sys.executable, *args], cwd=root, env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            output = result.stdout.decode("utf-8", "replace")
            print(output if result.returncode else "\n".join(
                line for line in output.splitlines() if line.startswith(("Ran ", "OK"))
            ), flush=True)
            result.check_returncode()
            return
        subprocess.run([sys.executable, *args], cwd=root, env=env, check=True)

    # Without these prerequisites unittest would silently skip applicable tests.
    try:
        run("-c", "import numpy")
    except subprocess.CalledProcessError:
        raise RuntimeError("Install NumPy for the local checks with python -m pip install numpy") from None
    run("-m", "unittest", "discover", "-s", "scripts")
    run("docs/benchmarks/charts.py", "--check")
    if sys.platform == "win32":
        engine = build_engine(True)
        env["JFFI_TEST_ENGINE"] = str(engine.resolve(strict=True))
    run("-m", "unittest", "discover", "-s", "docs/benchmarks")
    run("jffi.py", "test")


def check(root, build_engine):
    passed = common(root) / "jffi-passed-tree"
    passed.unlink(missing_ok=True)
    tree = staged_tree(root)
    versioning.current(root)
    print(f"Checking staged tree {tree[:12]} on {sys.platform}", flush=True)
    run_suites(root, build_engine)
    if staged_tree(root) != tree:
        raise RuntimeError("Files changed during the tests. Recheck the new tree.")
    with tempfile.NamedTemporaryFile(dir=passed.parent, delete=False) as file:
        file.write((tree + "\n").encode("ascii"))
    Path(file.name).replace(passed)
    print(f"Local checks passed for {tree[:12]}.")


class MergeCancelled(RuntimeError):
    pass


def choose(current, number, args, previous=None):
    interactive = args.release is None
    if interactive:
        print(f"\nJFFI v{current} B{number}")
        default = str(list(MODES).index(previous or "skip") + 1)
        for i, (description, _) in enumerate(MODES.values(), 1):
            print(f"  {i}. {description}")
        answer = input(f"Delivery [{default}] ").strip() or default
        if answer not in {str(n) for n in range(1, len(MODES) + 1)}:
            raise ValueError("Select one of the listed delivery options")
        mode = list(MODES)[int(answer) - 1]
    else:
        mode = args.release
    change = args.version or "keep"
    if interactive and not args.version:
        change = input("Version [keep] / patch / minor / major / X.Y.Z  ").strip() or "keep"
    build = args.build or ("keep" if mode == "skip" or previous else "next")
    if interactive and not args.build:
        build = input(f"Build number [{build}] / keep / next / number  ").strip() or build
    version, selected = versioning.select(current, number, change, build)
    print(f"JFFI v{version} B{selected} · {MODES[mode][0]}")
    if interactive and input("Run the local tests and commit if they pass? [y/N] ").strip().lower() not in ("y", "yes"):
        raise MergeCancelled("Merge cancelled")
    return version, selected, mode


def merge(root, args, build_engine):
    branch = git(root, "branch", "--show-current")
    if branch not in ("main", "master"):
        raise RuntimeError("Switch to main or master before starting the release merge")
    if bool(args.branch) == args.resume:
        raise ValueError("Specify a branch to merge or use --continue for a pending merge")
    head = git(root, "rev-parse", "HEAD")
    merge_head = Path(git(root, "rev-parse", "--path-format=absolute", "--git-path", "MERGE_HEAD"))
    options = merge_head.with_name("jffi-merge-options")
    if not args.resume:
        if merge_head.exists() or git(root, "status", "--porcelain"):
            raise RuntimeError("Start the merge with a clean checkout")
        install_hooks(root)
        target = git(root, "rev-parse", "--verify", "--end-of-options", args.branch + "^{commit}")
        options.unlink(missing_ok=True)
        subprocess.run(["git", "merge", "--no-ff", "--no-commit", target], cwd=root, check=True,
                       env=dict(os.environ, JFFI_MERGE_PHASE="prepare"))
        if not merge_head.exists():
            return
    if not merge_head.exists():
        raise RuntimeError("There is no pending merge")
    target = merge_head.read_text("ascii").strip()
    if len(target.splitlines()) != 1:
        raise RuntimeError("Merge one branch at a time")
    tree = staged_tree(root)
    previous = None
    if args.resume:
        install_hooks(root)
    if args.resume and options.is_file():
        fields = options.read_text("ascii").split()
        if len(fields) == 3 and fields[:2] == [head, target] and fields[2] in MODES:
            previous = fields[2]
    try:
        version, number, mode = choose(*versioning.current(root), args, previous)
    except (MergeCancelled, EOFError, KeyboardInterrupt):
        # Never discard manually resolved conflicts or edits made while prompting.
        if (not args.resume and staged_tree(root) == tree and git(root, "rev-parse", "HEAD") == head
                and merge_head.read_text("ascii").strip() == target):
            subprocess.run(["git", "merge", "--abort"], cwd=root, check=True)
        raise
    files = versioning.update(root, version, number)
    if files:
        subprocess.run(["git", "add", "--", *files], cwd=root, check=True)
    # The version and number are already staged. Keep the delivery choice for a retry.
    options.write_text(f"{head} {target} {mode}\n", encoding="ascii")
    check(root, build_engine)
    if (git(root, "rev-parse", "HEAD") != head or git(root, "branch", "--show-current") != branch
            or merge_head.read_text("ascii").strip() != target):
        raise RuntimeError("The merge changed during testing. Review the checkout before continuing.")
    subject = f"Merge {target[:12]} into {branch}"
    message = f"{subject}\n\nJFFI v{version} B{number}\n{MODES[mode][1]}\n"
    subprocess.run(["git", "commit", "-F", "-"], cwd=root, input=message.encode("utf-8"),
                   env=dict(os.environ, JFFI_MERGE_PHASE="commit"), check=True)
    options.unlink(missing_ok=True)
    print(f"Merged locally. Push with git push origin {branch} when ready.")


def main(argv, root, build_engine):
    parser = argparse.ArgumentParser(prog="python jffi.py")
    modes = parser.add_subparsers(dest="command", required=True)
    modes.add_parser("check", help="Run all local suites on the staged changes")
    pr = modes.add_parser("check-pr", help="Check a prepared GitHub pull request locally and report its status")
    pr.add_argument("number", type=int, help="Reviewed pull request checked out on this computer")
    modes.add_parser("report-check", help="Report a tested local main or master commit already staged on GitHub")
    modes.add_parser("install-hooks", help="Require a passing test result for merges and release pushes")
    version_cmd = modes.add_parser("version", help="Show or update the version and build number")
    version_cmd.add_argument("change", nargs="?", help="keep, patch, minor, major or X.Y.Z")
    version_cmd.add_argument("--build", help="keep, next or a build number")
    command = modes.add_parser("merge", help="Choose a release and test the combined tree before committing")
    command.add_argument("branch", nargs="?")
    command.add_argument("--continue", dest="resume", action="store_true")
    command.add_argument("--release", choices=MODES, help="Omit to use the interactive template")
    command.add_argument("--version", help="keep, patch, minor, major or X.Y.Z")
    command.add_argument("--build", help="keep, next or a build number")
    args = parser.parse_args(argv)
    if args.command == "install-hooks":
        install_hooks(root)
    elif args.command == "version":
        version, number = versioning.current(root)
        if args.change or args.build:
            version, number = versioning.select(version, number, args.change or "keep", args.build or "keep")
            versioning.update(root, version, number)
        print(f"JFFI v{version} B{number}")
    elif args.command in ("check-pr", "report-check"):
        from scripts import github_merge

        if args.command == "check-pr":
            github_merge.check_pr(root, args.number, lambda: check(root, build_engine))
        else:
            github_merge.report_local(root, common(root) / "jffi-passed-tree")
    elif args.command == "check":
        check(root, build_engine)
    else:
        try:
            merge(root, args, build_engine)
        except (Exception, KeyboardInterrupt):
            if (Path(git(root, "rev-parse", "--absolute-git-dir")) / "MERGE_HEAD").exists():
                print("Stage fixes and run python jffi.py merge --continue, or use git merge --abort.", file=sys.stderr)
            raise
