"""Windows smoke test for an isolated Island process with Settings open and active.
Run with python source/tests/settings_window.py PID. Moves the pointer and minimizes Settings.
"""
import ctypes as c
from ctypes import wintypes as w
import sys
import time

user = c.WinDLL("user32", use_last_error=True)
user.SetProcessDpiAwarenessContext(c.c_void_p(-4))
user.WindowFromPoint.restype = w.HWND
user.GetAncestor.restype = w.HWND
user.GetForegroundWindow.restype = w.HWND
user.GetAncestor.argtypes = [w.HWND, w.UINT]
user.WindowFromPoint.argtypes = [w.POINT]


class TitleBar(c.Structure):
    _fields_ = [("size", w.DWORD), ("rect", w.RECT), ("state", w.DWORD * 6),
                ("buttons", w.RECT * 6)]


def wait(check, message, timeout=3):
    until = time.monotonic() + timeout
    while not check():
        if time.monotonic() > until:
            raise AssertionError(message)
        time.sleep(.025)


def at(x, y):
    return user.GetAncestor(user.WindowFromPoint(w.POINT(x, y)), 2)


def main(pid):
    windows = {}

    @c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    def collect(hwnd, _):
        owner = w.DWORD()
        user.GetWindowThreadProcessId(hwnd, c.byref(owner))
        if owner.value == pid:
            title = c.create_unicode_buffer(128)
            user.GetWindowTextW(hwnd, title, 128)
            windows[title.value] = hwnd
        return True

    user.EnumWindows(collect, 0)
    settings = windows["Island — Settings"]
    island = windows["Island"]
    wait(lambda: user.GetForegroundWindow() == settings, "Activate Island Settings first")
    bar = TitleBar()
    bar.size = c.sizeof(bar)
    assert user.SendMessageW(settings, 0x033F, 0, c.byref(bar))  # WM_GETTITLEBARINFOEX
    button = bar.buttons[2]
    x, y = (button.left + button.right) // 2, (button.top + button.bottom) // 2
    assert button.right > button.left and not user.IsIconic(settings)
    panel, area, cursor = w.RECT(), w.RECT(), w.POINT()
    user.GetWindowRect(island, c.byref(panel))
    user.GetWindowRect(settings, c.byref(area))
    user.GetCursorPos(c.byref(cursor))
    try:
        # Deliberately dwell beyond the default hover delay, then cross the expansion edge.
        user.SetCursorPos((panel.left + panel.right) // 2, panel.top + 20)
        time.sleep(.85)
        user.SetCursorPos(x, y)
        time.sleep(.55)
        assert user.GetForegroundWindow() == settings, "Settings lost foreground"
        assert at(x, y) == settings, f"Minimize intercepted by HWND {at(x,y)} (Island {island})"
        # Invoke the native minimize command without sending a click to an unrelated app.
        user.PostMessageW(settings, 0x0112, 0xF020, 0)
        wait(lambda: user.IsIconic(settings), "Settings did not minimize")
        for ratio in (.25, .5, .75):
            px = int(area.left + ratio * (area.right - area.left))
            py = (area.top + area.bottom) // 2
            user.SetCursorPos(px, py)
            wait(lambda: at(px, py) not in (settings, island), "Desktop still blocked")
        assert user.IsIconic(settings), "Settings restored unexpectedly"
        print("PASS Settings received the minimize target and released desktop input")
    finally:
        user.SetCursorPos(cursor.x, cursor.y)


if __name__ == "__main__":
    main(int(sys.argv[1]))
