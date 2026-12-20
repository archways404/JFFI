"""Install the pinned native toolchains and share the Zig downloader with local builds."""

import hashlib
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
from pathlib import Path

APP = Path(__file__).resolve().parents[1] / "gpui"
ZIG = "0.17.1"
# https://ziglang.org/download/index.json
HOSTS = {
    ("win32", "amd64"): (
        "x86_64-pc-windows-msvc",
        f"zig-x86_64-windows-{ZIG}.zip",
        "b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e",
    ),
    ("darwin", "arm64"): (
        "aarch64-apple-darwin",
        f"zig-aarch64-macos-{ZIG}.tar.xz",
        "75f1bc7a1e9852f17ec9a0c1895f767c4ec56d46bc8a834920eece1d0359dd8d",
    ),
}


def install_zig(directory, filename, expected):
    archive = directory / filename
    url = f"https://ziglang.org/download/{ZIG}/{filename}"
    with urllib.request.urlopen(url, timeout=120) as response, archive.open("xb") as output:
        shutil.copyfileobj(response, output)
    with archive.open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != expected:
            raise RuntimeError(f"Zig checksum mismatch for {filename}")
    shutil.unpack_archive(archive, directory)
    binary = directory / filename.removesuffix(".zip").removesuffix(".tar.xz")
    zig = binary / ("zig.exe" if filename.endswith(".zip") else "zig")
    if subprocess.check_output([zig, "version"], text=True).strip() != ZIG:
        raise RuntimeError(f"Expected Zig {ZIG}")
    return binary


def main():
    host = sys.platform, platform.machine().lower()
    if host not in HOSTS:
        raise SystemExit(f"Unsupported runner {host}")
    rust_host, archive, checksum = HOSTS[host]
    directory = Path(tempfile.mkdtemp(prefix="zig-", dir=os.environ["RUNNER_TEMP"]))
    path = Path(os.environ["GITHUB_PATH"])

    # rustup reads the channel, profile and components from gpui/rust-toolchain.toml.
    os.environ.pop("RUSTUP_TOOLCHAIN", None)
    version = tomllib.loads((APP / "rust-toolchain.toml").read_text("utf-8"))["toolchain"]["channel"]
    subprocess.run(["rustup", "toolchain", "install", "--no-self-update"], cwd=APP, check=True)
    details = subprocess.check_output(["rustc", "-vV"], cwd=APP, text=True).splitlines()
    if f"release: {version}" not in details or f"host: {rust_host}" not in details:
        raise RuntimeError(f"Expected Rust {version} for {rust_host}, found {details}")

    zig_dir = install_zig(directory, archive, checksum)
    with path.open("a", encoding="utf-8") as output:
        print(zig_dir, file=output)
    print(f"Rust {version} ({rust_host}), Zig {ZIG}")


if __name__ == "__main__":
    main()
