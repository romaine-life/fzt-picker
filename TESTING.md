# Testing

How to test everything this repo ships without touching Nelson's desktop. A test here
never opens a window on his screen, and "it would open a window" is never a reason to
leave something untested: it goes on a hidden desktop. A bump of fzt
reaches every program here, so it gets all three checks below, not only the part the PR
is about.

| What changed | Run |
| --- | --- |
| `files` | [fzt-files](#fzt-files), then its real terminal check |
| `windows/`, `answer`, `frontend`, or a library bump | [The hook](#the-hook) and [In at-terminal](#in-at-terminal), after `cargo build -j 4 --release` and `cargo test -j 4 --workspace` (the injector's test builds the release shim itself) |
| `frontend`, `picker`, or a library bump | [The terminal picker](#the-terminal-picker) |

Never point a test at real files.

## fzt-files

```sh
cargo test -j 4 -p picker -p fzt-files
cargo build -j 4 --release -p fzt-files
```

| Test file | Covers |
| --- | --- |
| `files/src/tests.rs`, the operations | Never replacing a file, bad names, drives, a folder into itself, copies and their times, stopping a copy, moving between drives, links, what reaches the log |
| `files/src/tests.rs`, the flow | The sentence in the title, the rename selection, Escape stepping back, a failure asking again, delete's confirmation, a direct command's exit and output, the release build's stamps in the info pane |

`recycle` needs a real Recycle Bin, so it's checked by hand in the run below.

### Real terminal check

Run on a throwaway server, never the live `at` server. `FZT_FILES_DATA` keeps the run out
of the real log, which is copied to the NAS, and `ONE_COPY_SCOPE` gives the command list a
lock of its own, or a manage files window he has open refuses it. Use a test folder of your
own, such as `/tmp/fp-qa` (Git Bash's temp folder).

```sh
tmux-throwaway start ffqa -- -s q -x 90 -y 26
MSYS_NO_PATHCONV=1 tmux -L ffqa set -g remain-on-exit on
MSYS_NO_PATHCONV=1 tmux -L ffqa respawn-pane -k -t q -e 'FZT_FILES_DATA=<test folder>\data' -e ONE_COPY_SCOPE=qa '<worktree>\target\release\fzt-files.exe --start-dir <test folder>'
MSYS_NO_PATHCONV=1 tmux -L ffqa capture-pane -p -t q
MSYS_NO_PATHCONV=1 tmux -L ffqa send-keys -t q -l 'rename file'
MSYS_NO_PATHCONV=1 tmux -L ffqa send-keys -t q Enter
```

Go through each command and check:

- The title builds the sentence, and Escape takes one word back from any folder.
- `open file` runs a file's default action: a `.cmd` that writes a file beside itself proves
  it without an app window. A type with no app starts `OpenWith.exe`, so run that one on
  [the hidden desktop](#the-hidden-desktop) and end the `OpenWith.exe` it left.
- Rename opens with the name selected and the extension not. Typing replaces the selection.
- A taken name shows why in the panel and asks again, with what was typed gone.
- `delete file` on a fixed drive puts the file in the Recycle Bin. On a network or removable
  drive the row says it can't be undone.
- `fzt-files rename <path>` lands on the text box, prints the new path and exits 0; Escape
  exits 130.
- `info` shows the repo, version, install path and checkout.
- One copy: with the list open, a second `fzt-files` with the same `ONE_COPY_SCOPE` prints
  `fzt-files is already open` and exits 1 at once (one-copy v0.1.1 sees the open one
  running; it waits up to 5 s only for a copy still ending), and `fzt-files rename <path>`
  still opens.
- The window can shrink to 34 by 10 without breaking.

Finish with `tmux -L ffqa kill-server` and delete the test folder.

## The hidden desktop

Windows can run a program on a second desktop that is never switched to. Nothing on it
reaches the screen or takes focus, and its windows still exist, take messages and paint.
`tools/hidden-desktop/hidden_launch.py <name> <command line>` starts a command on a new one
and waits for it; use a new name each run. Everything a process starts stays on its desktop,
so a tmux server started there keeps its panes there too. Use a test folder of your own,
such as `/tmp/fp-qa` (Git Bash's temp folder), and delete it after.

## The hook

`hook_test.py` starts an injector and `test-trigger.exe` on a hidden desktop. A global hook
reaches only its own desktop, so this injector can't touch Nelson's apps or his running
injector, and only the one it started is stopped. It runs under an `ONE_COPY_SCOPE` of its
own, so his injector's one-copy lock doesn't refuse it. `test-trigger` opens the system file
dialog, and the hook opens the picker as a window in the `system` session of a throwaway
tmux server (`FZT_PICKER_TMUX_SOCKET`), never `at`. The script drives that window with
`send-keys`, from the user folder up to the drive roots with Left and down by name, and
reports what came back. With no at-terminal on the throwaway server, the hook asks it to
start one; `FZT_PICKER_TERMINAL` makes that `where.exe`, which prints a line and ends.

Start the throwaway server from the hidden desktop, its session named `system`, so
`system-session` finds it and starts none of the system apps there. The test folder must be
outside AppData, where the picker can't walk (AppData is hidden): use one under the
worktree's `target`.

```sh
cargo build -j 4 --release
python=$(python -c "import sys;print(sys.executable)")
trigger=$(cygpath -w "$PWD/target/release/test-trigger.exe")
build=$(cygpath -w "$PWD/target/release")
python tools/hidden-desktop/hidden_launch.py "fp-srv-$$" '"C:\Program Files\at-home\tmux-throwaway\current\tmux-throwaway.exe" start fpqa -- -s system -x 100 -y 30'
for s in file folder cancel closed owner twice; do
  mkdir -p "target/fp-qa-$s"
  python tools/hidden-desktop/hidden_launch.py "fp-hook-$s-$$" "\"$python\" $(cygpath -w "$PWD/tools/hidden-desktop/hook_test.py") $(cygpath -w "$PWD/target/fp-qa-$s") $s \"$trigger\" fpqa \"$build\""
  cat "target/fp-qa-$s/hook-$s.json"
done
tmux-throwaway end fpqa
```

| Scenario | Expect in its report |
| --- | --- |
| `file` | `selected file:` and `take-1.wav`'s full path; `window closed` true |
| `folder` | `selected file:` and `sub` |
| `cancel` | `cancelled`: Escape from the user folder up to the drive roots, then once more |
| `closed` | `cancelled`: the picker's window is closed with `kill-window` |
| `owner` | no line and `window closed` true: test-trigger is ended while the picker is open, and the picker ends with it |
| `twice` | two `selected file:` lines: the second dialog of a run on one thread |

`title` shows the picker's border: `File picker · test-trigger`. A test injector registers its
shim from the test folder, which takes an entry in Windows' table of hook DLLs, shared by
every desktop in the sign-in, and the entry may stay until the sign-in ends. If it is full,
the injector exits and `fzt-picker.log` says so (RLFP-1). With `picker shown` false, the hook
gave up before opening the window: its reason is the last line of
`%LOCALAPPDATA%\fzt-picker\fzt-picker.log`. That is how FP-5 showed up: every hooked File >
Open was cancelling, because the hook looked for the dialog DLL in a folder releases no
longer use.

## In at-terminal

`tools/terminal_test.py` checks the dialog with a real at-terminal: its client moving to the
picker's window and back, and the pick or cancel reaching the app. It needs no injector:
`test-trigger --hook` loads the build's hook into itself, and `--owner` gives the dialog a
window of its own. Given a throwaway server, it starts an offscreen at-terminal attached to
that server's `system` session (`at-terminal --offscreen`, window-shot's mode, outside
at-terminal's single instance) and ends it after, so on a hidden desktop it touches nothing
of his. Start the throwaway server as in [the hook](#the-hook), then:

```sh
python=$(python -c "import sys;print(sys.executable)")
for s in file cancel; do
  mkdir -p "target/fp-qa-terminal-$s"
  python tools/hidden-desktop/hidden_launch.py "fp-terminal-$s-$$" "\"$python\" $(cygpath -w "$PWD/tools/terminal_test.py") $(cygpath -w "$PWD/target/fp-qa-terminal-$s") fpqa $(cygpath -w "$PWD/target/release/test-trigger.exe") $(cygpath -w "$PWD/target/release/fzt_picker_hook.dll") $s"
  cat "target/fp-qa-terminal-$s/terminal.json"
done
```

Expect in `terminal.json`:

- `during`: the offscreen at-terminal's client (`client-<pid>`) on `system:<picker window>`;
- `screen`: the picker's border, `File picker · test-trigger`, in the test folder;
- `window closed` true, and `after` the same as `before`;
- `test-trigger`: the `selected file:` line, or `cancelled` for `cancel` (Ctrl+C).

A hidden desktop has no foreground, so the foreground lines read 0 there. Whether at-terminal
takes the foreground and the app gets it back shows only on a desktop someone could be
looking at: run the same command with `at` for the server, from a pane of that PC's `at`, on
a home PC nobody is at (`where-nelson`, and the room table in kb
`run-test-home-pc-nobody-near-reading-nelson-room`), with the test folder outside AppData:
the picker reads each folder on the start path before it draws, and a large Temp folder
leaves it blank past the test's wait (FP-21). Then `foreground during` is
`at-terminal.exe`, and test-trigger says `foreground before: this` and `foreground after: this`.

### A release under a running app

`swap_test.py` checks that a running app moves to a new release's hook without restarting.
It lays out `v1`, `v2` and a `current` junction as home-sync does, each with the injector,
shim and hook, starts the injector through `current`, and runs `test-trigger --repeat`, which opens a dialog every five seconds
and makes windows in between as an app does. After the first dialog it swaps `current` to
`v2` and restarts the injector. The hook logs the folder it looked in, so `swap.json` lists
which release answered each dialog: it should be `v1`, then `v2`, `v2`.

```sh
cargo build -j 4 --release
python=$(python -c "import sys;print(sys.executable)")
build=$(cygpath -w "$PWD/target/release")
mkdir /tmp/fp-qa
python tools/hidden-desktop/hidden_launch.py "fp-swap-$$" "\"$python\" $(cygpath -w "$PWD/tools/hidden-desktop/swap_test.py") $(cygpath -w /tmp/fp-qa) \"$build\" \"$build\\test-trigger.exe\""
cat /tmp/fp-qa/swap.json
```

An error goes to `swap-error.txt` in the same folder. The shim is registered through `current`
for both releases; each app's shim loads `v1`'s hook and then `v2`'s once the new injector
publishes it. Run it again with `overlap` as a fourth argument: the new injector
starts before the old one stops, so the app's shim stays loaded and moves the detour itself.
On a PC whose table is full, run both in another PC's signed-in session, through a one-off
`schtasks /it` task that starts `hidden_launch.py`; an SSH session has no desktop for the
dialogs. Before FP-6 the injector loaded the hook
through `current`, every release's copy had that one name, and the answer was the first copy
an app ever loaded, for as long as the app ran.

### On the live PC

`python tools/hook_versions.py` reads which release's hook each running process holds, and
changes nothing. After a release, every process should move to the new version as soon as
its windows next do anything.

## The terminal picker

`fzt-picker-frontend` calls `SetForegroundWindow` on its console, so start its throwaway
server from a hidden desktop to keep that call there. `caller.py` starts it as `fzt-automate`
does, with stdout captured. Give `respawn-pane` a plain argument list: a command line goes
through the pane's shell, which is pwsh and mangles the quoting.

```sh
python=$(python -c "import sys;print(sys.executable)")
tools=$(cygpath -w "$PWD/tools/hidden-desktop")
picker='C:\Program Files\at-home\fzt-picker\current\fzt-picker-frontend.exe'
mkdir -p /tmp/fp-qa/sub
python tools/hidden-desktop/hidden_launch.py "fp-term-$$" '"C:\Program Files\at-home\tmux-throwaway\current\tmux-throwaway.exe" start fpqa -- -s q -x 90 -y 26'
MSYS_NO_PATHCONV=1 tmux -L fpqa set -g remain-on-exit on
MSYS_NO_PATHCONV=1 tmux -L fpqa respawn-pane -k -t q "$python" "$tools\caller.py" "$(cygpath -w /tmp/fp-qa)\pick.json" "$picker" --folders-only --start-dir "$(cygpath -w /tmp/fp-qa)"
MSYS_NO_PATHCONV=1 tmux -L fpqa capture-pane -p -t q
MSYS_NO_PATHCONV=1 tmux -L fpqa send-keys -t q -l sub
MSYS_NO_PATHCONV=1 tmux -L fpqa send-keys -t q Enter
cat /tmp/fp-qa/pick.json
tmux -L fpqa kill-server
```

Give the picker a second or so to start, and to write `pick.json` after Enter. Expect
`stdout` to be the path and `exit` 0. Without `--folders-only`, pick a file the same way.
Escape goes up one folder at a time, and from the drive roots exits 130 with empty `stdout`.

A start folder inside a hidden one (make one with `attrib +h`) opens there, and going up
shows that hidden folder and no other. A start folder that isn't there opens at the last
folder found with `no folder <path>` in the title, which goes at the next key.

## Previewing a change for Nelson

A change to what he sees is shown to him before it ships, in his own window: run the
test build on the throwaway server from the isolated check above, then put it in the
bottom half of his pane with `tmux-throwaway show <server>` (its `-t` names a session
on that server, not his pane). Before telling him what it shows, read what he
will see: the shown pane is alive (`tmux display -p -t <shown pane> '#{pane_dead}'`
prints `0`) and `tmux -L <server> capture-pane -p` shows the case you're describing.
The turn his answer settles it, end the server with `tmux-throwaway end <server>` and
close the shown pane if it stays (AHT-114). Updating his window below is the same:
read it back before saying it's updated.

## Updating a running window

`fzt-files` holds no state beyond the session, and a release installs into a new version
folder, so a running window keeps working on its old build. To bring one up to date, find
its pane with `tmux list-panes -a -F '#{pane_id} #{pane_current_command}'`, then
`tmux respawn-pane -k -t <pane>` it with the same command line. Nelson never has to
reopen it himself. It's safe unless a copy or move is in progress, which shows in the
panel: a window cut off mid-copy leaves a `.fzt-files-part` beside the destination.
