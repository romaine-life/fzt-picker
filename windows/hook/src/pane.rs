//! The file dialog as a window in at-terminal's `system` session (FP-20).
//!
//! `Show()` runs here, on the app's thread. It makes a named pipe, opens a
//! window in `system` running `fzt-picker-frontend --result-pipe <pipe>`
//! (beside this DLL, so the hook and the picker are one release), switches
//! at-terminal's client to that window and brings at-terminal to the front.
//! While the picker runs, the app's window is disabled and its messages are
//! pumped, as a modal dialog does, so Windows never marks it not responding.
//! The picker connects, and when it ends it writes one line (`picker-answer`).
//! Then at-terminal goes back to the window it showed, the pipe closes (which
//! ends the picker and so its window), and the app comes back to the front.
//!
//! fzt-picker is outside ordos (its DLLs load into other apps), so it reaches
//! the sessions the way a person does: by running the sessions' command,
//! today at-tmux's `tmux -L at`, found where at-update installed it.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use picker_answer::Answer;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, BOOL, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, FALSE, HANDLE, HWND,
    INVALID_HANDLE_VALUE, LPARAM, TRUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    ReadFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, CreateEventW, GetCurrentProcessId, GetCurrentThreadId, OpenProcess, PROCESS_SYNCHRONIZE,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, SendInput, SetActiveWindow, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, DispatchMessageW, EnumWindows, GetAncestor, GetForegroundWindow,
    GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible, MsgWaitForMultipleObjectsEx, PeekMessageW,
    PostQuitMessage, SetForegroundWindow, ShowWindow, TranslateMessage, ASFW_ANY, GA_ROOT, GW_OWNER, MSG,
    MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, SW_RESTORE, WM_QUIT,
};

/// The process creation flag that gives a console program no window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What the app asked for.
pub struct Request {
    pub folders_only: bool,
    pub start_dir: String,
    /// The dialog's own title (`SetTitle`), if the app gave one.
    pub title: Option<String>,
}

/// Where the sessions are and what runs in them, read once per dialog.
struct World {
    tmux: PathBuf,
    /// The `-L` name: `at`, or `FZT_PICKER_TMUX_SOCKET` for a test's
    /// throwaway server.
    socket: String,
    /// The picker, beside this DLL.
    frontend: PathBuf,
    /// at-terminal, started when no window of it is open, or
    /// `FZT_PICKER_TERMINAL` in a test.
    terminal: PathBuf,
}

/// The at-terminal client the picker is shown in, and where it was.
struct Client {
    name: String,
    /// `<session id>:<window id>` before the switch, to go back to.
    was: Option<String>,
    /// at-terminal's process, whose window comes to the front.
    terminal_pid: u32,
}

static SERIAL: AtomicU64 = AtomicU64::new(0);

/// Shows the picker and answers what was picked, `None` for a cancel, or why
/// it couldn't be shown.
pub fn run_picker(req: &Request, owner: HWND) -> Result<Option<String>, String> {
    let world = World::find()?;
    let pid = unsafe { GetCurrentProcessId() };
    let name = picker_answer::pipe_name(pid, SERIAL.fetch_add(1, Ordering::Relaxed));
    let pipe = Pipe::create(&name)?;

    let app = app_name();
    let mut args: Vec<String> = vec!["--result-pipe".into(), name.clone(), "--owner-pid".into(), pid.to_string()];
    if req.folders_only {
        args.push("--folders-only".into());
    }
    args.push("--title".into());
    args.push(match &req.title {
        Some(t) if !t.is_empty() => format!("{app} \u{b7} {t}"),
        _ => app.clone(),
    });
    args.push("--start-dir".into());
    args.push(req.start_dir.clone());

    let opened = world.open_window(&format!("pick: {app}"), &args)?;
    crate::log::info("picker window opened", &[("window", &opened.window), ("pane_pid", &opened.pane_pid)]);
    let pane = ProcessHandle::open(opened.pane_pid);

    // The app has the foreground (its File > Open was just used), so it may
    // hand it on: to at-terminal, or to one the server starts.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let client = world.show(&opened)?;

    let owner_root = if owner.0.is_null() { owner } else { unsafe { GetAncestor(owner, GA_ROOT) } };
    let disabled = !owner_root.0.is_null() && unsafe { EnableWindow(owner_root, FALSE) } == FALSE;

    let outcome = wait_for_answer(&pipe, pane.as_ref());

    if let (Some(client), Ok(_)) = (&client, &outcome) {
        world.go_back(client, &opened.window);
    }
    drop(pipe); // the picker reads until this, then ends, and its window closes
    drop(pane);

    if disabled {
        unsafe {
            let _ = EnableWindow(owner_root, TRUE);
        }
    }
    if !owner_root.0.is_null() {
        unsafe { bring_forward(owner_root) };
    }

    match outcome {
        Ok(Some(Answer::Pick(path))) => Ok(Some(path)),
        Ok(Some(Answer::Cancel)) => Ok(None),
        Ok(None) => {
            crate::log::warn("picker window closed with no answer", &[]);
            Ok(None)
        }
        Err(Ended::Quit(code)) => {
            unsafe { PostQuitMessage(code) };
            Ok(None)
        }
        Err(Ended::Failed(e)) => Err(e),
    }
}

struct Opened {
    window: String,
    pane_pid: u32,
}

impl World {
    fn find() -> Result<World, String> {
        // The picker first: its folder says which release's hook this is.
        let folder = crate::own_folder().map_err(|e| e.to_string())?;
        let frontend = folder.join("fzt-picker-frontend.exe");
        if !frontend.exists() {
            return Err(format!("fzt-picker-frontend.exe is not beside the hook in {}", folder.display()));
        }
        let tmux = match std::env::var_os("FZT_PICKER_TMUX") {
            Some(p) => PathBuf::from(p),
            None => installed("tmux")?.join("tmux.exe"),
        };
        let terminal = match std::env::var_os("FZT_PICKER_TERMINAL") {
            Some(p) => PathBuf::from(p),
            None => installed("at-terminal")?.join("at-terminal.exe"),
        };
        let socket = std::env::var("FZT_PICKER_TMUX_SOCKET").unwrap_or_else(|_| "at".into());
        Ok(World { tmux, socket, frontend, terminal })
    }

    /// Runs one tmux command line (commands split by `;`) and answers its
    /// standard output, or its error.
    fn tmux(&self, args: &[&str]) -> Result<String, String> {
        let out = Command::new(&self.tmux)
            .arg("-L")
            .arg(&self.socket)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("can't run {}: {e}", self.tmux.display()))?;
        if !out.status.success() {
            return Err(format!(
                "tmux {} failed ({}): {}",
                args.first().unwrap_or(&""),
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Makes `system` if it isn't there (at-tmux's own `system-session`) and
    /// opens the picker's window in it, in the background.
    fn open_window(&self, window_name: &str, args: &[String]) -> Result<Opened, String> {
        let frontend = self.frontend.to_string_lossy().into_owned();
        let mut line: Vec<String> = vec![
            "system-session".into(),
            ";".into(),
            "new-window".into(),
            "-d".into(),
            "-t".into(),
            "system:".into(),
            "-n".into(),
            tmux_arg(window_name),
            "-o".into(),
            "remain-on-exit=off".into(),
            "-P".into(),
            "-F".into(),
            "#{window_id} #{pane_pid}".into(),
            tmux_arg(&frontend),
        ];
        line.extend(args.iter().map(|a| tmux_arg(a)));
        let refs: Vec<&str> = line.iter().map(String::as_str).collect();
        let out = self.tmux(&refs)?;
        parse_opened(&out).ok_or_else(|| format!("new-window answered {:?}", out.trim()))
    }

    /// Shows the window in at-terminal: its client switches to it, and its
    /// window comes forward. With no at-terminal open, the server starts one
    /// attached to the picker's window. Answers the client to send back
    /// afterwards, if there is one to send back.
    fn show(&self, opened: &Opened) -> Result<Option<Client>, String> {
        let out = self.tmux(&["list-clients", "-F", "#{client_name}\t#{client_pid}\t#{session_id}:#{window_id}"])?;
        let terminals = processes();
        let found = out.lines().find_map(|line| {
            let mut f = line.split('\t');
            let (name, pid, was) = (f.next()?, f.next()?.parse::<u32>().ok()?, f.next()?);
            let parent = terminals.iter().find(|p| p.pid == pid)?.parent;
            let parent_exe = &terminals.iter().find(|p| p.pid == parent)?.exe;
            same_exe(parent_exe, &self.terminal).then(|| Client {
                name: name.to_string(),
                was: Some(was.to_string()),
                terminal_pid: parent,
            })
        });
        match found {
            Some(client) => {
                self.tmux(&["switch-client", "-c", &client.name, "-t", &opened.window])?;
                if let Some(hwnd) = main_window(client.terminal_pid) {
                    unsafe { bring_forward(hwnd) };
                } else {
                    crate::log::warn("at-terminal has no window to bring forward", &[("pid", &client.terminal_pid)]);
                }
                Ok(Some(client))
            }
            None => {
                crate::log::info("no at-terminal open; starting one on the picker", &[]);
                let terminal = self.terminal.to_string_lossy().into_owned();
                let tmux = self.tmux.to_string_lossy().into_owned();
                self.tmux(&[
                    "start-program",
                    &tmux_arg(&terminal),
                    "-e",
                    &tmux_arg(&tmux),
                    "-L",
                    &tmux_arg(&self.socket),
                    "attach",
                    "-t",
                    &opened.window,
                ])?;
                Ok(None)
            }
        }
    }

    /// Puts the client back where it was, unless it has moved off the
    /// picker's window since (then where it went is left alone).
    fn go_back(&self, client: &Client, window: &str) {
        let Some(was) = &client.was else { return };
        match self.tmux(&["display-message", "-p", "-c", &client.name, "#{window_id}"]) {
            Ok(now) if now.trim() == window => {
                if let Err(e) = self.tmux(&["switch-client", "-c", &client.name, "-t", was]) {
                    crate::log::warn("couldn't switch at-terminal back", &[("error", &e)]);
                }
            }
            Ok(_) => {}
            Err(e) => crate::log::warn("couldn't read at-terminal's window", &[("error", &e)]),
        }
    }
}

/// `<window id> <pane pid>` from new-window -P.
fn parse_opened(out: &str) -> Option<Opened> {
    let mut f = out.trim().split(' ');
    let window = f.next().filter(|w| w.starts_with('@'))?.to_string();
    let pane_pid = f.next()?.parse().ok()?;
    Some(Opened { window, pane_pid })
}

/// An argument tmux reads as itself: one ending in `;` would end the command
/// there, so its `;` is escaped as `\;`.
fn tmux_arg(s: &str) -> String {
    match s.strip_suffix(';') {
        Some(rest) if !rest.ends_with('\\') => format!("{rest}\\;"),
        _ => s.to_string(),
    }
}

/// The folder at-update installed an app in, from its record.
fn installed(app: &str) -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    let record = Path::new(&base).join("at-update").join("registered").join(format!("{app}.json"));
    let text = std::fs::read_to_string(&record).map_err(|e| format!("can't read {}: {e}", record.display()))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{} isn't JSON: {e}", record.display()))?;
    value
        .get("path")
        .and_then(|p| p.as_str())
        .map(PathBuf::from)
        .ok_or_else(|| format!("{} has no path", record.display()))
}

/// The app's name for the picker's title: its program's name.
fn app_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "an app".into())
}

fn same_exe(a: &str, b: &Path) -> bool {
    b.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(a))
}

struct Process {
    pid: u32,
    parent: u32,
    exe: String,
}

/// Every process with its parent and program name.
fn processes() -> Vec<Process> {
    let mut all = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            all.push(Process {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                exe: String::from_utf16_lossy(&entry.szExeFile[..len]),
            });
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    all
}

/// A process's visible, unowned top-level window.
fn main_window(pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        let mut owner_pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut owner_pid));
        if owner_pid == search.pid
            && IsWindowVisible(hwnd).as_bool()
            && GetWindow(hwnd, GW_OWNER).map_or(true, |o| o.0.is_null())
        {
            search.found = Some(hwnd);
            return FALSE;
        }
        TRUE
    }
    let mut search = Search { pid, found: None };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

/// Brings a window forward; activating it also takes Windows to its virtual
/// desktop. Going to at-terminal, the app has the foreground and may give it.
/// Coming back, at-terminal has it, and Windows' foreground lock refuses the
/// app: a mouse move of zero makes this process the last to send input, which
/// the lock allows, and it asks again, as fzt-automate's `focusWindow` does
/// (HOMECFG-58). Last, as at-terminal's summon does, it joins the input of
/// the window in front, which makes the two count as one for that rule.
unsafe fn bring_forward(hwnd: HWND) {
    if IsIconic(hwnd).as_bool() {
        let _ = ShowWindow(hwnd, SW_RESTORE);
    }
    if SetForegroundWindow(hwnd).as_bool() {
        return;
    }
    let nudge = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } },
    };
    SendInput(&[nudge], std::mem::size_of::<INPUT>() as i32);
    if SetForegroundWindow(hwnd).as_bool() {
        return;
    }
    crate::log::warn("Windows refused the foreground; joining the front window's input", &[]);
    let front = GetForegroundWindow();
    let theirs = GetWindowThreadProcessId(front, None);
    let ours = GetCurrentThreadId();
    let attached = theirs != 0 && theirs != ours && AttachThreadInput(theirs, ours, TRUE).as_bool();
    let _ = BringWindowToTop(hwnd);
    let _ = SetActiveWindow(hwnd);
    let _ = SetForegroundWindow(hwnd);
    if attached {
        let _ = AttachThreadInput(theirs, ours, FALSE);
    }
}

/// How waiting ended other than with the picker's line or its silence.
enum Ended {
    /// The app is quitting (`WM_QUIT` came while waiting): it is posted
    /// again once the dialog has closed.
    Quit(i32),
    Failed(String),
}

/// Waits for the picker to connect and answer, pumping the app's messages.
/// `Ok(None)` is a picker that ended or closed the pipe with no line.
fn wait_for_answer(pipe: &Pipe, pane: Option<&ProcessHandle>) -> Result<Option<Answer>, Ended> {
    if !pipe.connect(pane)? {
        return Ok(None);
    }
    let mut line = Vec::new();
    let mut buf = vec![0u8; 4096];
    loop {
        match pipe.read(&mut buf)? {
            0 => break,
            n => {
                line.extend_from_slice(&buf[..n]);
                if line.contains(&b'\n') || line.len() > picker_answer::MAX_LINE {
                    break;
                }
            }
        }
    }
    if line.is_empty() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&line);
    let first = text.split_inclusive('\n').next().unwrap_or("");
    Answer::parse(first).map(Some).map_err(Ended::Failed)
}

/// Waits for one of `handles` while dispatching the thread's messages:
/// answers which one was signalled.
fn wait_pumping(handles: &[HANDLE]) -> Result<usize, Ended> {
    loop {
        let r = unsafe { MsgWaitForMultipleObjectsEx(Some(handles), u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if i < handles.len() {
            return Ok(i);
        }
        if i != handles.len() {
            return Err(Ended::Failed(format!(
                "waiting for the picker failed: {:?}",
                windows::core::Error::from_win32()
            )));
        }
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                return Err(Ended::Quit(msg.wParam.0 as i32));
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// The dialog's end of the pipe: one instance, this user's processes on this
/// PC only, overlapped so the wait can pump messages.
struct Pipe {
    handle: HANDLE,
    event: HANDLE,
    /// Written by Windows while an operation is pending, so never behind a
    /// shared reference.
    overlapped: Box<std::cell::UnsafeCell<OVERLAPPED>>,
}

impl Pipe {
    fn create(name: &str) -> Result<Pipe, String> {
        let path = wide(&picker_answer::pipe_path(name));
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(path.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                None,
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.0.is_null() {
            return Err(format!("can't make the pipe {name}: {}", windows::core::Error::from_win32()));
        }
        let event = match unsafe { CreateEventW(None, TRUE, FALSE, None) } {
            Ok(e) => e,
            Err(e) => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Err(format!("can't make an event: {e}"));
            }
        };
        let overlapped = Box::new(std::cell::UnsafeCell::new(OVERLAPPED { hEvent: event, ..Default::default() }));
        Ok(Pipe { handle, event, overlapped })
    }

    fn fresh(&self) -> *mut OVERLAPPED {
        let o = self.overlapped.get();
        unsafe {
            *o = OVERLAPPED { hEvent: self.event, ..Default::default() };
        }
        o
    }

    /// Waits for the picker to connect; false when its process ended first.
    fn connect(&self, pane: Option<&ProcessHandle>) -> Result<bool, Ended> {
        let o = self.fresh();
        match unsafe { ConnectNamedPipe(self.handle, Some(o)) } {
            Ok(()) => return Ok(true),
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => return Ok(true),
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
            Err(e) => return Err(Ended::Failed(format!("waiting for the picker to connect failed: {e}"))),
        }
        let mut handles = vec![self.event];
        if let Some(p) = pane {
            handles.push(p.0);
        }
        let which = self.pending(&handles)?;
        if which == 1 {
            crate::log::warn("the picker ended before it connected", &[]);
            return Ok(false);
        }
        let mut n = 0u32;
        unsafe { GetOverlappedResult(self.handle, o, &mut n, FALSE) }
            .map(|_| true)
            .map_err(|e| Ended::Failed(format!("the picker's connection failed: {e}")))
    }

    /// Reads what's there, 0 at the end of the pipe.
    fn read(&self, buf: &mut [u8]) -> Result<usize, Ended> {
        let o = self.fresh();
        let mut n = 0u32;
        match unsafe { ReadFile(self.handle, Some(buf), None, Some(o)) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_BROKEN_PIPE.to_hresult() => return Ok(0),
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                self.pending(&[self.event])?;
            }
            Err(e) => return Err(Ended::Failed(format!("reading the picker's answer failed: {e}"))),
        }
        match unsafe { GetOverlappedResult(self.handle, o, &mut n, FALSE) } {
            Ok(()) => Ok(n as usize),
            Err(e) if e.code() == ERROR_BROKEN_PIPE.to_hresult() => Ok(0),
            Err(e) => Err(Ended::Failed(format!("reading the picker's answer failed: {e}"))),
        }
    }

    /// Waits on the pending operation (handles[0] is its event), cancelling
    /// it if waiting ends any other way.
    fn pending(&self, handles: &[HANDLE]) -> Result<usize, Ended> {
        let r = wait_pumping(handles);
        if !matches!(r, Ok(0)) {
            unsafe {
                let _ = CancelIoEx(self.handle, Some(self.overlapped.get()));
                let mut n = 0u32;
                let _ = GetOverlappedResult(self.handle, self.overlapped.get(), &mut n, TRUE);
            }
        }
        r
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
            let _ = CloseHandle(self.event);
        }
    }
}

/// A process to wait on.
struct ProcessHandle(HANDLE);

impl ProcessHandle {
    fn open(pid: u32) -> Option<ProcessHandle> {
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok().map(ProcessHandle)
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_argument_ending_in_a_semicolon_stays_one_argument() {
        assert_eq!(tmux_arg(r"C:\a;b"), r"C:\a;b");
        assert_eq!(tmux_arg(r"C:\odd;"), r"C:\odd\;");
        assert_eq!(tmux_arg(r"C:\odd\;"), r"C:\odd\;");
        assert_eq!(tmux_arg(";"), r"\;");
    }

    #[test]
    fn new_window_answers_its_window_and_pane_process() {
        let o = parse_opened("@42 1234\n").unwrap();
        assert_eq!((o.window.as_str(), o.pane_pid), ("@42", 1234));
        assert!(parse_opened("").is_none());
        assert!(parse_opened("42 1234").is_none());
        assert!(parse_opened("@42 x").is_none());
    }

    #[test]
    fn a_terminal_is_known_by_its_program_name() {
        assert!(same_exe(
            "at-terminal.exe",
            Path::new(r"C:\Program Files\at-home\at-terminal\current\at-terminal.exe")
        ));
        assert!(same_exe("AT-TERMINAL.EXE", Path::new(r"x\at-terminal.exe")));
        assert!(!same_exe("tmux.exe", Path::new(r"x\at-terminal.exe")));
    }

    /// The pipe end to end: a client connects, answers, and reads until the
    /// dialog closes its end.
    #[test]
    fn the_pipe_carries_one_answer() {
        let name = picker_answer::pipe_name(
            unsafe { GetCurrentProcessId() },
            9_000_000 + SERIAL.fetch_add(1, Ordering::Relaxed),
        );
        let pipe = Pipe::create(&name).unwrap();
        let path = picker_answer::pipe_path(&name);
        let client = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
            f.write_all(Answer::Pick(r"D:\x y".into()).line().as_bytes()).unwrap();
            let mut rest = Vec::new();
            let _ = f.read_to_end(&mut rest);
        });
        let answer = wait_for_answer(&pipe, None).ok().unwrap();
        assert_eq!(answer, Some(Answer::Pick(r"D:\x y".into())));
        drop(pipe);
        client.join().unwrap();
    }

    /// A picker that ends before it connects is a cancel, not a hang.
    #[test]
    fn a_picker_that_never_connects_is_a_cancel() {
        let name = picker_answer::pipe_name(
            unsafe { GetCurrentProcessId() },
            9_500_000 + SERIAL.fetch_add(1, Ordering::Relaxed),
        );
        let pipe = Pipe::create(&name).unwrap();
        let mut child = std::process::Command::new("cmd").args(["/c", "exit 0"]).spawn().unwrap();
        let pane = ProcessHandle::open(child.id()).unwrap();
        assert!(matches!(wait_for_answer(&pipe, Some(&pane)), Ok(None)));
        child.wait().unwrap();
    }

    /// A picker that closes the pipe with no line is a cancel.
    #[test]
    fn a_closed_pipe_with_no_line_is_a_cancel() {
        let name = picker_answer::pipe_name(
            unsafe { GetCurrentProcessId() },
            9_800_000 + SERIAL.fetch_add(1, Ordering::Relaxed),
        );
        let pipe = Pipe::create(&name).unwrap();
        let path = picker_answer::pipe_path(&name);
        let client = std::thread::spawn(move || {
            drop(std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap());
        });
        assert!(matches!(wait_for_answer(&pipe, None), Ok(None)));
        client.join().unwrap();
    }
}
