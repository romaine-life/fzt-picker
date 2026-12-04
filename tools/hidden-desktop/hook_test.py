"""Test the whole dialog path through the COM hook. Runs on a hidden desktop: see TESTING.md.

    python hook_test.py <empty test folder> <scenario> <test-trigger.exe> <tmux server> [<injector folder>]

Scenarios:

- file, folder: walk to the test folder and pick take-1.wav, or sub;
- cancel: Escape up to the drive roots and once more;
- closed: the picker's window is closed (kill-window), with no answer;
- owner: the app (test-trigger) ends while the picker is open;
- twice: two dialogs on one thread, the file then the folder.

It starts the injector (the installed one unless given another folder) and
test-trigger.exe, which opens the system file dialog. The hook opens the picker as
a window in the `system` session of <tmux server>, a throwaway server this script
never starts or ends, and this drives that window with send-keys. test-trigger's
output says what came back. With no at-terminal on the throwaway server, the hook
asks the server to start one; FZT_PICKER_TERMINAL names where.exe for that, which
prints a line and ends. The injector's hook reaches only this desktop, and only the
injector started here is stopped. The folder must be outside AppData, and the
process ends itself after 60 seconds.
"""
import json
import os
import pathlib
import subprocess
import sys
import threading
import time

INSTALLED = r"C:\Program Files\at-home\fzt-picker\current"
TMUX = r"C:\Program Files\at-home\tmux\current\tmux.exe"

folder, which, trigger, server = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
injector_dir = sys.argv[5] if len(sys.argv) > 5 else INSTALLED


def tmux(*args):
    out = subprocess.run([TMUX, "-L", server, *args], capture_output=True, encoding="utf-8", errors="replace")
    return out.stdout


def picker_windows():
    """The picker's windows in `system`: (window id, pane id)."""
    rows = tmux("list-windows", "-t", "system", "-F", "#{window_id} #{pane_id} #{window_name}")
    return [r.split(" ")[:2] for r in rows.splitlines() if r.split(" ", 2)[2:] and r.split(" ", 2)[2].startswith("pick: ")]


def wait_for_picker(app, before):
    for _ in range(200):
        new = [w for w in picker_windows() if w[0] not in before]
        if new:
            # Let it draw its first frame before keys arrive.
            for _ in range(50):
                if tmux("capture-pane", "-p", "-t", new[0][1]).strip():
                    break
                time.sleep(0.05)
            time.sleep(0.3)
            return new[0]
        if app.poll() is not None:
            return None
        time.sleep(0.05)
    return None


def keys(pane, *names):
    for name in names:
        tmux("send-keys", "-t", pane, name)
        time.sleep(0.25)


def text(pane, s):
    tmux("send-keys", "-t", pane, "-l", s)
    time.sleep(0.3)


def walk_and_pick(pane, name):
    # The dialog opens in the app's start folder, the user folder for test-trigger: go
    # up to the drive roots with Left, then walk down by name, as a person would.
    keys(pane, *["Left"] * (len(pathlib.Path.home().parts) + 1))
    for step in steps:
        text(pane, step)
        keys(pane, "Right")
    text(pane, name)
    keys(pane, "Enter")


def gone(window):
    for _ in range(100):
        if window not in [w[0] for w in picker_windows()]:
            return True
        time.sleep(0.05)
    return False


root = pathlib.Path(folder)
(root / "sub").mkdir(parents=True, exist_ok=True)
(root / "take-1.wav").write_text("a")
steps = [root.drive] + list(root.parts[1:])

# A lock scope of its own, so his running injector's one-copy lock doesn't refuse this one.
injector = subprocess.Popen([os.path.join(injector_dir, "fzt-picker.exe")],
                            env=dict(os.environ, ONE_COPY_SCOPE=f"hook-test-{os.getpid()}"))
children = [injector]


def give_up():
    for child in children:
        child.kill()
    os._exit(9)


threading.Timer(60, give_up).start()
report = {}
try:
    time.sleep(1.5)
    env = dict(os.environ, FZT_PICKER_TMUX_SOCKET=server,
               FZT_PICKER_TERMINAL=r"C:\Windows\System32\where.exe")
    args = [trigger]
    if which == "folder":
        args.append("--folders")
    if which == "twice":
        args += ["--repeat", "2", "--gap-ms", "500"]
    app = subprocess.Popen(args, stdout=subprocess.PIPE, text=True, env=env)
    children.append(app)
    before = [w[0] for w in picker_windows()]
    shown = wait_for_picker(app, before)
    report["picker shown"] = shown is not None
    if shown:
        window, pane = shown
        report["title"] = tmux("capture-pane", "-p", "-t", pane).splitlines()[0].strip()
        if which == "cancel":
            for _ in range(len(pathlib.Path.home().parts) + 2):
                if window not in [w[0] for w in picker_windows()]:
                    break
                keys(pane, "Escape")
        elif which == "closed":
            tmux("kill-window", "-t", window)
        elif which == "owner":
            app.kill()
        elif which == "twice":
            walk_and_pick(pane, "take")
            second = wait_for_picker(app, before + [window])
            report["second shown"] = second is not None
            if second:
                walk_and_pick(second[1], "take")
        else:
            walk_and_pick(pane, "take" if which == "file" else "sub")
        report["window closed"] = gone(window)
    out, _ = app.communicate(timeout=10)
    lines = [l for l in out.strip().splitlines() if "selected" in l or "cancelled" in l]
    report["test-trigger"] = lines
    report["exit"] = app.returncode
except Exception as e:
    import traceback
    report["error"] = traceback.format_exc()
finally:
    for child in children:
        if child.poll() is None:
            child.kill()
(root / f"hook-{which}.json").write_text(json.dumps(report, indent=1))
os._exit(0)
