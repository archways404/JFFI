## What changed?

Describe the user-visible effect and link any related issue.

## How did you verify it?

List the platforms, commands and manual checks you ran. Mention any gaps.
For performance changes, include the workload, timing boundaries and a correctness check.
For visual changes, use sample files and hide personal information.

- [ ] I ran the relevant tests locally and listed any skips or failures above.

## Release options

Choose one option and edit the two values below. A maintainer can apply them
in **Actions → Prepare pull request → from-template** or use the form directly.

<!-- jffi-options -->
- [ ] Skip packaging
- [ ] Build stable packages only
- [ ] Build and draft a stable release
- [ ] Build beta packages only
- [ ] Build and draft a beta prerelease

- Version = keep
- Build = auto
<!-- /jffi-options -->

Use `keep`, `patch`, `minor`, `major` or `X.Y.Z` for Version and `auto`,
`keep`, `next` or a number for Build. Auto increments only for packages or drafts.

After preparation, review the final commit and run `python jffi.py check-pr NUMBER`
on its local checkout. Wait for **JFFI / local tests** to pass before merging.
See the [GitHub merge guide](../docs/releases.md#merge-on-github).

## Anything reviewers should watch for?

Call out changes to saved data, destructive operations, permissions or dependencies when relevant.
