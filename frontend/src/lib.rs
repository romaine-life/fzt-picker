//! fzt-picker-frontend: the terminal picker. It opens fzt at the drive roots
//! (inside `--start-dir` when given), one folder at a time, and prints the
//! picked path. The `explore` at-command runs it with `--folders-only` and
//! opens the result in Explorer.
//!
//! ```text
//! fzt-picker-frontend [--folders-only] [--title <purpose>] [--start-dir <folder>]
//! fzt-picker-frontend --version
//! fzt-picker-frontend --debug-echo <path>
//! ```
//!
//! Exit codes: 0 picked (the path on standard output), 1 failed, 2 bad
//! arguments, 130 cancelled.

use std::io::Write;

use fzt::state::{Config, Item};
use picker::{Options, new_config, stamp, start_items};

/// How the picker ended: its kind (`select`, `cancel`) and output (the
/// picked path).
pub type Picked = Result<(String, String), String>;

/// Runs the picker on `args` (without the program name) and answers its
/// exit code.
pub fn run(args: &[String]) -> i32 {
    run_with(args, &mut std::io::stdout(), &mut std::io::stderr(), &mut |items, cfg| {
        bring_to_front();
        fzt::terminal::run(items, cfg, fzt::host::ENGINE_VERSION).map(|p| (p.kind, p.output)).map_err(|e| e.to_string())
    })
}

/// [`run`] writing to `out` and `err` and picking through `pick` (the
/// terminal, or a test's stand-in).
pub fn run_with(
    args: &[String],
    out: &mut dyn Write,
    err: &mut dyn Write,
    pick: &mut dyn FnMut(Vec<Item>, Config) -> Picked,
) -> i32 {
    let mut opts = Options::default();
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
    let items = start_items();
    if items.len() == 1 {
        let _ = writeln!(err, "fzt-picker-frontend: no items found");
        return 1;
    }
    let cfg = new_config(&opts);
    match pick(items, cfg) {
        Err(e) => {
            let _ = writeln!(err, "fzt-picker-frontend: {e}");
            1
        }
        Ok((kind, _)) if kind == "cancel" => 130,
        Ok((_, output)) => {
            let _ = writeln!(out, "{}", go_trim_space(&output));
            0
        }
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
        let code = run_with(&args(a), &mut out, &mut err, &mut |_, cfg| {
            seen = Some(cfg);
            picked.clone()
        });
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

    #[test]
    fn a_flag_missing_its_value_or_unknown_is_left_alone() {
        let (_, _, _, cfg) = play(&["--start-dir", "--bogus", "--title"], Ok(("cancel".into(), String::new())));
        let cfg = cfg.unwrap();
        assert_eq!(cfg.focused_dir, "--bogus");
        assert_eq!(cfg.title, "\u{F15B} File picker");
    }
}
