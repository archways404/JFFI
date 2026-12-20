#!/usr/bin/env python3
"""Build the native JFFI app and its host engine using the Python standard library."""

import argparse
import filecmp
import hashlib
import io
import json
import os
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
APP = ROOT / "gpui"
INDEXER = ROOT / "indexer"
SQLITE = "sqlite-amalgamation-3550000"
SHA3 = "d1ae05ff834bde94ce8d795034d3727ea12fae09711b96703539ba580b824214"
EXT = ".exe" if os.name == "nt" else ""


def ensure_zig():
    """Prefer a pinned installation. Keep a downloaded compiler private to the checkout."""
    binary = "zig" + EXT
    cached = INDEXER / ".deps" / "zig-0.17.1"
    if (cached / binary).is_file():
        os.environ["PATH"] = str(cached) + os.pathsep + os.environ.get("PATH", "")
        return
    if shutil.which("zig") and subprocess.check_output(["zig", "version"], text=True).strip() == "0.17.1":
        return
    if sys.version_info < (3, 11, 4):
        raise RuntimeError("Install Zig 0.17.1 on PATH or use Python 3.11.4+ to download it")
    from scripts.release_toolchains import HOSTS, install_zig

    host = sys.platform, platform.machine().lower()
    if host not in HOSTS:
        raise RuntimeError(f"Install Zig 0.17.1 on PATH for {host}")
    print("Downloading and verifying Zig 0.17.1 for this checkout", flush=True)
    cached.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cached.parent) as temp:
        _, filename, digest = HOSTS[host]
        compiler = install_zig(Path(temp), filename, digest)
        compiler.rename(cached)
    os.environ["PATH"] = str(cached) + os.pathsep + os.environ.get("PATH", "")


def build_revision():
    # A source archive may be extracted inside an unrelated Git checkout.
    if (ROOT / ".git").exists() and shutil.which("git"):
        result = subprocess.run(["git", "rev-parse", "--verify", "--quiet", "HEAD"], cwd=ROOT,
                                text=True, stdout=subprocess.PIPE)
        return result.stdout.strip()[:12] if result.returncode == 0 else ""
    match = re.fullmatch(r"JFFI-v[0-9.]+(?:-?beta)?-b[0-9]+[.-]g([0-9a-f]{12})", ROOT.name)
    return match[1] if match else ""


def sqlite_source():
    cache = INDEXER / ".deps"
    destination = cache / SQLITE
    files = ("sqlite3.c", "sqlite3.h")
    if not all((destination / name).is_file() for name in files):
        print("Downloading SQLite 3.55.0", file=sys.stderr)
        with urllib.request.urlopen(f"https://www.sqlite.org/2026/{SQLITE}.zip", timeout=60) as response:
            data = response.read()
        if hashlib.sha3_256(data).hexdigest() != SHA3:
            raise RuntimeError("SQLite source checksum mismatch")
        cache.mkdir(exist_ok=True)
        with zipfile.ZipFile(io.BytesIO(data)) as archive, tempfile.TemporaryDirectory(dir=cache) as tmp:
            for name in files:
                (Path(tmp) / name).write_bytes(archive.read(f"{SQLITE}/{name}"))
            destination.mkdir(exist_ok=True)
            for name in files:
                (Path(tmp) / name).replace(destination / name)
    return destination.relative_to(INDEXER)


def build_engine(release):
    ensure_zig()
    version = subprocess.check_output(["zig", "version"], text=True).strip()
    if version != "0.17.1":
        raise RuntimeError(f"Expected Zig 0.17.1, found {version}")
    arch = {"arm64": "aarch64", "aarch64": "aarch64", "amd64": "x86_64", "x86_64": "x86_64"}.get(
        platform.machine().lower()
    )
    system = {"darwin": "macos", "win32": "windows"}.get(sys.platform)
    if not system or not arch:
        raise RuntimeError(f"Unsupported development host {sys.platform} {platform.machine()}")
    output = INDEXER / "zig-out" / ("release" if release else "debug")
    args = [
        "zig",
        "build",
        f"-Dsqlite-source={sqlite_source()}",
        f"-Dtarget={arch}-{system}",
        "-Doptimize=" + ("ReleaseSafe" if release else "Debug"),
        "--prefix",
        output,
    ]
    if system == "macos":
        sdk = subprocess.check_output(["xcrun", "--show-sdk-path"], text=True).strip()
        args.append(f"-Dmacos-sdk={sdk}")
    subprocess.run(args, cwd=INDEXER, check=True)
    return output / ("jffi-engine" + EXT)


def stage_engine(engine, output):
    # A worker may still be running from the previous build.
    dest = output / engine.name
    if dest.exists() and filecmp.cmp(engine, dest, shallow=False):
        return
    pending = dest.with_suffix(f".new-{os.getpid()}")
    try:
        shutil.copy2(engine, pending)
        try:
            pending.replace(dest)
        except PermissionError:
            if os.name != "nt" or not dest.exists():
                raise
            old = dest.with_suffix(f".old-{os.getpid()}")
            dest.rename(old)
            try:
                pending.rename(dest)
            except OSError:
                old.rename(dest)
                raise
            try:
                old.unlink()
            except PermissionError:
                pass  # Still mapped by the worker.
    finally:
        pending.unlink(missing_ok=True)


def mac_icon(workspace, destination):
    """Build standard and Retina representations from the 1024 px master."""
    source = APP / "assets/icon.png"
    icons = workspace / "JFFI.iconset"
    icons.mkdir()
    rendered = {1024: source}
    for points in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            path = icons / f"icon_{points}x{points}{suffix}.png"
            pixels = points * scale
            if pixels in rendered:
                shutil.copyfile(rendered[pixels], path)
            else:
                subprocess.run(
                    ["sips", "-Z", str(pixels), source, "--out", path],
                    stdout=subprocess.DEVNULL,
                    check=True,
                )
                rendered[pixels] = path
    subprocess.run(["iconutil", "-c", "icns", icons, "-o", destination], check=True)


def mac_bundle(output, version, build):
    """Sign both executables with the same identity, falling back to ad hoc for local builds."""
    bundle = output / "JFFI.app"
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        staged = Path(tmp) / bundle.name
        contents = staged / "Contents"
        binaries = contents / "MacOS"
        resources = contents / "Resources"
        binaries.mkdir(parents=True)
        resources.mkdir()
        for name in ("jffi", "jffi-engine"):
            shutil.copy2(output / name, binaries / name)
        mac_icon(Path(tmp), resources / "JFFI.icns")
        (contents / "Info.plist").write_bytes(
            plistlib.dumps(
                {
                    "CFBundleExecutable": "jffi",
                    "CFBundleName": "JFFI",
                    "CFBundleDisplayName": "JFFI",
                    "CFBundleIconFile": "JFFI",
                    "CFBundleIdentifier": "com.archways404.jffi",
                    "CFBundlePackageType": "APPL",
                    "CFBundleVersion": build,
                    "CFBundleShortVersionString": version,
                    "NSHighResolutionCapable": True,
                    "NSDocumentsFolderUsageDescription": "Browse and index document names on drives you choose.",
                    "NSDesktopFolderUsageDescription": "Browse and index names on your desktop.",
                    "NSDownloadsFolderUsageDescription": "Browse and index names in Downloads.",
                    "NSRemovableVolumesUsageDescription": "Browse and index removable drives you choose.",
                }
            )
        )
        identity = os.environ.get("JFFI_CODESIGN_IDENTITY") or "-"
        sign = ["codesign", "--force", "--sign", identity]
        subprocess.run(
            [*sign, "--identifier", "com.archways404.jffi.engine", binaries / "jffi-engine"], check=True
        )
        subprocess.run([*sign, staged], check=True)
        subprocess.run(["codesign", "--verify", "--deep", "--strict", staged], check=True)
        previous = Path(tmp) / "previous.app"
        if bundle.exists():
            bundle.rename(previous)
        try:
            staged.rename(bundle)
        except OSError:
            if previous.exists():
                previous.rename(bundle)
            raise
    return bundle


def mac_installer(bundle):
    """Make a local drag-to-Applications disk image from the verified bundle."""
    image = bundle.with_suffix(".dmg")
    with tempfile.TemporaryDirectory(dir=bundle.parent) as tmp:
        contents = Path(tmp) / "install"
        contents.mkdir()
        shutil.copytree(bundle, contents / bundle.name, symlinks=True)
        (contents / "Applications").symlink_to("/Applications", target_is_directory=True)
        staged = Path(tmp) / image.name
        subprocess.run(
            [
                "hdiutil",
                "create",
                "-quiet",
                "-format",
                "UDZO",
                "-volname",
                bundle.stem,
                "-srcfolder",
                contents,
                staged,
            ],
            check=True,
        )
        subprocess.run(["hdiutil", "verify", "-quiet", staged], check=True)
        staged.replace(image)
    return image


def main():
    local = ("check", "check-pr", "report-check", "install-hooks", "merge", "version")
    if len(sys.argv) > 1 and sys.argv[1] in local:
        if sys.version_info < (3, 11, 4):
            raise RuntimeError("Use Python 3.11.4 or newer for the local release tools")
        from scripts.local_checks import main as local_main

        return local_main(sys.argv[1:], ROOT, build_engine)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = ["dev", "build", "test", "test-app", "test-engine", "engine", *local]
    if sys.platform == "darwin":
        commands.extend(["dmg", "test-volumes"])
    parser.add_argument("command", choices=commands)
    parser.add_argument("args", nargs=argparse.REMAINDER, help="Arguments for dev or engine")
    args = parser.parse_args()
    if args.args and args.command not in ("dev", "engine"):
        parser.error("Only dev and engine accept extra arguments")
    if args.command not in ("engine", "test-engine", "test-volumes") and not shutil.which("cargo"):
        raise RuntimeError("Install Rust with rustup and the platform build tools listed in docs/development.md")
    release = args.command in ("build", "dmg")
    engine = build_engine(release)
    if args.command == "engine":
        return subprocess.call([engine, *args.args])
    env = dict(os.environ, JFFI_TEST_ENGINE=str(engine))
    # Honor the project's rust-toolchain.toml even in a shell with a different default.
    env.pop("RUSTUP_TOOLCHAIN", None)
    if args.command.startswith("test"):
        env.pop("JFFI_TRACE", None)
    if args.command == "test-volumes":
        subprocess.run(
            [sys.executable, "-m", "unittest", "-v", "mounted_volumes"],
            cwd=INDEXER / "test",
            env=env,
            check=True,
        )
    if args.command in ("test", "test-engine"):
        for module in ("sync/usn.zig", "index/folder_cache.zig"):
            subprocess.run(["zig", "test", module], cwd=INDEXER, env=env, check=True)
        subprocess.run(
            [sys.executable, "-m", "unittest", "discover", "-s", "test", "-v"],
            cwd=INDEXER,
            env=env,
            check=True,
        )
    if args.command in ("test", "test-app"):
        subprocess.run(["cargo", "test", "--locked", "--", "--include-ignored"], cwd=APP, env=env, check=True)
    if args.command.startswith("test"):
        return 0
    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"], cwd=APP, env=env
        )
    )
    env["JFFI_COMMIT"] = build_revision()
    subprocess.run(
        ["cargo", "build", "--locked"] + (["--release"] if release else []), cwd=APP, env=env, check=True
    )
    output = Path(metadata["target_directory"]) / ("release" if release else "debug")
    stage_engine(engine, output)
    binary = output / ("jffi" + EXT)
    if not release:
        return subprocess.call([binary, *args.args], cwd=APP)
    if sys.platform == "darwin":
        binary = mac_bundle(output, metadata["packages"][0]["version"],
                            (APP / "BUILD_NUMBER").read_text("ascii").strip())
    print(binary)
    if args.command == "dmg":
        print(mac_installer(binary))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
    except (KeyboardInterrupt, EOFError):
        sys.exit("Cancelled.")
    except (OSError, RuntimeError, ValueError, zipfile.BadZipFile) as error:
        sys.exit(f"JFFI: {error}")
