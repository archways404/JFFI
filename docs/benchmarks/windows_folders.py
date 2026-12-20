"""Generate flat folders with known contents for the Windows navigation benchmarks."""

import argparse
from pathlib import Path


FOLDERS = (("Letters", 100), ("Projects", 10_000), ("Records", 50_000))
COMPARISON = (FOLDERS[0], ("Notes", 1000), *FOLDERS[1:], ("Reports", 100_000))
LABELS = ("Agenda", "Bicycle", "Cost sheet", "Draft", "Estimate", "Figures", "Guide", "Handbook")


def files(folder, count):
    """Keep the first eight names visually distinct, including across folders."""
    for i in range(1, count + 1):
        label = LABELS[i - 1] if i <= len(LABELS) else "Document"
        yield f"{i:05} {label} {folder}.txt", b"x" * (i % 251 + 1)


def create(root, folders=None):
    if folders is None:
        folders = FOLDERS
    # Refuse to mix generated files with existing content.
    root.mkdir()
    for folder, count in folders:
        target = root / folder
        target.mkdir()
        for name, body in files(folder, count):
            with (target / name).open("xb") as stream:
                stream.write(body)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="New folder on a local disk")
    parser.add_argument("--comparison", action="store_true", help="Include 1k and 100k folders")
    args = parser.parse_args()
    create(args.directory, COMPARISON if args.comparison else FOLDERS)
