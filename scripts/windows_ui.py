"""Send input to a particular test window and observe just that window (Windows 11)."""

from contextlib import contextmanager
import ctypes
from ctypes import wintypes as wt
import time


user = ctypes.WinDLL("user32", use_last_error=True)
user.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
user.GetWindowThreadProcessId.argtypes = (wt.HWND, ctypes.POINTER(wt.DWORD))
user.GetWindowTextW.argtypes = (wt.HWND, wt.LPWSTR, ctypes.c_int)
user.GetClassNameW.argtypes = (wt.HWND, wt.LPWSTR, ctypes.c_int)
user.GetAncestor.argtypes = (wt.HWND, wt.UINT)
user.GetAncestor.restype = wt.HWND
user.PostMessageW.argtypes = (wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)


def pid(hwnd):
    process = wt.DWORD()
    user.GetWindowThreadProcessId(hwnd, ctypes.byref(process))
    return process.value


def window_text(hwnd, function=user.GetWindowTextW):
    value = ctypes.create_unicode_buffer(1024)
    function(hwnd, value, len(value))
    return value.value


def window_class(hwnd):
    return window_text(hwnd, user.GetClassNameW)


def windows():
    result = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        if user.IsWindowVisible(wt.HWND(hwnd)):
            result.append(hwnd)
        return True

    if not user.EnumWindows(visit, 0):
        raise ctypes.WinError(ctypes.get_last_error())
    return result


class ThreadInfo(ctypes.Structure):
    _fields_ = [
        ("size", wt.DWORD), ("flags", wt.DWORD), ("active", wt.HWND),
        ("focus", wt.HWND), ("extra", wt.HWND * 4), ("caret", wt.RECT),
    ]


def focused_control(hwnd):
    info = ThreadInfo()
    info.size = ctypes.sizeof(info)
    thread = user.GetWindowThreadProcessId(hwnd, None)
    if not thread or not user.GetGUIThreadInfo(thread, ctypes.byref(info)):
        raise RuntimeError("Cannot identify the window's focused control")
    child = info.focus or hwnd
    if user.GetAncestor(child, 2) != hwnd or pid(child) != pid(hwnd):
        raise RuntimeError("Another window has focus on this thread")
    return child


def post(hwnd, message, value=0, param=0):
    if not user.PostMessageW(hwnd, message, value, param):
        raise ctypes.WinError(ctypes.get_last_error())


def press(hwnd, key):
    param = 1 | (user.MapVirtualKeyW(key, 0) << 16)
    if key in (35, 36, 37, 38, 39, 40, 46):
        param |= 1 << 24
    post(hwnd, 0x100, key, param)
    post(hwnd, 0x101, key, param | 0xC0000000)


def click(hwnd, x, y):
    pos = x | (y << 16)
    post(hwnd, 0x200, 0, pos)
    post(hwnd, 0x201, 1, pos)
    post(hwnd, 0x202, 0, pos)


@contextmanager
def observe(hwnd, receive):
    from windows_capture import WindowsCapture

    capture = WindowsCapture(
        window_hwnd=hwnd, cursor_capture=False, draw_border=False,
        secondary_window=False, minimum_update_interval=0,
    )

    @capture.event
    def on_frame_arrived(frame, capture_control):
        receive(time.perf_counter_ns(), frame.frame_buffer)

    @capture.event
    def on_closed():
        pass

    handle = capture.start_free_threaded()
    try:
        yield
    finally:
        handle.stop()
