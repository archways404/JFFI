# JFFI releases

Choose the version, build and delivery [locally](#merge-locally) or [on GitHub](#merge-on-github). Both paths run the tests on your computer. The [release workflow](../.github/workflows/release.yml) packages selected builds and prepares drafts. A maintainer reviews and publishes each release.

## Merge locally

Use a recent Git, Python 3.11.4+ and the [native build prerequisites](development.md#build-and-test). In a virtual environment, set up each clone once. Substitute `python3` on macOS if needed.

```sh
python -m pip install numpy
python jffi.py install-hooks
```

Review the incoming changes, especially code that runs during builds and tests. Start from a clean checkout. Replace `feature/search` with the reviewed branch or commit and use `master` instead of `main` where applicable.

```sh
git switch main
git pull --ff-only
python jffi.py merge feature/search
```

The command stages a merge, even when Git could fast-forward. Choose delivery, version and build number, then confirm. The default skips packaging. The selected version files and README badge are staged before testing.

| Choice | Result after pushing | Default build |
| --- | --- | --- |
| 1 · `skip` | No packages or release | Keep |
| 2 · `package` | Temporary stable packages | Next |
| 3 · `draft` | Draft a stable release | Next |
| 4 · `beta-package` | Temporary beta packages | Next |
| 5 · `beta` | Draft a beta marked as a prerelease | Next |

The command runs `python jffi.py check` on the combined files. This includes the release and documentation tests, benchmark helpers, chart regeneration check, Zig tests, Python engine tests and Rust app tests. Windows builds the optimized engine for the reader tests. Platform-specific tests run on the relevant OS. The [opt-in macOS volume tests](development.md#build-and-test) mount disk images and are separate.

A failure leaves the merge uncommitted. Resolve conflicts or fix failures, stage the fixes with `git add` and run `python jffi.py merge --continue`. After a failed test run, the default choices reuse the staged version, build and previous delivery selection. To cancel a pending merge, use `git merge --abort`.

When the tests pass, the command creates the merge commit locally. Review it with `git show --stat`, then run `git push origin main`. You can also supply the choices directly. These examples are alternatives.

```sh
python jffi.py merge feature/search --release skip
python jffi.py merge feature/search --release package --build next
python jffi.py merge feature/search --release beta --version minor
python jffi.py merge feature/search --release draft --version 1.2.0 --build 42
```

### What the hooks cover

The [hooks](../scripts/verify-tree.sh) direct merges into `main` and `master` through the local template. A fast-forward pull from the matching upstream branch can still bring in existing commits. A push to either release branch requires the exact Git file tree that passed the last local check. The result stays in the Git directory. A changed tree or a failed check requires another run. For a direct change, stage all intended files, run `python jffi.py check`, commit and push. Keep unrelated files out of the checkout or ignore them locally.

Hooks apply to this clone and its linked worktrees. Reinstall hooks when their source changes. The installer preserves unrelated hooks and refuses to replace a custom hooks directory. Ordinary local checks stay on your machine. GitHub’s Merge button needs a [repository rule](#require-the-local-result-on-github) to block untested PRs.

## Merge on GitHub

Use the [manual preparation form](../.github/workflows/prepare.yml) on an open PR within the same repository. It requires a maintainer with write access. For contributions from forks, review the changes and bring them onto a branch you control first.

1. Update the PR branch with the latest `main` or `master`. Resolve any conflicts.
2. Open **Actions → Prepare pull request → Run workflow**. Select the target branch and enter the PR number.
3. Choose `skip`, `package`, `draft`, `beta-package` or `beta` from the [delivery table](#merge-locally). Choose a version and build number. Select `exact` to enter a value manually. Alternatively, select `from-template` to read all three choices from the [PR description](../.github/pull_request_template.md).
4. Click **Run workflow**. The workflow adds a commit to the topic branch with the chosen settings and any version file changes. Check the commit listed in the job summary. Preparation leaves the PR open.
5. Review the final code, including scripts, before running it. Install [GitHub CLI](https://cli.github.com/) and sign in with an account that can set commit statuses. Use the [local prerequisites](#merge-locally), including NumPy. In a clean clone, substitute your PR number below.

```sh
gh pr checkout 42
python jffi.py check-pr 42
```

6. Wait for **JFFI / local tests** to pass on that commit. In GitHub, select **Create a merge commit** or **Squash and merge**. Rebase merges and merge queues are unsupported because they can change the tested history.

For example, to draft a beta of the next minor version, select `beta`, `minor` and `auto`. From v1.0.0 B1 this prepares v1.1.0 B2. Version and build choices are relative to the target branch, so rerunning preparation against the same base does not increment twice. Auto keeps the build number when skipping and increments it for all packages and drafts.

The workflow reads only the five version files from the PR and runs the target branch’s preparation code. It never uses the PR’s build scripts. Editing the PR description later does not change a prepared release. If you change the options, update the PR or advance the base, prepare again and repeat the local check. The release workflow checks the tested commit, base, merged files and selected version before packaging.

### Require the local result on GitHub

In **Settings → Rules → Rulesets → New ruleset → Import a ruleset**, import [require-local-tests.json](require-local-tests.json). Review the targets, then save. This requires **JFFI / local tests** on `main` and `master` and requires PRs to be up to date. GitHub stores repository rules separately from the project files. Until you enable this rule, a user with write access can still merge through the web UI without a passing check.

`check-pr` sends GitHub the pending and final status, the PR number and OS for the prepared commit. Test output stays local. Restrict write and status permissions to trusted maintainers. If a run is interrupted, rerun it to replace a pending status.

**Local pushes with the rule enabled** also need a status on GitHub. After the local merge tests pass, stage the exact commit on an unused topic branch, report the existing result and push normally. Use a unique branch name for each staging push.

```sh
git push origin HEAD:refs/heads/tested/my-change
python jffi.py report-check
git push origin main
```

`report-check` only accepts a clean local `main` or `master` with matching tested files already present on GitHub. The staging push alone cannot package or release anything.

## Version and build number

| Build | App footer and release title | Git tag and filename component |
| --- | --- | --- |
| Development | `v1.0.0 B1 dev` | None |
| Stable | `v1.0.0:b1.g96715da19e0c` | `v1.0.0-b1.g96715da19e0c` |
| Beta | `v1.0.0beta:b1.g96715da19e0c` | `v1.0.0beta-b1.g96715da19e0c` |

- **Version** comes from [Cargo.toml](../gpui/Cargo.toml). Keep it, increment `patch` for fixes, `minor` for compatible features, `major` for breaking changes, or enter an exact `X.Y.Z`. The command also updates JFFI’s entry in the lockfile and the Zig manifest.
- **Build** comes from [BUILD_NUMBER](../gpui/BUILD_NUMBER). Choose `keep`, `next` or an integer from 1 to 9999. Prefer a new number for each distributed build, including the stable build after a beta. Windows uses the fourth file-version field and macOS uses `CFBundleVersion`.
- **Revision** is the first 12 hexadecimal characters of the final Git commit. The draft targets the full commit. Rebuilding the same commit with the same channel reuses the same tag. A hyphen replaces the colon in Git tags and filenames because Git and Windows forbid colons there.

Run `python jffi.py version` to see the current values. For a version-only change, use e.g. `python jffi.py version patch --build next` or `python jffi.py version 1.2.0 --build 42`. Review and stage the generated changes, then check and commit as usual.

## What runs on GitHub

Only pushes to `main` or `master` and manual dispatches on those branches can build packages. Pull requests, other branches, tag pushes and deletions produce no builds. No application or helper test suite runs in Actions.

For local merges and direct pushes, the final commit message controls delivery. GitHub merges use the prepared PR commit. A skip or package-only flag on the resulting commit can still restrict delivery. Flags are case-insensitive, including in the body. On a multi-commit push only the new tip counts.

| Commit message | Behavior |
| --- | --- |
| `[skip release]` or `[no release]` | Skip all packaging and drafts. Takes priority over the other flags. |
| `[package only]` | Build and verify temporary packages. Download the artifacts from Actions for seven days. |
| `[beta]` | Use beta binaries and tag. Any draft is marked as a prerelease. Combine with `[package only]` for temporary beta packages. |
| `[stable]` or no flags | Build stable packages and create a draft. |

Use **Actions → Build and draft releases → Run workflow** to request a package or draft for the current tip, optionally as a beta. Commit restrictions still apply. Re-run all jobs to retry an earlier build or refresh expired artifacts. A complete existing draft or published release is left alone. A conflicting tag or incomplete draft stops the job for manual inspection.

## Review before publishing

Each draft contains `JFFI-<tag>-windows-x64.zip`, `JFFI-<tag>-macos-arm64.dmg`, `JFFI-<tag>-source.tar.gz` and `SHA256SUMS.txt`.

1. Check the target commit, version, build and prerelease flag. Review the [signing status](signing.md) and state it in the notes.
2. [Verify the downloads](signing.md#verify-a-download) and open each package on its intended platform. The ZIP keeps both executables together. The disk image includes JFFI.app and an Applications shortcut.
3. Keep the corresponding source, [license](../LICENSE) and [notices](../THIRD_PARTY_NOTICES.md) alongside the binaries. The source asset includes the project, locked Rust crates and SQLite. Packaging checks [archive extraction](development.md#build-and-test) and resolves the dependencies with an empty offline Cargo cache. Both binary packages include the generated dependency notices.
4. Edit the release notes and publish manually from GitHub Releases when ready.

## New repository setup

Copy the project files, including hidden files such as `.github` and `.gitattributes`, into the new repository. Keep the lockfile and build number. Install hooks, stage the initial tree and run `python jffi.py check` before the first push. Use `[skip release]` for an import or `[package only]` for a packaging rehearsal.

Enable Issues and [private vulnerability reporting](https://docs.github.com/en/code-security/security-advisories/working-with-repository-security-advisories/configuring-private-vulnerability-reporting-for-a-repository). The [issue forms](../.github/ISSUE_TEMPLATE) and [reporting policy](../SECURITY.md) use the current repository.

Allow the pinned GitHub-owned actions. The preparation job needs `contents: write` to update the PR branch and the draft job needs it to create a draft. Both use the automatic `GITHUB_TOKEN`. Other jobs have read-only access. Keep both workflows on the default branch for manual runs. Review workflow changes before merging, especially when [enabling signing](signing.md#enable-release-signing). [Import the local test rule](#require-the-local-result-on-github) in each new repository.
