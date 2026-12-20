"""Test the notice generator without Cargo, Zig or a network connection."""

import json
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

import notices


class Notices(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.rust = self.root / "share/doc/rust"
        self.zig = self.root / "zig"
        for name in ("Apache-2.0", "BSD-2-Clause", "LLVM-exception", "Unicode-3.0"):
            self.write(self.rust / f"licenses/{name}.txt", name + " terms")
        self.write(self.rust / "licenses/MIT.txt", "MIT License\nPermission is hereby granted...")
        self.write(self.rust / "COPYRIGHT-library.html", "<body><pre>A &amp; B &lt;C&gt;</pre></body>")
        self.write(self.zig / "LICENSE", "Zig terms")
        self.write(self.zig / "lib/libc/musl/COPYRIGHT", "musl terms")
        self.write(self.zig / "lib/libc/mingw/COPYING", "MinGW terms")
        self.metadata = {"resolve": {"root": "app"}, "packages": [{"id": "app"}]}

    @staticmethod
    def write(path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode("utf-8"))

    def crate(self, name, license_id="MIT", version="1.0.0", license_file=None):
        directory = self.root / f"{name}-{version}"
        self.write(directory / "Cargo.toml", "private manifest")
        self.metadata["packages"].append({
            "name": name, "version": version, "source": notices.REGISTRY,
            "license": license_id, "license_file": license_file,
            "manifest_path": str(directory / "Cargo.toml"), "id": directory.name,
        })
        return directory

    def render(self, target="x86_64-pc-windows-msvc"):
        return notices.generate(self.metadata, target, self.rust, self.zig)

    def test_stable_deduplicated_text_without_machine_paths(self):
        self.write(self.crate("zeta") / "LICENSE", "same\r\nlicense\r\n")
        alpha = self.crate("alpha", None, license_file="legal/terms.txt")
        self.write(alpha / "legal/terms.txt", "same\nlicense")
        self.write(alpha / "NOTICES.md", "extra credit")
        output = self.render()
        self.metadata["packages"].reverse()
        self.assertEqual(self.render(), output)
        self.assertLess(output.index("alpha 1.0.0"), output.index("zeta 1.0.0"))
        self.assertEqual(output.count("same\nlicense"), 1)
        self.assertIn("extra credit", output)
        self.assertIn("A & B <C>", output)
        self.assertNotIn(str(self.root), output)
        self.assertNotIn("private manifest", output)

    def test_mpl_sources_and_platform_runtime(self):
        self.write(self.crate("option-ext", "MPL-2.0", "0.2.0") / "LICENSE.txt", "MPL text")
        windows = self.render()
        self.assertIn("https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate", windows)
        self.assertIn("MinGW terms", windows)
        self.assertNotIn("MinGW terms", self.render("aarch64-apple-darwin"))

    def test_published_source_links_match_the_lockfile(self):
        overview = (notices.APP.parent / "THIRD_PARTY_NOTICES.md").read_text("utf-8")
        lock = tomllib.loads((notices.APP / "Cargo.lock").read_text("utf-8"))
        for name in ("option-ext", "cbindgen"):
            versions = [p["version"] for p in lock["package"] if p["name"] == name]
            self.assertTrue(versions)
            for version in versions:
                self.assertIn(f"https://static.crates.io/crates/{name}/{name}-{version}.crate", overview)

    def test_asset_terms_are_required_independently_of_the_crate_license(self):
        fonts = self.crate("hayro-font", "Apache-2.0 OR MIT")
        self.write(fonts / "LICENSE-MIT", "font crate terms")
        with self.assertRaises(FileNotFoundError):
            self.render()
        self.write(fonts / "assets/LICENSE_FOXIT", "PDFium terms")
        icons = self.crate("gpui-kit-assets", "Apache-2.0")
        self.write(icons / "LICENSE-LUCIDE", "Lucide and Feather terms")
        output = self.render()
        for text in ("font crate terms", "PDFium terms", "Lucide and Feather terms", "Apache-2.0 terms"):
            self.assertIn(text, output)

    def test_preserve_non_utf8_patent_grant_and_source_header_only(self):
        rav1e = self.crate("rav1e", "BSD-2-Clause", "0.8.1")
        self.write(rav1e / "LICENSE", "BSD text")
        (rav1e / "PATENTS").write_bytes(b"grant for \x93implementation\x94")
        image = self.crate("image")
        self.write(image / "LICENSE", "image terms")
        self.write(image / "src/codecs/jpeg/transform.rs", "/* Copyright IJG */\nfn private_code() {}")
        output = self.render()
        self.assertIn("grant for \u201cimplementation\u201d", output)
        self.assertIn("Copyright IJG", output)
        self.assertNotIn("private_code", output)

    def test_workspace_license_and_upstream_supplements(self):
        self.write(self.crate("rust-i18n", version="4.2.4") / "LICENSE", "Longbridge notice")
        self.crate("rust-i18n-support", version="4.2.4")
        self.crate("accesskit", "MIT OR Apache-2.0")
        self.crate("taffy")
        output = self.render()
        self.assertIn("rust-i18n 4.2.4 LICENSE", output)
        self.assertEqual(output.count("Longbridge notice"), 1)
        self.assertIn("Chromium Authors", output)
        self.assertIn("Taffy Authors", output)

    def test_unknown_missing_or_empty_license_fails(self):
        package = self.crate("new-crate")
        self.write(package / "NOTICE", "Acknowledgments alone are insufficient")
        with self.assertRaisesRegex(ValueError, "missing license text for new-crate"):
            self.render()
        self.write(package / "LICENSE", " ")
        with self.assertRaisesRegex(ValueError, "Invalid notice"):
            self.render()

    def test_local_dependency_or_escaping_license_path_fails(self):
        self.crate("unsupported", None, license_file="../private.txt")
        self.write(self.root / "private.txt", "unrelated text")
        with self.assertRaises(ValueError):
            self.render()
        self.metadata["packages"][-1]["source"] = None
        with self.assertRaisesRegex(ValueError, "Review source"):
            self.render()

    def test_cli_uses_pinned_project_and_offline_target(self):
        self.write(self.crate("test") / "LICENSE", "test license")
        output = self.root / "stage/notices.txt"
        argv = ["notices.py", "--output", str(output), "--zig-root", str(self.zig)]
        with patch.object(sys, "argv", argv), patch("notices.subprocess.check_output") as run:
            run.side_effect = ["host: aarch64-apple-darwin\n", str(self.root), json.dumps(self.metadata)]
            notices.main()
        run.assert_called_with(
            ["cargo", "metadata", "--locked", "--offline", "--format-version=1",
             "--filter-platform", "aarch64-apple-darwin"],
            cwd=notices.APP,
        )
        self.assertEqual(output.read_bytes(), self.render("aarch64-apple-darwin").encode("utf-8"))


if __name__ == "__main__":
    unittest.main()
