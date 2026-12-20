"""Capture the real JFFI window with sample files, a generated backdrop and no desktop pixels."""

import argparse
from contextlib import contextmanager
import ctypes
from ctypes import wintypes as wt
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "gpui/target/release/jffi.exe"
OUT = ROOT / "docs/screenshots"
WIDTH, HEIGHT = 1222, 886
MARGIN = 40


def wait_for(predicate, message, timeout=15):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        result = predicate()
        if result:
            return result
        time.sleep(0.05)
    raise RuntimeError(message)


class Demo:
    def __init__(self, process):
        self.process = process
        self.hwnd = wait_for(
            lambda: next((h for h in ui.windows() if ui.pid(h) == process.pid
                          and ui.window_text(h) == "Tides — JFFI (Test profile)"), None),
            "No isolated Tides window appeared. Rebuild JFFI and try again.",
        )
        user = ui.user
        if user.GetDpiForWindow(self.hwnd) != 96:
            raise RuntimeError("These controls are calibrated for 100% Windows scaling")
        # No global input or desktop capture. Keep the demo behind the user's windows.
        if not user.SetWindowPos(wt.HWND(self.hwnd), wt.HWND(1), 60, 60, WIDTH + 14, HEIGHT + 7, 0x50):
            raise ctypes.WinError(ctypes.get_last_error())
        time.sleep(0.75)

    def verify(self):
        labels = ("Tides", "Settings", "c", "co", "coa", "coas", "coast")
        if (self.process.poll() is not None or ui.pid(self.hwnd) != self.process.pid
                or ui.window_text(self.hwnd) not in {f"{s} — JFFI (Test profile)" for s in labels}
                or ui.user.IsIconic(self.hwnd)):
            raise RuntimeError("The demo window was closed, minimized or replaced")

    def click(self, x, y):
        self.verify()
        ui.click(self.hwnd, x - 1, y - 1)

    def press(self, key):
        self.verify()
        ui.press(self.hwnd, key)

    def char(self, char):
        self.verify()
        ui.post(self.hwnd, 0x102, ord(char), 1)

    def frame(self, delay=0.36, *, preview=False):
        time.sleep(delay)
        self.verify()
        latest = []

        def accept(ns, bgra):
            latest[:] = [bgra.copy()]

        with ui.observe(self.hwnd, accept):
            wait_for(lambda: latest, "No window capture available", timeout=4)
            time.sleep(0.08)
        self.verify()
        frame = latest[0]
        if frame.shape != (HEIGHT, WIDTH, 4):
            raise RuntimeError(f"Unexpected frame size {frame.shape}. Check the display and DPI.")
        # With one indexed folder and Drives collapsed this area must be empty.
        # Fail closed if a layout change could put local volume names on screen.
        if np.ptp(frame[510:736, 18:55 if preview else 166, 1]) > 12:
            raise RuntimeError("The drive area is not empty. Refusing to export.")
        return frame

    def select(self, x, y):
        self.click(x, y)
        time.sleep(0.15)
        ui.post(self.hwnd, 0x200, 0, 810 | (140 << 16))  # Keep tooltips off the artwork.


def public_pictures():
    public = Path(os.environ["PUBLIC"]) / "Pictures"
    if (not public.is_absolute() or public.parts[1:] != ("Users", "Public", "Pictures")
            or public.resolve() != public or not public.is_dir()):
        raise RuntimeError("Expected the standard Windows Public Pictures folder")
    return public


@contextmanager
def samples():
    # The inspector prints the path. Only put generated art in Public Pictures
    # and keep the disposable index, settings and captures elsewhere.
    folder = public_pictures() / "Tides"
    with tempfile.TemporaryDirectory(prefix="jffi-art-") as temp:
        art = Path(temp) / "Tides"
        sample_art.populate(art)
        folder.mkdir()  # Never reuse, index or clean up an existing folder.
        original = folder.stat()
        created = []
        try:
            for image in art.iterdir():
                target = folder / image.name
                with target.open("xb") as output:
                    output.write(image.read_bytes())
                created.append(target)
            yield folder
        finally:
            if folder.exists() and os.path.samestat(original, folder.stat()):
                for path in created:
                    if (path.is_file() and not path.is_symlink()
                            and path.read_bytes() == (art / path.name).read_bytes()):
                        path.unlink()
                if not any(folder.iterdir()):
                    folder.rmdir()


@contextmanager
def isolated(app, folder):
    info = subprocess.STARTUPINFO()
    info.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    info.wShowWindow = 4
    process = subprocess.Popen(
        [app, "--benchmark-folder", folder, "--hide-drives"],
        creationflags=subprocess.CREATE_NO_WINDOW, startupinfo=info, stdin=subprocess.DEVNULL,
    )
    try:
        yield Demo(process)
    finally:
        if process.poll() is None:
            for h in ui.windows():
                if ui.pid(h) == process.pid and ui.window_text(h).endswith(" — JFFI (Test profile)"):
                    ui.post(h, 0x10)
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.terminate()
                process.wait(timeout=5)


def wallpaper():
    size = (WIDTH + 2 * MARGIN, HEIGHT + 2 * MARGIN)
    art = sample_art.coast(1, size)
    # Display the captured premultiplied alpha over synthetic scenery. A margin
    # shows the unblurred illustration outside the app, never the real desktop.
    blurred = art.filter(ImageFilter.GaussianBlur(24))
    shadow = Image.new("L", size)
    ImageDraw.Draw(shadow).rounded_rectangle(
        (MARGIN, MARGIN + 10, MARGIN + WIDTH, MARGIN + HEIGHT + 10), radius=13, fill=140
    )
    black = Image.new("RGB", size)
    base = Image.composite(black, art, shadow.filter(ImageFilter.GaussianBlur(16)))
    return base, np.asarray(blurred)[MARGIN:-MARGIN, MARGIN:-MARGIN].astype(np.uint16)


def compose(frame, backdrop, *, transparent=True):
    base, blurred = backdrop
    alpha = frame[:, :, 3:4]
    coverage = np.mean(alpha[10:-10, 10:-10] < 250)
    if (transparent and coverage < 0.20) or (not transparent and coverage > 0.01):
        raise RuntimeError("Frosted glass state did not match the requested capture")
    rgb = frame[:, :, 2::-1].astype(np.uint16)
    pixels = rgb + (blurred * (255 - alpha) + 127) // 255
    result = base.copy()
    result.paste(Image.fromarray(np.minimum(pixels, 255).astype("uint8")), (MARGIN, MARGIN))
    return result


def animate(frames, output):
    images = []
    durations = []
    for frame, ms in frames:
        image = frame.copy()
        image.thumbnail((920, 740), Image.Resampling.LANCZOS)
        images.append(image.quantize(256, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE))
        durations.append(ms)
    images[0].save(output, save_all=True, append_images=images[1:], loop=0,
                   duration=durations, disposal=1, optimize=True)


def capture(demo):
    backdrop = wallpaper()
    demo.frame()  # Confirm geometry and privacy before the first click.
    demo.click(58, 838)  # Settings → Appearance
    time.sleep(0.5)
    demo.click(254, 278)  # Mint
    time.sleep(0.35)
    demo.click(830, 398)  # Clear, 38% transparency
    glass = compose(demo.frame(0.55), backdrop)
    demo.click(220, 64)  # Back
    time.sleep(0.35)
    demo.click(947, 21)  # Gallery
    gallery = compose(demo.frame(1.2), backdrop)
    demo.click(1013, 21)  # Details
    time.sleep(0.55)
    demo.select(420, 211)  # Blue harbour
    detail = compose(demo.frame(0.6), backdrop)
    demo.press(32)  # Space
    preview = compose(demo.frame(0.7, preview=True), backdrop)
    demo.press(27)
    time.sleep(0.5)
    demo.click(540, 20)
    time.sleep(0.4)
    frames = [(gallery, 1200), (detail, 1500), (preview, 1500), (detail, 550)]
    for i, char in enumerate("coast", 1):
        demo.char(char)
        wait_for(lambda: ui.window_text(demo.hwnd) == "coast"[:i] + " — JFFI (Test profile)",
                 "Search did not show the expected term", timeout=3)
        frames.append((compose(demo.frame(0.25), backdrop), 220 if i < 5 else 800))
    demo.select(720, 210)  # Midnight coast
    search = compose(demo.frame(0.6), backdrop)
    frames.append((search, 1800))
    demo.click(58, 838)
    time.sleep(0.6)
    demo.click(932, 322)  # Frosted glass off
    solid = compose(demo.frame(0.6), backdrop, transparent=False)
    return {"gallery": gallery, "details": detail, "preview": preview, "search": search,
            "glass": glass, "solid": solid}, frames


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=OUT)
    parser.add_argument("--app", type=Path, default=APP, help="Local JFFI build with its engine alongside")
    parser.add_argument("--stills-only", action="store_true")
    args = parser.parse_args()
    app = args.app.resolve()
    if not app.is_file() or not app.with_name("jffi-engine.exe").is_file():
        parser.error("Build the app and engine with python jffi.py build")
    with samples() as folder, isolated(app, folder) as demo:
        photos, frames = capture(demo)
    args.out.mkdir(parents=True, exist_ok=True)
    for name, image in photos.items():
        image.save(args.out / f"windows-{name}.webp", lossless=True, method=6)
    if not args.stills_only:
        animate(frames, args.out / "windows-demo.gif")
    print(f"Review the generated media in {args.out} before sharing.")


if __name__ == "__main__":
    if sys.platform != "win32":
        raise SystemExit("Capture requires Windows 11")
    import numpy as np
    from PIL import Image, ImageDraw, ImageFilter

    import sample_art
    import windows_ui as ui

    main()
