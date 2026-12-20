"""Check public-facing files and demo cleanup without a desktop session."""

import os
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch

import media


ROOT = Path(__file__).resolve().parents[1]


class Publication(unittest.TestCase):
    def test_local_documentation_links_resolve_in_the_export(self):
        pages = [*ROOT.glob("*.md"), *(ROOT / "docs").rglob("*.md"), *(ROOT / ".github").rglob("*.md")]
        for page in pages:
            text = page.read_text(encoding="utf-8")
            for ref in re.findall(r'(?:\]\(|(?:href|src|srcset)=")([^)"\s]+)', text):
                target, _, fragment = ref.partition("#")
                if "://" in target:
                    continue
                with self.subTest(page=page.name, link=ref):
                    file = (page.parent / target).resolve() if target else page
                    self.assertTrue(file.is_relative_to(ROOT))
                    self.assertTrue(file.exists())
                    self.assertNotEqual(file, ROOT / "AGENTS.md")
                    if fragment and file.suffix == ".md":
                        body = file.read_text(encoding="utf-8")
                        headings = re.findall(r"^#+ (.+)$", body, re.MULTILINE)
                        anchors = {re.sub(r"[^\w -]", "", h.lower()).replace(" ", "-") for h in headings}
                        anchors.update(re.findall(r'(?:name|id)="([^"]+)"', body))
                        self.assertIn(fragment, anchors)

    def test_capture_is_animated_and_all_documented_stills_are_present(self):
        path = ROOT / "docs/screenshots"
        gif = (path / "windows-demo.gif").read_bytes()
        self.assertIn(gif[:6], (b"GIF87a", b"GIF89a"))
        self.assertGreaterEqual(gif.count(b"\x21\xf9\x04"), 5)
        self.assertIn(b"NETSCAPE2.0", gif)
        self.assertLess(len(gif), 5 * 1024 * 1024)
        for shot in ("gallery", "details", "search", "preview", "glass", "solid"):
            image = (path / f"windows-{shot}.webp").read_bytes()
            self.assertEqual(image[:4], b"RIFF")
            self.assertEqual(image[8:12], b"WEBP")
        self.assertNotEqual((path / "windows-glass.webp").read_bytes(),
                            (path / "windows-solid.webp").read_bytes())

    def test_unexpected_public_picture_path_is_rejected(self):
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, PUBLIC=temp):
            with self.assertRaises(RuntimeError), media.samples():
                self.fail("Unexpected path accepted")
            self.assertEqual(list(Path(temp).iterdir()), [])

    def test_demo_cannot_reuse_real_files_or_erase_changes(self):
        def generate(path):
            path.mkdir()
            (path / "dawn.jpg").write_bytes(b"sample")
            (path / "night.jpg").write_bytes(b"sample")

        with (tempfile.TemporaryDirectory() as temp, patch.object(media, "sample_art", create=True) as art,
              patch.object(media, "public_pictures", return_value=Path(temp))):
            art.populate.side_effect = generate
            previous = Path(temp) / "Tides"
            previous.mkdir()
            with self.assertRaises(FileExistsError), media.samples():
                self.fail("Reused an existing folder")
            previous.rmdir()
            with media.samples() as folder:
                self.assertEqual((folder / "dawn.jpg").read_bytes(), b"sample")
                (folder / "night.jpg").write_bytes(b"edit")
                (folder / "addition.txt").write_bytes(b"new")
            self.assertFalse((folder / "dawn.jpg").exists())
            self.assertEqual((folder / "night.jpg").read_bytes(), b"edit")
            self.assertEqual((folder / "addition.txt").read_bytes(), b"new")
