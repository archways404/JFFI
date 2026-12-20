"""Time eight distinct filename labels from cropped Windows Graphics Capture frames.

The observer supplies the callback times relative to the action and eight green
channel strips per frame. Only this offline analysis needs NumPy. Neither window
images nor absolute timestamps are needed to regenerate the published charts.
"""

import argparse
from pathlib import Path


def match(frames, reference):
    """Return the weakest correlation per frame, allowing rows to change order."""
    import numpy as np

    if frames.ndim != 4 or frames.shape[1] != 8 or reference.shape != frames.shape[1:]:
        raise ValueError("Expected eight equal-sized label crops in every frame")
    if frames.dtype != np.uint8 or reference.dtype != np.uint8:
        raise ValueError("Expected one 8-bit intensity channel")

    def center(rows):
        pixels = rows.reshape(-1, 8, reference.shape[1] * reference.shape[2]).astype(np.float32)
        pixels -= pixels.mean(axis=2, keepdims=True)
        return pixels, np.linalg.norm(pixels, axis=2)

    labels, strength = center(reference)
    if np.any(np.ptp(reference, axis=(1, 2)) < 100):
        raise ValueError("Unreadable reference label")
    pixels, contrast = center(frames)
    scores = (pixels @ labels[0].T) / (np.maximum(contrast, 1)[:, :, None] * strength)
    best = scores.argmax(axis=2)
    complete = (np.sort(best, axis=1) == np.arange(8)).all(axis=1)
    legible = (contrast >= 0.65 * strength[0, best]).all(axis=1)
    return np.where(complete & legible, scores.max(axis=2).min(axis=1), 0)


def first_complete(ns, frames, reference):
    """Reject stale starting content, incomplete answers and invalid clocks."""
    import numpy as np

    if (ns.ndim != 1 or ns.dtype.kind != "i" or len(ns) != len(frames) or len(ns) < 2
            or ns[0] >= 0 or np.any(np.diff(ns) <= 0)):
        raise ValueError("Expected increasing callback times and a pre-action frame")
    scores = match(frames, reference)
    valid = scores >= 0.99
    if valid[ns <= 0].any() or not valid[-1]:
        raise ValueError("The names must appear after the action and match at the end")
    return round(int(ns[valid][0]) / 1e6, 4)


if __name__ == "__main__":
    import numpy as np

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="Visually verified warm-up capture (.npz)")
    parser.add_argument("captures", nargs="+", type=Path, help="Timed captures of the same task")
    args = parser.parse_args()
    with np.load(args.reference, allow_pickle=False) as warmup:
        reference = warmup["samples"][-1]
    for path in args.captures:
        with np.load(path, allow_pickle=False) as run:
            print(first_complete(run["ns"], run["samples"], reference))
