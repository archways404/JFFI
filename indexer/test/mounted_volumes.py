"""Opt-in macOS integration test. Only use the two images this test creates."""

import plistlib
import subprocess
from contextlib import contextmanager
from pathlib import Path

from fixture import EngineTest, names


def hdiutil(*args):
    return subprocess.check_output(["hdiutil", *args], timeout=60, stderr=subprocess.PIPE)


class MountedVolumes(EngineTest):
    def create_image(self, name):
        image = self.base / f"{name}.dmg"
        hdiutil("create", "-size", "160m", "-fs", "APFS", "-volname", name, image)
        return image

    def mount_points(self, image):
        images = plistlib.loads(hdiutil("info", "-plist"))["images"]
        return [
            Path(device["mount-point"])
            for record in images
            if Path(record["image-path"]).resolve() == image
            for device in record["system-entities"]
            if device.get("mount-point")
        ]

    @contextmanager
    def mounted(self, image, slot):
        mount = Path("/Volumes") / f"{self.base.name}-{slot}"
        self.assertFalse(mount.exists() or mount.is_symlink())
        hdiutil("attach", "-noautoopen", "-mountpoint", mount, image)
        try:
            self.assertEqual(self.mount_points(image), [mount])
            (drive,) = [d for d in self.request("drives") if d["path"] == str(mount)]
            self.assertFalse(drive["startup"])
            self.assertTrue(drive["identity"])
            yield mount, drive["identity"]
        finally:
            # Never eject a different disk if the mount point changed hands.
            if self.mount_points(image) == [mount]:
                hdiutil("detach", mount)
            self.assertEqual(self.mount_points(image), [])

    def test_drive_changes_follow_the_volume_across_replacement_and_remount(self):
        first = self.create_image("Original")
        second = self.create_image("Replacement")
        with self.mounted(first, "work") as (path, original):
            folder = path / "Projects"
            folder.mkdir()
            (folder / "initial.txt").write_text("one")
            root = self.request("scan-drive", path, original, "--progress")["rootId"]
            self.assertEqual(names(self.search("initial.txt")), ["initial.txt"])
            worker, log = self.start_worker()
            self.wait_for(lambda: f"Synced root {root}:" in log(), "worker did not attach")
            (folder / "initial.txt").rename(folder / "renamed.txt")
            self.wait_for(
                lambda: self.search("renamed.txt") and not self.search("initial.txt"), "rename missed"
            )

        self.wait_for(lambda: self.request("roots")[0]["offline"], "drive did not go offline")
        self.assertEqual(self.search("renamed.txt"), [])
        self.assertEqual(self.search("renamed.txt", "--include-offline")[0]["rootId"], root)
        with self.mounted(second, "work") as (path, replacement):
            self.assertNotEqual(original, replacement)
            self.wait_for(
                lambda: any(d["identity"] == replacement for d in self.request("drive-prompts")),
                "replacement not offered",
            )
            self.reject("scan-drive", path, original, error="DriveUnavailable")
            self.assertEqual(len(self.request("roots")), 1)
            other = self.request("scan-drive", path, replacement)["rootId"]
            self.assertNotEqual(root, other)
            with self.mounted(first, "returned") as (new_path, returned):
                self.assertEqual(original, returned)
                self.wait_for(lambda: self.search("renamed.txt"), "reconnected disk not searchable")
                self.assertEqual(self.search("renamed.txt")[0]["rootId"], root)
                roots = {r["identity"]: r for r in self.request("roots")}
                self.assertEqual(roots[original]["path"], str(new_path))
                self.assertEqual(roots[replacement]["path"], str(path))
                Path(f"{self.db}.sync-paused").touch()
                self.assertEqual(worker.wait(timeout=10), 0)
