"""Paired, warm filename queries against disposable JFFI and Everything 1.4 indexes."""

import argparse
from contextlib import contextmanager
import ctypes
import json
from pathlib import Path
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import uuid

import windows
import windows_fixture as fixture


# Everything 1.4 IPC v2, documented in ipc/everything_ipc.h in the voidtools SDK.
# Use the named instance's window directly. The SDK DLL targets the default instance.
FULL_PATH, NAME_ASC, QUERY2W = 4, 1, 18
REPLY = 0x4A46


class CopyData(ctypes.Structure):
    _fields_ = [("message", ctypes.c_size_t), ("size", ctypes.c_uint32), ("data", ctypes.c_void_p)]


def paths(reply, limit):
    total, length, offset, fields, order = struct.unpack_from("<5I", reply)
    if (length != min(total, limit) or offset or fields != FULL_PATH or order != NAME_ASC):
        raise ValueError("Unexpected Everything result count, fields or sort")
    found = []
    for i in range(length):
        _, pos = struct.unpack_from("<2I", reply, 20 + i * 8)
        size, = struct.unpack_from("<I", reply, pos)
        end = pos + 4 + 2 * size
        if pos < 20 + 8 * length or reply[end:end + 2] != b"\0\0":
            raise ValueError("Malformed Everything path")
        found.append(Path(reply[pos + 4:end].decode("utf-16-le")))
    return total, sorted(found)


@contextmanager
def client(target, instance):
    import win32con as con
    import win32event
    import win32gui as gui

    inbox = []

    def receive(hwnd, message, sender, param):
        packet = CopyData.from_address(param)
        if packet.message != REPLY or not 20 <= packet.size <= 16 * 1024 * 1024:
            return 0
        inbox.append(ctypes.string_at(packet.data, packet.size))
        return 1

    cls = gui.WNDCLASS()
    cls.lpszClassName = instance
    cls.lpfnWndProc = {con.WM_COPYDATA: receive}
    atom = gui.RegisterClass(cls)
    hwnd = gui.CreateWindow(atom, "", 0, 0, 0, 0, 0, -3, 0, 0, None)

    def query(term, limit=101):
        payload = struct.pack("<7I", hwnd, REPLY, 0, 0, limit, FULL_PATH, NAME_ASC)
        data = ctypes.create_string_buffer(payload + (term + "\0").encode("utf-16-le"))
        packet = CopyData(QUERY2W, len(data) - 1, ctypes.addressof(data))
        _, accepted = gui.SendMessageTimeout(
            target, con.WM_COPYDATA, hwnd, ctypes.addressof(packet), con.SMTO_ABORTIFHUNG, 5000
        )
        if not accepted:
            raise RuntimeError("Everything declined the query")
        deadline = time.monotonic() + 5
        while not inbox:
            gui.PumpWaitingMessages()
            if not inbox:
                if time.monotonic() > deadline:
                    raise TimeoutError("Everything did not reply")
                win32event.MsgWaitForMultipleObjects((), False, 100, con.QS_ALLINPUT)
        return paths(inbox.pop(), limit)

    try:
        yield query
    finally:
        gui.DestroyWindow(hwnd)
        gui.UnregisterClass(instance, 0)


@contextmanager
def everything(binary, folder, count):
    import win32con as con
    import win32gui as gui
    import win32process

    with tempfile.TemporaryDirectory(prefix="jffi-everything-") as temp:
        root = Path(temp)
        app = root / "Everything.exe"
        shutil.copyfile(binary, app)
        name = "JFFI" + uuid.uuid4().hex
        cfg = root / "isolated.ini"
        if "," in str(folder):
            raise ValueError("Choose a temporary directory without commas")
        cfg.write_text(
            "[Everything]\napp_data=0\nrun_as_admin=0\nindex_as_admin=0\nservice=0\n"
            "show_tray_icon=0\nrun_in_background=1\ncheck_for_updates_on_startup=0\n"
            "auto_include_fixed_volumes=0\nauto_include_removable_volumes=0\n"
            "auto_include_fixed_refs_volumes=0\nauto_include_removable_refs_volumes=0\n"
            f"folders={folder}\nfolder_monitor_changes=0\n", encoding="utf-8",
        )
        args = [app, "-instance", name, "-config", cfg, "-db", root / "index.db", "-startup"]
        process = subprocess.Popen(args, cwd=root, creationflags=subprocess.CREATE_NO_WINDOW)
        target = None
        try:
            deadline = time.monotonic() + 120
            while process.poll() is None and time.monotonic() < deadline:
                hwnd = gui.FindWindow(f"EVERYTHING_TASKBAR_NOTIFICATION_({name})", None)
                if hwnd and win32process.GetWindowThreadProcessId(hwnd)[1] == process.pid:
                    target = hwnd
                    if gui.SendMessageTimeout(hwnd, con.WM_USER, 401, 0, con.SMTO_ABORTIFHUNG, 5000)[1]:
                        break
                time.sleep(0.05)
            else:
                raise RuntimeError("Everything did not load the temporary database")
            version = ".".join(str(gui.SendMessage(target, con.WM_USER, i, 0)) for i in range(4))
            if not version.startswith("1.4."):
                raise RuntimeError("Use the regular x64 portable Everything 1.4 build")
            with client(target, name) as query:
                while query("file:", 0)[0] != count:
                    if time.monotonic() > deadline:
                        raise RuntimeError("Everything file count differs from the fixture")
                    time.sleep(0.1)
                yield version, query
        finally:
            if process.poll() is None:
                try:
                    if target and win32process.GetWindowThreadProcessId(target)[1] == process.pid:
                        gui.SendMessageTimeout(target, con.WM_USER, 4, 0, con.SMTO_ABORTIFHUNG, 5000)
                        process.wait(timeout=5)
                finally:
                    if process.poll() is None:
                        process.terminate()
                        process.wait(timeout=5)


def paired(readers, expected, rounds):
    """Exclude the first shuffled pass. Alternate the first reader for every term."""
    samples = []
    rng = random.Random(1219)
    for i in range(rounds + 1):
        for term in rng.sample(list(expected), len(expected)):
            pair = [0, 0]
            for index in ((0, 1) if i % 2 else (1, 0)):
                start = time.perf_counter_ns()
                total, matches = readers[index](term)
                pair[index] = time.perf_counter_ns() - start
                if total != len(expected[term]) or matches != expected[term]:
                    raise RuntimeError("A reader returned different paths or an incorrect count")
            if i:
                samples.append([term, *pair])
    return samples


def benchmark(binary, count, rounds):
    with tempfile.TemporaryDirectory(prefix="jffi-search-") as temp:
        folder = Path(temp) / "Search"
        fixture.create(folder)
        entries = windows.check_fixture(folder)
        extra = count - sum(1 for _ in fixture.files())
        if extra < 0:
            raise ValueError("The base fixture has 8,201 files")
        for i in range(extra):
            (folder / f"Set {1 + i % 8:02}" / f"Notes-{i:06}.txt").write_bytes(b"x")
        db = folder.parent / "index.sqlite"
        scan = windows.engine(db, "scan", folder)
        if scan["rootId"] != 1 or scan["skipped"] or scan["entries"] != entries + extra:
            raise RuntimeError("JFFI did not index the full fixture")
        expected = {key: fixture.expected(folder, term)
                    for term in fixture.TERMS for key in (term, term[2:])}
        with everything(binary, folder, count) as (version, query):
            with windows.worker([windows.ENGINE, "search-server", db]) as process:
                def jffi(term):
                    found = windows.jffi(process, folder, term)
                    return len(found), found

                samples = paired([jffi, query], expected, rounds)
        return {"files": count, "everything": version, "columns": ["term", "jffi_ns", "everything_ns"],
                "rounds": rounds, "samples": samples}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("everything", type=Path, help="Regular portable Everything.exe, x64, version 1.4")
    parser.add_argument("--files", type=int, default=100_000)
    parser.add_argument("--rounds", type=int, default=50)
    args = parser.parse_args()
    if sys.platform != "win32" or not windows.ENGINE.is_file():
        parser.error("Build JFFI on Windows with python jffi.py build first")
    if args.rounds < 2 or args.rounds % 2 or not args.everything.is_file() or args.files < 8201:
        parser.error("Provide Everything.exe, at least 8,201 files and a positive, even round count")
    print(json.dumps(benchmark(args.everything.resolve(), args.files, args.rounds)))
