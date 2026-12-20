"""Small, deterministic set of original coastal illustrations for the JFFI demo."""

from math import sin, tau
from pathlib import Path
import random

import numpy as np
from PIL import Image, ImageDraw


# Zenith, horizon, sun, distant and near land, water.
PALETTES = (
    "354578 ffae82 fff7ce c57476 292955 99617d",
    "0578a2 9ddeca fff9cb 349b9e 042f54 087999",
    "151847 e68898 fff7da 90487a 221538 674380",
    "ad443e ffb76f ffe3a1 cf6036 471b38 c75e53",
    "137c84 fce8b3 fff5d0 69ad9b 123d53 328b89",
    "2d3f72 d7dae1 fff2dc 799cbd 14294a 4f759c",
)
TITLES = (
    "Alpine dawn", "Blue harbour", "Cape lights", "Coast at dusk", "Coastal path",
    "Fog bank", "Golden coast", "High tide", "Island crossing", "Last ferry",
    "Lighthouse", "Midnight coast", "North channel", "Open water", "Quiet bay",
    "Red cliffs", "Sheltered cove", "Silver coast", "Still morning", "Western reef",
)


def gradient(size, colors):
    """Interpolate palette stops vertically in RGB."""
    width, height = size
    shades = np.array([list(bytes.fromhex(c)) for c in colors])
    steps = np.linspace(0, 1, len(shades))
    rows = np.linspace(0, 1, height)
    bands = np.column_stack([np.interp(rows, steps, channel) for channel in shades.T])
    return Image.fromarray(bands.astype("uint8")[:, None, :]).resize((width, height))


def coast(index, size=(1440, 960)):
    rng = random.Random(976 + index)
    width, height = size
    palette = (0, 1, 2, 3, 4, 5, 3, 4, 0, 1, 5, 2, 4, 1, 0, 3, 2, 5, 4, 1)[index]
    sky, light, sun, far, near, sea = PALETTES[palette].split()
    image = gradient(size, [sky, light, sky])
    draw = ImageDraw.Draw(image, "RGBA")
    cx = rng.uniform(0.31, 0.72) * width
    cy = rng.uniform(0.24, 0.49) * height
    radius = rng.uniform(0.072, 0.142) * height
    horizon = int(0.62 * height)
    if palette in (2, 5):
        for _ in range(85):
            x, y = rng.randrange(width), rng.randrange(int(height * 0.35))
            draw.ellipse((x, y, x + 2, y + 2), fill="#ffffff85")
    for scale, alpha in ((1.85, "0b"), (1.42, "16"), (1.16, "18"), (1, "ff")):
        r = scale * radius
        draw.ellipse((cx - r, cy - r, cx + r, cy + r), fill="#" + sun + alpha)
    for _ in range(12):
        y = rng.uniform(0.23, 0.55) * height
        x = rng.uniform(-0.2, 1) * width
        draw.ellipse((x, y, x + rng.uniform(0.07, 0.25) * width, y + rng.uniform(2, 9)), fill="#" + sun + "2c")

    water = gradient((width, height - horizon), [light, sea, near])
    image.paste(water, (0, horizon))
    for _ in range(430):
        t = rng.random()
        y = horizon + int(t * (height - horizon))
        shimmer = rng.random() < 0.6
        x = rng.gauss(cx, (0.025 + 0.135 * t) * width) if shimmer else rng.uniform(0, width)
        length = rng.uniform(4, 25) * (1 + t * 1.8)
        draw.line((x - length, y, x + length, y), fill="#" + sun + ("8c" if shimmer else "34"), width=2)

    # Overlapping silhouettes descend to the water on alternating shores.
    for layer in range(5):
        phase = rng.random() * tau
        shore = horizon + int((layer * 0.046 - 0.022) * height)
        side = (index + layer) % 2
        span = width * (1.15 - layer * 0.18 + rng.uniform(-0.07, 0.07))
        tint = tuple(round(a + (b - a) * layer / 4) for a, b in zip(bytes.fromhex(far), bytes.fromhex(near)))
        ridge = []
        for x in range(0, int(span) + 1, 2):
            u = x / span
            shape = 0.31 + 0.12 * sin(u * 7 + phase) + 0.035 * sin(u * 24)
            y = shore - height * (1 - u)**0.78 * (shape + rng.random() * 0.005)
            if layer >= 3 and rng.random() < 0.12 and u < 0.85:
                y -= rng.uniform(0, 0.025) * height
            ridge.append((x if side else width - x, y))
        edge = 0 if side else width
        draw.polygon([*ridge, (ridge[-1][0], shore), (edge, shore)], fill=tint)
        draw.polygon([(x, shore + (shore - y) * 0.36) for x, y in ridge] + [(edge, shore)],
                     fill=(*tint, 118))

    if index % 3 != 0:
        x = width * (0.46 if index % 2 else 0.56)
        y = height * 0.81
        h = height * rng.uniform(0.062, 0.115)
        draw.polygon([(x - 0.38 * h, y), (x + 0.4 * h, y), (x + 0.27 * h, y + 0.1 * h),
                      (x - 0.25 * h, y + 0.1 * h)], fill="#" + near)
        draw.polygon([(x, y - h), (x, y - 5), (x - h * 0.39, y - 5)], fill="#" + sun)
        draw.polygon([(x + 6, y - h * 0.8), (x + 6, y - 5), (x + h * 0.39, y - 5)], fill="#" + light)
    for _ in range(3 + index % 4):
        x, y = rng.uniform(0.17, 0.82) * width, rng.uniform(0.12, 0.34) * height
        r = rng.uniform(5, 16)
        draw.line((x-r, y-0.18*r, x, y+0.24*r, x+0.6*r, y-0.25*r, x+r, y-0.35*r),
                  fill="#" + near + "b0", width=3)
    return image


def populate(folder: Path):
    folder.mkdir()
    for i, title in enumerate(TITLES):
        image = coast(i)
        image.save(folder / (title + ".jpg"), quality=92, optimize=True, subsampling=0)


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="New folder to create")
    populate(parser.parse_args().folder)
