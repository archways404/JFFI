#!/usr/bin/env python3
"""Collect redistribution notices for a locked, native JFFI build. No network or compilation."""

import argparse
import html
import json
import re
import shutil
import subprocess
from pathlib import Path

APP = Path(__file__).resolve().parents[1] / "gpui"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
ROOT_NOTICE = re.compile(
    r"^(?:unlicen[cs]e|licen[cs]e|copyright|copying|authors|patents?|(?:third[-_]party[-_])?notices?)(?:[._-]|$)",
    re.IGNORECASE,
)
LICENSE_FILE = re.compile(r"^(?:unlicen[cs]e|licen[cs]e|copying)(?:[._-]|$)", re.IGNORECASE)

# Non-code assets and notices outside the package root. Require these even when
# an unrelated license exists at the root, so a packaging change forces review.
REQUIRED = {
    "gpui-kit-assets": ["LICENSE-LUCIDE"],
    "hayro-cmap": ["assets/LICENSE.txt"],
    "hayro-font": ["assets/LICENSE_FOXIT"],
    "hayro-interpret": ["assets/CGATS_LICENSE.txt", "assets/README.md"],
    "hayro-jpeg2000": ["assets/LICENSE.txt", "assets/README.md"],
    "regex-syntax": ["src/unicode_tables/LICENSE-UNICODE"],
    "tracing-core": ["src/spin/LICENSE"],
    "encoding_rs": ["LICENSE-WHATWG"],
    "brotli": ["LICENSE.BSD-3-Clause", "LICENSE.MIT"],
    "unicode-ident": ["LICENSE-UNICODE"],
    "rav1e": ["PATENTS"],
}

# Some workspace members publish no license file. These sibling packages
# carry the license of the same upstream project.
WORKSPACE_LICENSE = {
    ("alloc-stdlib", "0.2.4"): ("alloc-no-stdlib", "2.0.4"),
    ("rust-i18n-macro", "4.2.4"): ("rust-i18n", "4.2.4"),
    ("rust-i18n-support", "4.2.4"): ("rust-i18n", "4.2.4"),
}

# Use the Apache option for these packages whose crate archives omit the text.
APACHE_FALLBACK = {
    "accesskit", "accesskit_consumer", "accesskit_macos", "accesskit_windows",
    "dispatch2", "gpui-kit-assets", "lyon_geom", "lyon_path", "mac",
    "pathfinder_geometry", "pathfinder_simd", "profiling", "profiling-procmacros",
    "svg_fmt", "zune-inflate",
}

# Copyright lines from the upstream repositories or individual source files.
# Taffy d0ab9cf7 LICENSE, objc2 5237cbf0 LICENSE.txt and 7b1abfd7 LICENSE.md.
MIT_CREDITS = {
    "taffy": "Copyright (c) 2018 Visly Inc.\nCopyright (c) 2026 Taffy Authors",
    "seahash": "SeaHash authors per Cargo.toml: ticki and Tom Almeida",
    "gpui": "Microsoft Terminal text rendering\nCopyright (c) Microsoft Corporation. All rights reserved.",
    "gpui_platform_macos": "display-link (https://github.com/BrainiumLLC/display-link)",
    "color_quant": "Copyright (c) 2014 The Piston Developers",
    "sha1_smol": "Copyright (c) 2006-2009 Graydon Hoare\nCopyright (c) 2009-2013 Mozilla Foundation",
    "schemars": "regex-syntax\nCopyright (c) 2014 The Rust Project Developers",
}

# AccessKit omits LICENSE.chromium from its crates. Preserve the upstream
# notice plus the copyrights in the AccessKit source headers.
# https://github.com/AccessKit/accesskit/blob/a55d3e1a18bb9ef0e4bccc9083fb13c3e0ad8969/LICENSE.chromium
CHROMIUM = """Copyright 2015 The Chromium Authors. All rights reserved.
Copyright 2018 The Chromium Authors. All rights reserved.
Copyright 2021 The Chromium Authors. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * Neither the name of Google Inc. nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""


def read(path, encoding="utf-8-sig"):
    text = path.read_text(encoding=encoding).strip()
    if not text or "\0" in text:
        raise ValueError(f"Invalid notice text in {path}")
    return text


def rust_licenses(doc):
    # The minimal rustc distribution includes these files in share/doc/rust.
    mit = read(doc / "licenses/MIT.txt")
    return mit[mit.index("Permission is hereby granted"):], read(doc / "licenses/Apache-2.0.txt")


def crate_notices(package, roots, mit, apache):
    name, version = package["name"], package["version"]
    root = roots[name, version]
    files = {f.name for f in root.iterdir() if f.is_file() and ROOT_NOTICE.match(f.name)}
    has_license = any(
        LICENSE_FILE.match(f) and f not in {"LICENSE-LUCIDE", "LICENSE-THIRD-PARTY", "LICENSE-WHATWG"}
        for f in files
    )
    if package["license_file"]:
        license_file = (root / package["license_file"]).resolve().relative_to(root.resolve())
        files.add(license_file.as_posix())
        has_license = True
    files.update(REQUIRED.get(name, []))
    for file in sorted(files):
        # The locked rav1e patent grant contains Windows smart quotes.
        encoding = "cp1252" if (name, version, file) == ("rav1e", "0.8.1", "PATENTS") else "utf-8-sig"
        yield file, read(root / file, encoding)

    license_id = package["license"] or ""
    options = license_id.replace("/", " OR ").split(" OR ")
    if (name, version) in WORKSPACE_LICENSE:
        sibling = WORKSPACE_LICENSE[name, version]
        yield f"{sibling[0]} {sibling[1]} LICENSE", read(roots[sibling] / "LICENSE")
    elif name in APACHE_FALLBACK and "Apache-2.0" in options:
        yield "Apache-2.0", apache
    elif (name in {"objc-sys", "block2", "objc2"} or name.startswith("objc2-")) and "MIT" in options:
        credit = "Copyright (c) Steven Sheldon\nContributors include Mads Marquart."
        yield "objc2 MIT notice", credit + "\n\n" + mit
    elif not has_license and not (name in {"taffy", "seahash"} and license_id == "MIT"):
        raise ValueError(f"Review missing license text for {name} {version} ({license_id})")

    if name in MIT_CREDITS:
        yield "Additional MIT notice", MIT_CREDITS[name] + "\n\n" + mit
    if name == "accesskit":
        yield "Chromium portions of AccessKit", CHROMIUM
    if name in {"image", "futures-channel"}:
        file = "src/codecs/jpeg/transform.rs" if name == "image" else "src/mpsc/queue.rs"
        header, end, _ = read(root / file).partition("*/")
        if not header.startswith("/*") or not end or "copyright" not in header.lower():
            raise ValueError(f"Review license header in {name} {file}")
        yield file, header[2:].strip()
    if name == "libm":
        header = read(root / "src/math/exp2.rs").split("\n\n", 1)[0]
        if "David Schultz" not in header or "SUCH DAMAGE." not in header:
            raise ValueError("Review FreeBSD notices in libm")
        yield "src/math/exp2.rs and exp2f.rs", header


def generate(metadata, target, rust_doc, zig):
    root_id = metadata["resolve"]["root"]
    packages = [p for p in metadata["packages"] if p["id"] != root_id]
    packages.sort(key=lambda p: (p["name"], p["version"]))
    if not root_id or not packages:
        raise ValueError("Expected the locked JFFI dependency graph")
    for p in packages:
        if p["source"] != REGISTRY or not (p["license"] or p["license_file"]):
            raise ValueError(f"Review source and licensing of {p['name']} {p['version']}")
    roots = {(p["name"], p["version"]): Path(p["manifest_path"]).parent for p in packages}
    mit, apache = rust_licenses(rust_doc)
    texts = {}

    def reference(text):
        return f"[{texts.setdefault(text, len(texts) + 1)}]"

    lines = [
        f"JFFI third-party notices for {target}",
        "",
        "These components retain their own licenses. Numbers refer to the texts below.",
        "Cargo's target inventory includes build tools and optional packages that may be unused.",
        "Each crate links to its unmodified source. MPL-2.0 components are available there under MPL-2.0.",
        "",
        "The engine uses SQLite, dedicated to the public domain (https://sqlite.org/copyright.html).",
        "This software is based in part on the work of the Independent JPEG Group.",
        "GPUI Kit includes Lucide icons and icons derived from Feather.",
        "Hayro embeds PDFium's Foxit fonts, Adobe CMaps and color profiles.",
    ]
    lines += ["", f"Cargo packages ({len(packages)})", ""]
    for p in packages:
        name, version = p["name"], p["version"]
        lines.append(f"{name} {version}  ({p['license'] or 'see license file'})")
        lines.append(f"    https://static.crates.io/crates/{name}/{name}-{version}.crate")
        for label, text in crate_notices(p, roots, mit, apache):
            lines.append(f"    {reference(text)} {label}")

    lines += ["", "Runtime libraries", ""]
    lines.append(f"{reference(read(zig / 'LICENSE'))} Zig standard library and runtime")
    lines.append(f"{reference(read(zig / 'lib/libc/musl/COPYRIGHT'))} musl portions of the Zig runtime")
    if "-windows-" in target:
        lines.append(f"{reference(read(zig / 'lib/libc/mingw/COPYING'))} MinGW-w64 runtime")
    lines.append(f"{reference(apache)} Rust standard library (Apache-2.0 option)")
    for license_id in ("BSD-2-Clause", "LLVM-exception", "Unicode-3.0"):
        lines.append(f"{reference(read(rust_doc / 'licenses' / (license_id + '.txt')))} Rust {license_id}")

    lines += ["", "License and notice texts"]
    for text, number in texts.items():
        lines += ["", f"----- [{number}] -----", "", text]

    # rustc ships its own comprehensive list, including other targets. The
    # document is static HTML with escaped license text and visible source URLs.
    library = read(rust_doc / "COPYRIGHT-library.html")
    plain = html.unescape(re.sub(r"<[^>]+>", "", library.split("<body>")[-1]))
    lines += [
        "", "----- Rust standard library (all targets) -----", "",
        re.sub(r"\n\s*\n", "\n\n", plain).strip(),
    ]
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Rust target triple (default: rustc host)")
    parser.add_argument("--output", type=Path, default=APP / "target/release/THIRD_PARTY_NOTICES.txt")
    parser.add_argument("--zig-root", type=Path, help="Extracted Zig distribution (default: directory of zig)")
    args = parser.parse_args()
    zig = args.zig_root
    if zig is None:
        exe = shutil.which("zig")
        if not exe:
            parser.error("Put Zig on PATH or specify --zig-root")
        zig = Path(exe).resolve().parent
    target = args.target
    if not target:
        verbose = subprocess.check_output(["rustc", "-vV"], cwd=APP, text=True)
        target = next(line.split()[1] for line in verbose.splitlines() if line.startswith("host:"))
    rust = subprocess.check_output(["rustc", "--print", "sysroot"], cwd=APP, encoding="utf-8").strip()
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--format-version=1", "--filter-platform", target],
        cwd=APP,
    ))
    result = generate(metadata, target, Path(rust) / "share/doc/rust", zig)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes(result.encode("utf-8"))
    print(f"Wrote {args.output} for {target}")


if __name__ == "__main__":
    main()
