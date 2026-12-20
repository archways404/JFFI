"""Exercise observation and fixture checks without opening windows."""

from importlib.util import find_spec
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import windows_folders as folders
from windows_visible import first_complete


class NavigationFixture(unittest.TestCase):
    def test_sizes_and_distinct_label_crops(self):
        self.assertEqual([n for _, n in folders.FOLDERS], [100, 10_000, 50_000])
        names = set()
        for folder, count in folders.FOLDERS:
            files = [name for name, _ in folders.files(folder, count)]
            self.assertEqual(len(files), count)
            self.assertEqual(sorted(set(files)), files)
            names.update(files[:8])
        self.assertEqual(len(names), 24)

    def test_never_populates_an_existing_folder(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(folders, "FOLDERS", (("Test", 10),)):
            target = Path(temp) / "generated"
            folders.create(target)
            with self.assertRaises(FileExistsError):
                folders.create(target)
            self.assertEqual(sorted(f.name for f in (target / "Test").iterdir()),
                             [name for name, _ in folders.files("Test", 10)])


@unittest.skipUnless(find_spec("numpy"), "Only the capture analysis requires NumPy")
class VisibleLabels(unittest.TestCase):
    def setUp(self):
        import numpy as np

        self.reference = np.eye(8, dtype=np.uint8).reshape((8, 2, 4)) * 200
        self.frames = np.stack([self.reference] * 4)
        self.frames[0] = 0
        self.ns = np.array([-1000, 1000000, 2500000, 3000000], dtype=np.int64)

    def test_faint_partial_and_duplicate_results_do_not_count(self):
        self.frames[1] = self.reference // 2
        self.frames[2, 7] = self.reference[6]
        self.assertEqual(first_complete(self.ns, self.frames, self.reference), 3)
        self.frames[2, 7] = 0
        self.assertEqual(first_complete(self.ns, self.frames, self.reference), 3)

    def test_first_complete_frame_can_be_reordered(self):
        self.frames[1] = self.reference[::-1]
        self.assertEqual(first_complete(self.ns, self.frames, self.reference), 1)

    def test_bad_clock_stale_names_or_unfinished_list_are_rejected(self):
        for clock in (self.ns[::-1], self.ns[1:], self.ns + 2000):
            with self.assertRaises(ValueError):
                first_complete(clock, self.frames, self.reference)
        self.frames[0] = self.reference
        with self.assertRaises(ValueError):
            first_complete(self.ns, self.frames, self.reference)
        self.frames[0] = 0
        self.frames[-1, 3] = 0
        with self.assertRaises(ValueError):
            first_complete(self.ns, self.frames, self.reference)


if __name__ == "__main__":
    unittest.main()
