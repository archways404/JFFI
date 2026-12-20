"""Decide eligibility, stage native packages and create a draft for the tested commit."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from scripts import github_merge, signing, versioning

BUILD = ROOT / "gpui/target/release"
TARGETS = {"windows-x64": "zip", "macos-arm64": "dmg", "source": "tar.gz"}
CHECKSUMS = "SHA256SUMS.txt"


def release_mode(event, ref, payload, sha, message):
    """Only return fixed job names. Commit flags can only reduce what CI will do."""
    message = message.lower()
    if ref not in ("refs/heads/main", "refs/heads/master"):
        return "skip"
    if any(flag in message for flag in ("[skip release]", "[no release]")):
        return "skip"
    if event == "push":
        if payload.get("deleted") is not False or payload.get("after") != sha:
            return "skip"
    elif event == "workflow_dispatch":
        requested = payload.get("inputs", {}).get("mode")
        if requested != "draft":
            return "package" if requested == "package" else "skip"
    else:
        return "skip"
    return "package" if "[package only]" in message else "draft"


def release_channel(event, payload, message):
    manual = event == "workflow_dispatch" and payload.get("inputs", {}).get("beta") in (True, "true")
    return "beta" if manual or "[beta]" in message.lower() else "stable"


def release_tag(sha, beta=False):
    return versioning.tag(*versioning.current(ROOT), sha, beta)


def require_file(path):
    if path.is_symlink() or not path.is_file() or not path.stat().st_size:
        raise ValueError(f"Expected a non-empty regular file at {path}")
    return path


def notices():
    return (ROOT / "LICENSE", ROOT / "THIRD_PARTY_NOTICES.md", BUILD / "THIRD_PARTY_NOTICES.txt")


def windows_zip(destination):
    with tempfile.TemporaryDirectory(dir=destination.parent) as temp:
        binaries = []
        for name in ("jffi.exe", "jffi-engine.exe"):
            binary = require_file(BUILD / name)
            with binary.open("rb") as source:
                # The PE signature is followed by the COFF machine type (AMD64).
                signature = source.read(2)
                source.seek(0x3C)
                source.seek(int.from_bytes(source.read(4), "little"))
                if signature != b"MZ" or source.read(6) != b"PE\x00\x00\x64\x86":
                    raise ValueError(f"Expected a Windows x64 executable at {binary}")
            binaries.append(shutil.copyfile(binary, Path(temp) / name))
        signing.windows(binaries)
        with zipfile.ZipFile(destination, "x", compression=zipfile.ZIP_DEFLATED) as archive:
            for file in (*binaries, *notices()):
                archive.write(require_file(file), file.name)
    with zipfile.ZipFile(destination) as archive:
        if archive.testzip() is not None:
            raise ValueError("Failed to verify Windows ZIP")


def macos_dmg(destination):
    # Keep the original signed build intact. Use the project's DMG creator and verifier.
    from jffi import mac_installer

    with tempfile.TemporaryDirectory(dir=destination.parent) as temp:
        bundle = Path(temp) / "JFFI.app"
        shutil.copytree(BUILD / bundle.name, bundle, symlinks=True)
        for name in ("jffi", "jffi-engine"):
            binary = require_file(bundle / "Contents/MacOS" / name)
            subprocess.run(["lipo", binary, "-verify_arch", "arm64"], check=True)
        for notice in notices():
            shutil.copyfile(require_file(notice), bundle / "Contents/Resources" / notice.name)
        signing.mac(bundle, destination, mac_installer)


def package_path(directory, tag, target):
    return directory / f"jffi-{target}" / f"JFFI-{tag}-{target}.{TARGETS[target]}"


def source_manifest(tree):
    files = {}
    for path in tree.rglob("*"):
        if path.is_file():
            with path.open("rb") as source:
                files[path.relative_to(tree).as_posix()] = hashlib.file_digest(source, "sha256").digest()
    return files


def verify_source(archive_path, tree, output):
    # Some Windows tar versions skip UTF-8 filenames in vendored crates.
    # Exercise the same extraction filter recommended in the release notes.
    expected = source_manifest(tree)
    with tarfile.open(archive_path, "r:gz") as archive:
        archive.extractall(output, filter="data")
    restored = output / tree.name
    if not expected or source_manifest(restored) != expected:
        raise ValueError("Source archive changed filenames or contents during extraction")
    print(f"Verified {len(expected)} source files after extraction")
    return restored


def source_package(directory, tag, sha):
    """Export the tested commit, then add offline copies of the locked source inputs."""
    from jffi import INDEXER, sqlite_source

    destination = package_path(directory, tag, "source")
    destination.parent.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir=directory) as temp:
        tree = Path(temp) / f"JFFI-{tag}"
        project = Path(temp) / "project.tar"
        subprocess.run(["git", "archive", "--format=tar", "-o", project, sha], cwd=ROOT, check=True)
        with tarfile.open(project) as archive:
            if "AGENTS.md" in archive.getnames():
                raise ValueError("Unexpected development instructions in source archive")
            archive.extractall(tree, filter="data")
        for path in ("LICENSE", "gpui/Cargo.lock", "jffi.py", "indexer/build.zig", "scripts/release.py"):
            require_file(tree / path)

        sqlite = sqlite_source()
        for file in ("sqlite3.c", "sqlite3.h"):
            target = tree / "indexer" / sqlite / file
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(require_file(INDEXER / sqlite / file), target)
        app = tree / "gpui"
        config = subprocess.check_output(
            ["cargo", "vendor", "--locked", "--versioned-dirs", "vendor"], cwd=app
        )
        (app / ".cargo").mkdir(exist_ok=True)
        with (app / ".cargo/config.toml").open("xb") as file:
            file.write(config)
        with tarfile.open(destination, "x:gz", compresslevel=5) as archive:
            archive.add(tree, arcname=tree.name)
        restored = verify_source(destination, tree, Path(temp) / "unpacked")
        # A fresh Cargo home prevents the runner's registry cache masking missing files.
        subprocess.run(
            ["cargo", "metadata", "--locked", "--offline", "--format-version=1"], cwd=restored / "gpui",
            env=dict(os.environ, CARGO_HOME=str(Path(temp) / "empty-cargo")),
            stdout=subprocess.DEVNULL, check=True,
        )
    print(require_file(destination))


def package(directory, tag):
    target, stage = {"win32": ("windows-x64", windows_zip), "darwin": ("macos-arm64", macos_dmg)}[sys.platform]
    destination = package_path(directory, tag, target)
    destination.parent.mkdir(parents=True)
    stage(destination)
    print(require_file(destination))


def release_assets(directory, tag):
    packages = [package_path(directory, tag, target) for target in TARGETS]
    sums = directory / CHECKSUMS
    with sums.open("x", encoding="ascii", newline="\n") as output:
        for path in packages:
            if path.parent.is_symlink() or list(path.parent.iterdir()) != [path]:
                raise ValueError(f"Unexpected package contents for {path.name}")
            with require_file(path).open("rb") as source:
                print(hashlib.file_digest(source, "sha256").hexdigest(), path.name, sep="  ", file=output)
    return [*packages, sums]


def create_draft(directory, tag, sha, *, beta=False):
    if os.environ.get("GITHUB_ACTIONS") != "true" or not os.environ.get("GH_TOKEN"):
        raise RuntimeError("Draft creation requires the Actions job token")
    assets = release_assets(directory, tag)
    repo = os.environ["GITHUB_REPOSITORY"]
    # The tag lookup endpoint omits drafts. Include all pages and fail closed on API errors.
    pages = json.loads(subprocess.check_output([
        "gh", "api", f"repos/{repo}/releases?per_page=100", "--paginate", "--slurp",
    ]))
    matches = [release for page in pages for release in page if release["tag_name"] == tag]
    if matches:
        if (len(matches) != 1 or matches[0]["target_commitish"] != sha
                or matches[0].get("prerelease", False) != beta):
            raise RuntimeError(f"Conflicting release for {tag}. Inspect it manually.")
        if matches[0]["draft"]:
            uploaded = {a["name"] for a in matches[0]["assets"] if a["state"] == "uploaded" and a["size"] > 0}
            if not all(path.name in uploaded for path in assets):
                raise RuntimeError(f"Incomplete draft for {tag}. Inspect it before retrying.")
        print(f"Release {tag} already exists. Leaving it unchanged.")
        return
    refs = json.loads(subprocess.check_output(["gh", "api", f"repos/{repo}/git/matching-refs/tags/{tag}"]))
    if any(ref["ref"] == f"refs/tags/{tag}" for ref in refs):
        raise RuntimeError(f"Tag {tag} already exists without a release. Inspect it manually.")

    notes = (
        f"[Source for this build](https://github.com/{repo}/tree/{sha})\n\n"
        "The source.tar.gz asset includes JFFI, its build scripts, the locked Rust crates and SQLite. "
        "On Windows, use Python 3.12+ to preserve Unicode filenames when extracting the source.\n\n"
        f"`python -I -m tarfile --filter data -e JFFI-{tag}-source.tar.gz`\n\n"
        "See docs/development.md in the archive for build instructions.\n\n"
        "On Windows x64, extract the ZIP and keep both executables together. "
        "On Apple Silicon Macs, drag JFFI into Applications. "
        f"[Signing and verification](https://github.com/{repo}/blob/{sha}/docs/signing.md)"
    )
    subprocess.run([
        "gh", "release", "create", tag, "--repo", repo, "--draft", "--target", sha,
        "--title", tag.replace("-b", ":b", 1), "--notes", notes, *(["--prerelease"] if beta else []), *assets,
    ], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["plan", "package", "source", "verify", "draft"])
    args = parser.parse_args()
    sha = os.environ["GITHUB_SHA"]
    if subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip() != sha:
        raise RuntimeError("The checkout does not match the workflow commit")
    # Read the complete message from Git. Never interpolate commit text into shell commands or outputs.
    message = subprocess.check_output(["git", "log", "-1", "--format=%B"], cwd=ROOT).decode("utf-8", "replace")
    payload = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())
    event, ref = os.environ["GITHUB_EVENT_NAME"], os.environ["GITHUB_REF"]
    mode = release_mode(event, ref, payload, sha, message)
    delivery = os.environ.get("JFFI_PR_DELIVERY", "")
    if args.command == "plan" and mode != "skip" and os.environ.get("GITHUB_ACTIONS") == "true":
        delivery = github_merge.merged_delivery(os.environ["GITHUB_REPOSITORY"], ref.split("/")[-1], sha)
    if delivery:
        # Only pass a fixed delivery option to packaging jobs, never PR text or credentials.
        message += "\n" + versioning.MODES[delivery][1]
        mode = release_mode(event, ref, payload, sha, message)
    channel = release_channel(event, payload, message)
    if args.command == "plan":
        with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
            print(f"mode={mode}", file=output)
            print(f"channel={channel}", file=output)
            print(f"delivery={delivery}", file=output)
        print(f"Release mode is {mode} ({channel})")
        return
    if mode == "skip" or (args.command == "draft" and mode != "draft"):
        raise RuntimeError(f"This event is ineligible for {args.command}")
    directory = Path(os.environ["RUNNER_TEMP"]) / "packages"
    tag = release_tag(sha, channel == "beta")
    if args.command == "package":
        package(directory, tag)
    elif args.command == "source":
        source_package(directory, tag, sha)
    elif args.command == "verify":
        sums = release_assets(directory, tag)[-1]
        print(sums.read_text(encoding="ascii"), end="")
    else:
        create_draft(directory, tag, sha, beta=channel == "beta")


if __name__ == "__main__":
    main()
