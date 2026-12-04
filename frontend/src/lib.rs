//! fzt-picker-frontend: the terminal picker. It opens fzt at the drive roots
//! (inside `--start-dir` when given), one folder at a time, and prints the
//! picked path. The `explore` at-command runs it with `--folders-only` and
//! opens the result in Explorer.
//!
//! The file dialog runs it too, as a window in the `system` session, with
//! `--result-pipe`: it then answers on that pipe instead of standard output
//! (`picker-answer`), and with `--owner-pid` it ends when the app that opened
//! the dialog does.
//!
//! ```text
//! fzt-picker-frontend [--folders-only] [--title <purpose>] [--start-dir <folder>]
//!                     [--result-pipe <name> [--owner-pid <pid>]]
//! fzt-picker-frontend --version
//! fzt-picker-frontend --debug-echo <path>
//! ```
//!
//! Exit codes: 0 picked (the path on standard output, or sent on the pipe),
//! 1 failed, 2 bad arguments, 130 cancelled.

use std::io::{Read, Write};

use picker_answer::Answer;

use fzt::state::{Config, Item};
use picker::{Options, new_config, stamp, start_items};

/// How the picker ended: its kind (`select`, `cancel`) and output (the
/// picked path).
pub type Picked = Result<(String, String), String>;

/// The file dialog's end of the pipe, as the picker sees it.
pub trait Channel: Read + Write {}
impl<T: Read + Write> Channel for T {}

/// Connects to the dialog's pipe by its short name.
pub type Connect<'a> = dyn FnMut(&str) -> std::io::Result<Box<dyn Channel>> + 'a;

/// Runs the picker on `args` (without the program name) and answers its
/// exit code.
pub fn run(args: &[String]) -> i32 {
    let dialog = args.iter().any(|a| a == "--result-pipe");
    run_with(
        args,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
        &mut |name| {
            let pipe = std::fs::OpenOptions::new().read(true).write(true).open(picker_answer::pipe_path(name))?;
            Ok(Box::new(pipe))
        },
        &mut |items, cfg| {
            // In a dialog the hook brings at-terminal forward on this window.
            if !dialog {
                bring_to_front();
            }
            fzt::terminal::run(items, cfg, fzt::host::ENGINE_VERSION)
                .map(|p| (p.kind, p.output))
                .map_err(|e| e.to_string())
        },
    )
}

/// [`run`] writing to `out` and `err`, reaching a dialog's pipe through
/// `connect`, and picking through `pick` (the terminal, or a test's
/// stand-ins).
pub fn run_with(
    args: &[String],
    out: &mut dyn Write,
    err: &mut dyn Write,
    connect: &mut Connect,
    pick: &mut dyn FnMut(Vec<Item>, Config) -> Picked,
) -> i32 {
    let mut opts = Options::default();
    let mut result_pipe: Option<String> = None;
    let mut owner_pid: Option<u32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--version" => {
                print_version(out);
                return 0;
            }
            "--folders-only" => opts.folders_only = true,
            "--title" if i + 1 < args.len() => {
                opts.title = args[i + 1].clone();
                i += 1;
            }
            "--start-dir" if i + 1 < args.len() => {
                opts.start_dir = args[i + 1].clone();
                i += 1;
            }
            "--result-pipe" if i + 1 < args.len() => {
                result_pipe = Some(args[i + 1].clone());
                i += 1;
            }
            "--owner-pid" if i + 1 < args.len() => {
                match args[i + 1].parse() {
                    Ok(pid) => owner_pid = Some(pid),
                    Err(_) => {
                        let _ =
                            writeln!(err, "fzt-picker-frontend: --owner-pid takes a process id, not {:?}", args[i + 1]);
                        return 2;
                    }
                }
                i += 1;
            }
            // Prints the given path as a pick prints one, to test the shell
            // side's capture of the output without picking.
            "--debug-echo" => {
                if i + 1 < args.len() {
                    let _ = writeln!(out, "{}", go_trim_space(&args[i + 1]));
                    return 0;
                }
                let _ = writeln!(err, "--debug-echo requires a path argument");
                return 2;
            }
            _ => {}
        }
        i += 1;
    }
    if owner_pid.is_some() && result_pipe.is_none() {
        let _ = writeln!(err, "fzt-picker-frontend: --owner-pid is for a dialog, with --result-pipe");
        return 2;
    }
    if let Some(name) = result_pipe {
        let mut pipe = match connect(&name) {
            Ok(pipe) => pipe,
            Err(e) => {
                let _ = writeln!(err, "fzt-picker-frontend: can't reach the dialog's pipe {name}: {e}");
                return 1;
            }
        };
        if let Some(pid) = owner_pid {
            watch_owner(pid);
        }
        let (answer, code) = match pick_from_drives(&opts, err, pick) {
            Ok(Some(path)) => (Answer::Pick(path), 0),
            Ok(None) => (Answer::Cancel, 130),
            Err(()) => (Answer::Cancel, 1),
        };
        return match answer_dialog(&mut *pipe, &answer) {
            Ok(()) => code,
            Err(e) => {
                let _ = writeln!(err, "fzt-picker-frontend: couldn't answer the dialog: {e}");
                1
            }
        };
    }
    match pick_from_drives(&opts, err, pick) {
        Ok(Some(path)) => {
            let _ = writeln!(out, "{path}");
            0
        }
        Ok(None) => 130,
        Err(()) => 1,
    }
}

/// Opens the picker over the drives: the picked path (trimmed), `None` when
/// cancelled, or an error already written to `err`.
fn pick_from_drives(
    opts: &Options,
    err: &mut dyn Write,
    pick: &mut dyn FnMut(Vec<Item>, Config) -> Picked,
) -> Result<Option<String>, ()> {
    let items = start_items();
    if items.len() == 1 {
        let _ = writeln!(err, "fzt-picker-frontend: no items found");
        return Err(());
    }
    let cfg = new_config(opts);
    match pick(items, cfg) {
        Err(e) => {
            let _ = writeln!(err, "fzt-picker-frontend: {e}");
            Err(())
        }
        Ok((kind, _)) if kind == "cancel" => Ok(None),
        Ok((_, output)) => Ok(Some(go_trim_space(&output).to_string())),
    }
}

/// Sends the answer, then reads until the hook closes the pipe: the hook puts
/// at-terminal back on what it showed before it lets this window close.
fn answer_dialog(pipe: &mut dyn Channel, answer: &Answer) -> std::io::Result<()> {
    pipe.write_all(answer.line().as_bytes())?;
    pipe.flush()?;
    let mut rest = [0u8; 64];
    loop {
        match pipe.read(&mut rest) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            // The hook closing its end reads as a broken pipe on Windows.
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE) => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

const ERROR_BROKEN_PIPE: i32 = 109;

/// Ends this process, as a cancel, when the app that opened the dialog ends:
/// its window in the `system` session closes with it.
#[cfg(windows)]
fn watch_owner(pid: u32) {
    std::thread::spawn(move || {
        wait_for_process(pid);
        std::process::exit(130);
    });
}

#[cfg(not(windows))]
fn watch_owner(_pid: u32) {}

/// Returns when process `pid` has ended, or at once when it can't be opened
/// (already gone).
#[cfg(windows)]
pub fn wait_for_process(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: plain calls; the handle is closed once waited on.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return;
        }
        WaitForSingleObject(handle, INFINITE);
        CloseHandle(handle);
    }
}

/// Go's strings.TrimSpace: Unicode white space off both ends.
fn go_trim_space(s: &str) -> &str {
    s.trim_matches(fzt::gostr::is_space)
}

/// The release this is and where it came from, or that it is a local build.
pub fn print_version(out: &mut dyn Write) {
    let _ = write!(out, "{}", version_text(stamp::VERSION, stamp::REPO, stamp::SERVER, stamp::BUILD_TIME));
}

fn version_text(version: &str, repo: &str, server: &str, built: &str) -> String {
    if version.is_empty() {
        return "fzt-picker-frontend: development build, not from CI\n".into();
    }
    let mut s = format!("fzt-picker-frontend {version}\n");
    if !repo.is_empty() && !server.is_empty() {
        s += &format!("from {}/{repo}\n", server.trim_end_matches('/'));
    }
    if !built.is_empty() {
        s += &format!("built {}\n", stamp::build_time_rfc3339(built));
    }
    s
}

/// Brings the console window forward, so a picker started from a key or a
/// menu is the window in front.
#[cfg(windows)]
fn bring_to_front() {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    unsafe {
        let hwnd = GetConsoleWindow();
        if !hwnd.is_null() {
            SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(not(windows))]
fn bring_to_front() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// Runs with a stand-in pick, answering the exit code, what was written,
    /// and the config the picker was opened with.
    fn play(a: &[&str], picked: Picked) -> (i32, String, String, Option<Config>) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut seen = None;
        let code = run_with(
            &args(a),
            &mut out,
            &mut err,
            &mut |_| Err(std::io::Error::other("no dialog in this test")),
            &mut |_, cfg| {
                seen = Some(cfg);
                picked.clone()
            },
        );
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap(), seen)
    }

    #[test]
    fn version_shows_the_stamp() {
        assert_eq!(
            version_text(
                "v0.9.0",
                "romaine-life/fzt-picker",
                "https://forgejo.romaine.life/",
                "2026-11-19T22:00:00.000Z"
            ),
            "fzt-picker-frontend v0.9.0\nfrom https://forgejo.romaine.life/romaine-life/fzt-picker\nbuilt 2026-11-19T22:00:00.000Z\n"
        );
        assert_eq!(
            version_text("v0.9.0", "", "", "1795125600"),
            "fzt-picker-frontend v0.9.0\nbuilt 2026-11-19T22:00:00.000Z\n"
        );
    }

    #[test]
    fn version_says_an_unstamped_build_is_local() {
        assert_eq!(version_text("", "", "", ""), "fzt-picker-frontend: development build, not from CI\n");
    }

    #[test]
    fn a_pick_prints_its_path_trimmed() {
        let (code, out, _, cfg) = play(
            &["--folders-only", "--title", "Launch Claude in", "--start-dir", r"D:\repos"],
            Ok(("select".into(), " D:\\repos\\fzt\n".into())),
        );
        assert_eq!((code, out.as_str()), (0, "D:\\repos\\fzt\n"));
        let cfg = cfg.unwrap();
        assert!(cfg.folders_only);
        assert_eq!(cfg.focused_dir, r"D:\repos");
        assert_eq!(cfg.title, "\u{F024B} Folder picker \u{b7} Launch Claude in");
    }

    #[test]
    fn cancel_and_failure() {
        assert_eq!(play(&[], Ok(("cancel".into(), String::new()))).0, 130);
        let (code, out, err, _) = play(&[], Err("no terminal".into()));
        assert_eq!((code, out.as_str(), err.as_str()), (1, "", "fzt-picker-frontend: no terminal\n"));
    }

    #[test]
    fn debug_echo() {
        let (code, out, _, cfg) = play(&["--debug-echo", "  C:\\x y\t"], Err("not picked".into()));
        assert_eq!((code, out.as_str()), (0, "C:\\x y\n"));
        assert!(cfg.is_none());
        let (code, _, err, _) = play(&["--debug-echo"], Err("not picked".into()));
        assert_eq!((code, err.as_str()), (2, "--debug-echo requires a path argument\n"));
    }

    /// The dialog's side of the pipe: what the picker wrote, and whether it
    /// read until the hook closed its end.
    #[derive(Default)]
    struct Hook {
        written: Vec<u8>,
        read_to_end: bool,
    }

    struct Pipe(std::rc::Rc<std::cell::RefCell<Hook>>);

    impl Read for Pipe {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            let mut hook = self.0.borrow_mut();
            assert!(!hook.written.is_empty(), "the picker read before it answered");
            hook.read_to_end = true;
            Err(std::io::Error::from_raw_os_error(ERROR_BROKEN_PIPE))
        }
    }

    impl Write for Pipe {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().written.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Runs as the dialog runs it, answering the exit code, standard output,
    /// the pipe name it connected to and what reached the hook.
    fn dialog(a: &[&str], picked: Picked) -> (i32, String, String, Hook) {
        let hook = std::rc::Rc::new(std::cell::RefCell::new(Hook::default()));
        let mut name = String::new();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(
            &args(a),
            &mut out,
            &mut err,
            &mut |n| {
                name = n.to_string();
                Ok(Box::new(Pipe(hook.clone())))
            },
            &mut |_, _| picked.clone(),
        );
        assert_eq!(String::from_utf8(out).unwrap(), "", "a dialog's picker writes nothing to standard output");
        let hook = std::rc::Rc::try_unwrap(hook).ok().unwrap().into_inner();
        (code, name, String::from_utf8(err).unwrap(), hook)
    }

    #[test]
    fn a_dialog_gets_the_pick_on_its_pipe_and_closes_it() {
        let (code, name, _, hook) =
            dialog(&["--result-pipe", "p1", "--folders-only"], Ok(("select".into(), " D:\\repos\\fzt\n".into())));
        assert_eq!((code, name.as_str()), (0, "p1"));
        assert_eq!(String::from_utf8(hook.written).unwrap(), "pick\tD:\\repos\\fzt\n");
        assert!(hook.read_to_end);
    }

    #[test]
    fn a_dialog_hears_a_cancel_and_a_failure_as_cancels() {
        let (code, _, _, hook) = dialog(&["--result-pipe", "p"], Ok(("cancel".into(), String::new())));
        assert_eq!((code, String::from_utf8(hook.written).unwrap().as_str()), (130, "cancel\n"));
        let (code, _, err, hook) = dialog(&["--result-pipe", "p"], Err("no terminal".into()));
        assert_eq!((code, String::from_utf8(hook.written).unwrap().as_str()), (1, "cancel\n"));
        assert_eq!(err, "fzt-picker-frontend: no terminal\n");
    }

    #[test]
    fn a_pipe_it_cant_reach_fails_before_the_picker_opens() {
        let (code, _, err, cfg) = play(&["--result-pipe", "gone"], Ok(("cancel".into(), String::new())));
        assert_eq!(code, 1);
        assert!(cfg.is_none());
        assert!(err.starts_with("fzt-picker-frontend: can't reach the dialog's pipe gone: "), "{err}");
    }

    #[test]
    fn owner_pid_is_a_number_and_only_for_a_dialog() {
        let (code, _, err, _) = play(&["--result-pipe", "p", "--owner-pid", "x"], Ok(("cancel".into(), String::new())));
        assert_eq!((code, err.as_str()), (2, "fzt-picker-frontend: --owner-pid takes a process id, not \"x\"\n"));
        let (code, _, err, _) = play(&["--owner-pid", "4"], Ok(("cancel".into(), String::new())));
        assert_eq!((code, err.as_str()), (2, "fzt-picker-frontend: --owner-pid is for a dialog, with --result-pipe\n"));
    }

    #[cfg(windows)]
    #[test]
    fn waiting_on_a_process_returns_when_it_ends() {
        let mut child = std::process::Command::new("cmd").args(["/c", "exit 0"]).spawn().unwrap();
        wait_for_process(child.id());
        assert!(child.try_wait().unwrap().is_some());
        // One that's already gone answers at once.
        wait_for_process(child.id());
    }

    #[test]
    fn a_flag_missing_its_value_or_unknown_is_left_alone() {
        let (_, _, _, cfg) = play(&["--start-dir", "--bogus", "--title"], Ok(("cancel".into(), String::new())));
        let cfg = cfg.unwrap();
        assert_eq!(cfg.focused_dir, "--bogus");
        assert_eq!(cfg.title, "\u{F15B} File picker");
    }
}
