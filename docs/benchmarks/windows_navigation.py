"""Time Enter to eight visible names in dedicated, already-open Navigation windows."""

import argparse
import json
from pathlib import Path
import random
import sys
import time

from windows_folders import COMPARISON
from windows_visible import first_complete, match


# Caption suffix, top-level and focused classes, row crop (left, center, step, width).
JFFI = (" — JFFI (Test profile)", "Zed::Window", "Zed::Window", (233, 197, 32, 214))
APPS = {
    "indexed": JFFI,
    "live": JFFI,
    "explorer": (" - File Explorer", "CabinetWClass", "DirectUIHWND", (307, 179, 28, 220)),
    "files": (" - Files", "WinUIDesktopWin32WindowClass", "InputSiteWindowClass", (317, 206, 36, 222)),
    "arke": (" - Arke", "ArkeWindow", "ArkeWindow", (303, 138, 32, 216)),
    "rustyfiles": (" - rustyfiles", "Zed::Window", "Zed::Window", (274, 183, 30, 216)),
}


def order(apps, rounds):
    rng = random.Random(1219)
    last = None
    sizes = list(range(1, len(COMPARISON)))
    for i in range(rounds):
        rng.shuffle(sizes)
        if last == sizes[0]:
            sizes.reverse()
        last = sizes[-1]
        for index in sizes:
            start = (i + index) % len(apps)
            yield index, apps[start:] + apps[:start]


def check(app, handle, process, folder, *, focus=True):
    suffix, top, child, _ = APPS[app]
    actual = ui.window_text(handle)
    expected = folder + suffix
    if app == "explorer" and actual.endswith("\\" + expected):
        actual = expected
    if (not process or ui.pid(handle) != process or actual != expected
            or ui.window_class(handle) != top or ui.user.IsIconic(handle)):
        raise RuntimeError(f"Expected a restored {app} test window showing {folder}")
    if not focus:
        return
    target = ui.focused_control(handle)
    if ui.window_class(target) != child:
        raise RuntimeError(f"Focus the {app} test window's file list")
    return target


def activate(handle):
    ui.user.GetForegroundWindow.restype = ui.wt.HWND
    if not ui.user.SetForegroundWindow(ui.wt.HWND(handle)):
        # Zero-distance mouse motion makes this interactive observer the last
        # input source. No cursor displacement, clicks or global keystrokes.
        ui.user.mouse_event(1, 0, 0, 0, 0)
        time.sleep(0.025)
        ui.user.SetForegroundWindow(ui.wt.HWND(handle))
    for _ in range(25):
        if ui.user.GetForegroundWindow() == handle:
            return
        time.sleep(0.02)
    raise RuntimeError("Could not activate the test window")


def capture(app, identity, index, wait, foreground=False):
    import numpy as np

    handle, process = identity
    x, y, step, width = APPS[app][3]
    samples = []
    times = []

    def frame(ns, pixels):
        rows = [pixels[c - 12:c + 12, x:x + width, 1] for c in range(y, y + 8 * step, step)]
        samples.append(np.stack(rows))
        times.append(ns)

    if foreground:
        # Consecutive workload blocks can end and start on the same window.
        for _ in range(60):
            if ui.window_text(handle).endswith("Navigation" + APPS[app][0]):
                break
            time.sleep(0.05)
        check(app, handle, process, "Navigation", focus=False)
        activate(handle)
        time.sleep(0.07)
    target = check(app, handle, process, "Navigation")
    ui.press(target, 36)  # Home
    for _ in range(index):
        ui.press(target, 40)  # Down
    time.sleep(0.07 if foreground else 0.13)
    with ui.observe(handle, frame):
        time.sleep(0.12 if foreground else 0.18)
        if not times:
            raise RuntimeError("Missing baseline capture")
        target = check(app, handle, process, "Navigation")
        if foreground and ui.user.GetForegroundWindow() != handle:
            raise RuntimeError("Lost focus before Enter")
        start = time.perf_counter_ns()
        ui.press(target, 13)  # Enter
        time.sleep(wait)
        if foreground and ui.user.GetForegroundWindow() != handle:
            raise RuntimeError("Lost focus during observation")
    target = check(app, handle, process, COMPARISON[index][0])
    ui.press(target, 8)  # Backspace
    if foreground:
        # Other windows take their turns while this one returns to the parent.
        # The next action still checks the caption, PID and focused control.
        time.sleep(0.10)
        return np.array(times, dtype=np.int64) - start, np.stack(samples)
    time.sleep(1.0 if app in ("explorer", "files") else 0.35)
    for _ in range(100):
        if ui.window_text(handle).endswith("Navigation" + APPS[app][0]):
            break
        time.sleep(0.05)
    check(app, handle, process, "Navigation")
    return np.array(times, dtype=np.int64) - start, np.stack(samples)


def measure(app, identity, index, out, warmup, extra, foreground=False):
    import numpy as np

    name, size = COMPARISON[index]
    print(app, size, end=" ", flush=True)
    ref = out / f"{app}-{name}.npz"
    delay = {"indexed": 0.35, "live": 0.6, "arke": 0.7, "rustyfiles": 0.7,
             "explorer": 1.6, "files": 1.8}
    if foreground:
        delay = {"indexed": 0.20, "live": 0.29, "arke": 0.30, "rustyfiles": 0.32,
                 "explorer": 1.35 if size >= 50000 else 0.72, "files": 1.1}
    ns, samples = capture(app, identity, index, delay[app] + extra, foreground)
    if warmup:
        from PIL import Image

        reference = samples[-1]
        first_complete(ns, samples, reference)
        np.savez_compressed(ref, ns=ns, samples=samples)
        Image.fromarray(reference.reshape(192, -1)).save(ref.with_suffix(".png"))
        print("reference", flush=True)
        return
    with np.load(ref, allow_pickle=False) as baseline:
        reference = baseline["samples"][-1]
    result = first_complete(ns, samples, reference)
    relaxed = round(int(ns[match(samples, reference) >= 0.95][0]) / 1e6, 4)
    print(result, relaxed, flush=True)
    return [result, relaxed]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="Local capture directory outside the checkout")
    parser.add_argument("--warmup", action="store_true", help="Save label crops for visual inspection")
    parser.add_argument("--rounds", type=int, default=24)
    parser.add_argument("--foreground", action="store_true", help="Switch focus to each test window")
    parser.add_argument("--extra-wait", type=float, default=0, help="Additional settling time in seconds")
    for app in APPS:
        parser.add_argument("--" + app, type=lambda s: int(s, 0), metavar="HWND")
    args = parser.parse_args()
    handles = {app: getattr(args, app) for app in APPS if getattr(args, app)}
    if not handles or len(set(handles.values())) != len(handles) or args.rounds < 1:
        parser.error("Pass distinct test window handles and a positive round count")
    if args.extra_wait < 0:
        parser.error("Extra wait cannot be negative")
    targets = {app: (h, ui.pid(h)) for app, h in handles.items()}
    for app, identity in targets.items():
        check(app, *identity, "Navigation", focus=not args.foreground)
    ui.user.GetForegroundWindow.restype = ui.wt.HWND
    previous = ui.user.GetForegroundWindow()
    previous_pid = ui.pid(previous)
    try:
        run(targets, args)
    finally:
        if (args.foreground and previous and ui.pid(previous) == previous_pid
                and ui.user.GetForegroundWindow() in handles.values()):
            activate(previous)


def run(targets, args):
    args.out.mkdir(parents=True, exist_ok=True)
    if args.warmup:
        for index in range(1, len(COMPARISON)):
            for app in targets:
                measure(app, targets[app], index, args.out, True, args.extra_wait, args.foreground)
        print("Inspect all eight labels in each PNG before starting the timed run.")
        return

    apps = list(targets)
    with (args.out / "trials.jsonl").open("x", encoding="utf-8") as log:
        for index, sequence in order(apps, args.rounds):
            values = {a: measure(a, targets[a], index, args.out, False, args.extra_wait, args.foreground)
                      for a in sequence}
            log.write(json.dumps([COMPARISON[index][1], sequence[0], *[values[a] for a in apps]]) + "\n")
            log.flush()


if __name__ == "__main__":
    if sys.platform != "win32":
        raise SystemExit("Run in a Windows desktop session")
    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
    import windows_ui as ui

    main()
