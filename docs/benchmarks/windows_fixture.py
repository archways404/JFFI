"""Small, deterministic test tree shared by the Windows readers and app checks."""

import ctypes
from pathlib import Path

TERMS = (
    "ambercedar",
    "cobaltbay",
    "emberline",
    "ivorypine",
    "mapleleap",
    "quartzsun",
    "riverstone",
    "velvetmoon",
)
GROUPS = 8
FILES_PER_GROUP = 1024
COVERAGE_TERM = "foxprobe"
LOCATIONS = ("", "Projects/Spring", "Hidden", "Exports")


def files():
    for group in range(1, GROUPS + 1):
        parent = Path(f"Set {group:02}")
        for i in range(1, FILES_PER_GROUP + 1):
            if i <= 8:
                name = f"000{group}-{i:02}"
            elif i <= 8 + len(TERMS):
                name = f"{TERMS[i - 9]}-{group:02}"
            else:
                name = f"Document-{group:02}-{i:04}"
            yield parent / f"{name}.txt", b"x" * (i % 251 + 1)
    for code, folder in zip("ABCD", LOCATIONS):
        for number in (1, 2):
            yield Path("Coverage", folder, f"{COVERAGE_TERM}-{code}{number}.txt"), b"sample"
    yield Path("Coverage/.gitignore"), b"Exports/\n"


def create(folder):
    # Never populate an existing directory, even an empty one.
    folder.mkdir()
    for path, body in files():
        (folder / path.parent).mkdir(exist_ok=True, parents=True)
        (folder / path).write_bytes(body)
    hidden = str(folder / "Coverage/Hidden")
    if not ctypes.windll.kernel32.SetFileAttributesW(hidden, 2):  # FILE_ATTRIBUTE_HIDDEN
        raise ctypes.WinError()


def expected(folder, term):
    return sorted(folder / path for path, _ in files() if term in path.name.lower())
