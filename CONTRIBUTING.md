# Contributing to JFFI

Start with the [user guide](docs/guide.md) or [troubleshooting](docs/troubleshooting.md).
Search existing issues before opening a bug, performance report or feature request.
Report security problems [privately](SECURITY.md).

## Reproduce safely

Use disposable sample files for anything that can move, rename or delete data.
The [isolated development profile](docs/development.md#isolated-development-profile)
lets you test without changing your usual preferences or index.
An isolated profile can still change real files. Keep paths, database files,
drive identifiers and personal information out of public reports.

## Prepare a change

1. Start a branch from the default branch and keep the change focused.
2. Follow the [build instructions](docs/development.md#build-and-test).
   Add a regression test when fixing a bug. Run `python jffi.py test` for the native suites.
3. For Rust edits, run `cargo fmt --check` in `gpui`. For Zig edits, check the
   changed files with `zig fmt --check`.
4. Stage your changes and run the complete local checks below. Keep raw
   benchmark measurements and their method together.
5. In your pull request, list the platforms, commands, results and any skips.
   The maintainer can apply your release choices from the PR template.

```sh
python -m pip install numpy
python jffi.py check
```

Use Python 3.11.4 or newer in a virtual environment. On macOS, use `python3` if
needed. See the [benchmark method](docs/benchmarks/comparison.md) and
[screenshot guide](docs/media.md) for reproducible examples.

## Merging

Maintainers run `python jffi.py install-hooks` once per clone. Review the incoming
changes, including build scripts, before running them. The
[local merge command](docs/releases.md#merge-locally) checks the combined files
before creating the merge commit on `main` or `master`.

For a [GitHub merge](docs/releases.md#merge-on-github), use **Actions → Prepare pull request**.
Check out the final PR commit and run `python jffi.py check-pr NUMBER` on your computer.
Wait for **JFFI / local tests** to pass before merging. Changes to the PR or base
require fresh preparation and testing.

Contributions to JFFI are licensed under [GPL-3.0-only](LICENSE). Keep third-party
credits intact and document any new dependencies or assets in the [notices](THIRD_PARTY_NOTICES.md).
