"""The file dialog in a real at-terminal: see TESTING.md, "In at-terminal".

    python terminal_test.py <empty test folder> <tmux server> <test-trigger.exe> <hook dll> [file|cancel]

test-trigger loads the hook DLL into itself (no injector, so nothing else on the desktop
is hooked), shows a window of its own, takes the foreground as a click on File > Open
leaves it, and opens the file dialog in <test folder>. This finds the picker's window
in the server's `system` session, and reads, while it is open:

- which window each client shows (at-terminal's should be the picker's);
- which program has the foreground (at-terminal);

then picks take-1.wav (or presses Ctrl+C), and reads again after: each client back on the
window it showed before, the picker's window gone, and test-trigger in front with the
path.

On a throwaway server (any name but `at`), it starts an offscreen at-terminal attached to
the server's `system` session (`at-terminal --offscreen`, window-shot's mode: a window
off every monitor, never activated, outside at-terminal's single instance) and ends it
after. Run that way on a hidden desktop, it checks the client's switch and return with a
real at-terminal and touches nothing of his; a hidden desktop has no foreground, so the
foreground lines read 0 there. Against the live `at` server it uses the open at-terminal,
moves it and the foreground, and so runs only on a PC nobody is at (where-nelson). The
report is <test folder>\\terminal.json; it ends itself after 60 seconds.
"""
import ctypes
import json
import os
import pathlib
import subprocess
import sys
import threading
import time
from ctypes import wintypes

TMUX = r"C:\Program Files\at-home\tmux\current\tmux.exe"
TERMINAL = r"C:\Program Files\at-home\at-terminal\current\at-terminal.exe"

folder, server, trigger, hook = sys.argv[1:5]
which = sys.argv[5] if len(sys.argv) > 5 else "file"

user32 = ctypes.WinDLL("user32")
kernel32 = ctypes.WinDLL("kernel32")
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetForegroundWindow.restype = wintypes.HWND
kernel32.OpenProcess.restype = wintypes.HANDLE
kernel32.QueryFullProcessImageNameW.argtypes = [wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)]


def tmux(*args):
    out = subprocess.run([TMUX, "-L", server, *args], capture_output=True, encoding="utf-8", errors="replace")
    return out.stdout


def clients():
    rows = tmux("list-clients", "-F", "#{client_name} #{session_name}:#{window_id}")
    return dict(r.split(" ", 1) for r in rows.splitlines() if " " in r)


def picker_windows():
    rows = tmux("list-windows", "-t", "system", "-F", "#{window_id}\t#{window_name}")
    return [r.split("\t")[0] for r in rows.splitlines() if "\tpick: " in r]


def foreground():
    pid = wintypes.DWORD()
    user32.GetWindowThreadProcessId(user32.GetForegroundWindow(), ctypes.byref(pid))
    h = kernel32.OpenProcess(0x1000, False, pid.value)  # PROCESS_QUERY_LIMITED_INFORMATION
    if not h:
        return f"pid {pid.value}"
    buf = ctypes.create_unicode_buffer(1024)
    n = wintypes.DWORD(1024)
    kernel32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(n))
    kernel32.CloseHandle(h)
    return pathlib.Path(buf.value).name


def until(test, seconds):
    end = time.time() + seconds
    while time.time() < end:
        v = test()
        if v:
            return v
        time.sleep(0.05)
    return None


root = pathlib.Path(folder)
root.mkdir(parents=True, exist_ok=True)
(root / "take-1.wav").write_text("a")
# The hook goes to the server this test reads, and no other.
env = dict(os.environ, FZT_PICKER_TMUX_SOCKET=server)
terminal = None
if server != "at":
    terminal = subprocess.Popen([TERMINAL, "--offscreen", "-3000,-3000,1200,700", TMUX, "-L", server, "attach", "-t", "system"])
    until(lambda: clients(), 10)
    # Named as at-terminal, so the hook finds the offscreen one's client; in a folder
    # that isn't there, so a start the hook should never reach starts nothing.
    env["FZT_PICKER_TERMINAL"] = r"C:\nonexistent\at-terminal.exe"
report = {"before": clients()}
before = picker_windows()
app = subprocess.Popen([trigger, "--hook", hook, "--owner", "--start-dir", str(root)],
                       stdout=subprocess.PIPE, encoding="utf-8", errors="replace", env=env)


def end_terminal():
    if terminal is not None:
        terminal.kill()


def give_up():
    end_terminal()
    app.kill()
    (root / "terminal.json").write_text(json.dumps(dict(report, error="gave up after 60 s"), indent=1))
    os._exit(9)


threading.Timer(60, give_up).start()
try:
    window = until(lambda: next((w for w in picker_windows() if w not in before), None), 10)
    report["picker window"] = window
    if window:
        until(lambda: tmux("capture-pane", "-p", "-t", window).strip(), 5)
        time.sleep(0.5)
        report["during"] = clients()
        report["foreground during"] = foreground()
        report["screen"] = tmux("capture-pane", "-p", "-t", window).splitlines()[:8]
        if which == "cancel":
            tmux("send-keys", "-t", window, "C-c")
        else:
            tmux("send-keys", "-t", window, "-l", "take")
            time.sleep(0.4)
            tmux("send-keys", "-t", window, "Enter")
        report["window closed"] = until(lambda: window not in picker_windows(), 5) is not None
    out, _ = app.communicate(timeout=10)
    report["after"] = clients()
    report["test-trigger"] = [l for l in out.splitlines() if "foreground" in l or "selected" in l or "cancelled" in l]
except Exception as e:
    import traceback
    report["error"] = traceback.format_exc()
    app.kill()
end_terminal()
(root / "terminal.json").write_text(json.dumps(report, indent=1))
os._exit(0)
