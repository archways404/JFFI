"""Read and update the version shared by both native builds and the release assets."""

import re
import tomllib

FILES = ("gpui/Cargo.toml", "gpui/Cargo.lock", "indexer/build.zig.zon", "gpui/BUILD_NUMBER")
NUMBER = r"(?:0|[1-9][0-9]{0,4})"
BADGE = "docs/badges/version.svg"
MODES = {
    "skip": ("Skip packaging", "[skip release]"),
    "package": ("Build stable packages only", "[package only]"),
    "draft": ("Build and draft a stable release", "[stable]"),
    "beta-package": ("Build beta packages only", "[package only] [beta]"),
    "beta": ("Build and draft a beta prerelease", "[beta]"),
}


def version_badge(version, number):
    label = f"v{version}"
    build = f"B{number}"
    left, right = 18 + 7 * len(label), 18 + 7 * len(build)
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{left+right}" height="22" role="img" aria-label="{label}, build {number}">
  <rect width="{left+right}" height="22" rx="5" fill="#252c38"/>
  <path d="M{left} 0h{right-5}q5 0 5 5v12q0 5-5 5H{left}Z" fill="#71dfc7"/>
  <g font-family="Verdana, sans-serif" font-size="11" text-anchor="middle">
    <text x="{left/2:g}" y="15" fill="white">{label}</text>
    <text x="{left+right/2:g}" y="15" font-weight="bold" fill="#122826">{build}</text>
  </g>
</svg>
"""


def parts(version):
    if not re.fullmatch(rf"{NUMBER}\.{NUMBER}\.{NUMBER}", version):
        raise ValueError("Use a numeric version such as 1.2.3")
    result = tuple(int(n) for n in version.split("."))
    if max(result) > 65535:
        raise ValueError("Each Windows version field must fit in 16 bits")
    return result


def build_number(value):
    if not re.fullmatch(r"[1-9][0-9]{0,3}", str(value)):
        raise ValueError("Choose a build from 1 to 9999 for the Mac bundle version")
    return int(value)


def current(root):
    manifest, lock, engine, number = (root / name for name in FILES)
    app = tomllib.loads(manifest.read_text("utf-8"))["package"]
    parts(app["version"])
    locked = tomllib.loads(lock.read_text("utf-8"))["package"]
    versions = [p["version"] for p in locked if p["name"] == app["name"] and "source" not in p]
    zig = re.findall(r'(?m)^\s*\.version\s*=\s*"([^"]+)"', engine.read_text("utf-8"))
    if versions != [app["version"]] or zig != versions:
        raise ValueError("The JFFI version must match in Cargo.toml, Cargo.lock and build.zig.zon")
    return app["version"], build_number(number.read_text("ascii").strip())


def select(version, number, change, build):
    major, minor, patch = parts(version)
    choices = {"keep": version, "patch": f"{major}.{minor}.{patch+1}",
               "minor": f"{major}.{minor+1}.0", "major": f"{major+1}.0.0"}
    chosen = choices.get(change, change)
    parts(chosen)
    return chosen, build_number({"keep": number, "next": number + 1}.get(build, build))


def update(root, version, number):
    """Edit only JFFI's own version fields, never transitive lockfile entries."""
    old, previous = current(root)
    parts(version)
    build_number(number)
    changed = {}
    if version != old:
        patterns = (
            r'(?m)(^\[package\]\r?\nname = "jffi"\r?\nversion = ")',
            r'(?m)(^\[\[package\]\]\r?\nname = "jffi"\r?\nversion = ")',
            r'(?m)(^\s*\.version\s*=\s*")',
        )
        for name, prefix in zip(FILES[:3], patterns):
            original = (root / name).read_bytes().decode("utf-8")
            text, count = re.subn(prefix + re.escape(old) + '"', rf'\g<1>{version}"', original)
            if count != 1:
                raise ValueError(f"Could not identify one JFFI version in {name}")
            changed[name] = text.encode("utf-8")
    if previous != number:
        changed[FILES[3]] = f"{number}\n".encode("ascii")
    badge = version_badge(version, number)
    if not (root / BADGE).is_file() or (root / BADGE).read_text("utf-8") != badge:
        (root / BADGE).parent.mkdir(exist_ok=True, parents=True)
        changed[BADGE] = badge.encode("utf-8")
    for name, data in changed.items():
        (root / name).write_bytes(data)
    if current(root) != (version, number):
        raise ValueError("Version update did not match the selection")
    return list(changed)


def label(version, number, sha, beta=False):
    parts(version)
    build_number(number)
    if not re.fullmatch(r"(?:[a-f0-9]{40}|[a-f0-9]{64})", sha):
        raise ValueError("Expected a full commit SHA")
    channel = "beta" if beta else ""
    return f"v{version}{channel}:b{number}.g{sha[:12]}"


def tag(version, number, sha, beta=False):
    # Git ref names and Windows filenames cannot contain a colon.
    return label(version, number, sha, beta).replace(":", "-")
