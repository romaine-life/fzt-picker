//! fzt-files: file management by chained command palettes. Pick a command
//! from a list, then fzt asks for each thing it needs, so there are no keys
//! to memorize. Another program skips the list and lands on one command with
//! `fzt-files rename <path>`.
//!
//! Exit codes: 0 done, 1 failed to start, 2 bad arguments, 130 cancelled.

use std::sync::{Arc, Mutex};

pub mod flow;
pub mod info;
pub mod ops;
#[cfg(test)]
mod tests;

use flow::{Command, FlowRef, TITLE, commands, home_config, home_items, new_flow};
use fzt::gopath;
use info::app_log;

pub const USAGE: &str = "fzt-files: file management by chained command palettes.

  fzt-files [--start-dir <in>]  Choose a command from the list
  fzt-files rename <path>       Rename this file or folder
  fzt-files move <path>         Move it: asks where
  fzt-files copy <path>         Copy it: asks where
  fzt-files delete <path>       Delete it: asks to confirm
  fzt-files new-folder [<in>]   Make a folder
  fzt-files help                This text

With a command given, the new path is printed when it's done.
Exit codes: 0 done, 1 failed to start, 2 bad arguments, 130 cancelled.
";

/// Why [`direct`] couldn't start.
#[derive(Debug, PartialEq, Eq)]
pub enum DirectError {
    /// The arguments don't name a command: the usage is shown.
    Usage,
    Failed(String),
}

/// Go's filepath.Abs: the path cleaned, against the working folder when
/// it is relative.
pub fn abs(path: &str) -> Result<String, String> {
    if is_abs(path) {
        return Ok(gopath::clean(path));
    }
    let wd = std::env::current_dir().map_err(|e| e.to_string())?;
    Ok(gopath::join(&[&wd.to_string_lossy(), path]))
}

/// Go's filepath.IsAbs on Windows: a drive and a root, or a UNC path.
fn is_abs(path: &str) -> bool {
    let b = path.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    if b.len() >= 2 && sep(b[0]) && sep(b[1]) {
        return true;
    }
    b.len() >= 3 && b[1] == b':' && sep(b[2])
}

/// The command the arguments name and its first answers. What the path is
/// on disk chooses between a command's file and folder forms.
pub fn direct(list: &[Command], args: &[String]) -> Result<(usize, Vec<String>), DirectError> {
    let find = |name: &str| list.iter().position(|c| c.name == name).expect("a command of that name");
    let verb = args[0].as_str();
    if verb == "new-folder" {
        return match args.len() {
            1 => Ok((find("new folder"), Vec::new())),
            2 => abs(&args[1]).map(|p| (find("new folder"), vec![p])).map_err(DirectError::Failed),
            _ => Err(DirectError::Usage),
        };
    }
    if !matches!(verb, "rename" | "move" | "copy" | "delete") || args.len() != 2 {
        return Err(DirectError::Usage);
    }
    let path = abs(&args[1]).map_err(DirectError::Failed)?;
    let info = match std::fs::symlink_metadata(&path) {
        Ok(i) => i,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(DirectError::Failed(format!("{path} doesn't exist")));
        }
        Err(e) => return Err(DirectError::Failed(format!("lstat {path}: {}", ops::plain(&e)))),
    };
    let kind = if info.is_dir() { " folder" } else { " file" };
    Ok((find(&format!("{verb}{kind}")), vec![path]))
}

/// Runs fzt-files on `args` (without the program name) and answers its
/// exit code.
pub fn run(args: &[String]) -> i32 {
    info::log_panics();
    if args.len() == 1 && matches!(args[0].as_str(), "help" | "--help" | "-h") {
        print!("{USAGE}");
        return 0;
    }
    let mut folder = match std::env::current_dir() {
        Ok(d) => d.to_string_lossy().into_owned(),
        Err(e) => {
            eprintln!("fzt-files: can't read this folder: {}", ops::plain(&e));
            return 1;
        }
    };
    let mut args = args.to_vec();
    if args.len() == 2 && args[0] == "--start-dir" {
        match abs(&args[1]) {
            Ok(f) if flow::is_folder(&f) => folder = f,
            _ => {
                eprintln!("fzt-files: {} isn't a folder", args[1]);
                return 1;
            }
        }
        args.clear();
    }
    let list = commands();
    let mut chosen = None;
    if !args.is_empty() {
        match direct(&list, &args) {
            Err(DirectError::Usage) => {
                eprint!("{USAGE}");
                return 2;
            }
            Err(DirectError::Failed(e)) => {
                eprintln!("fzt-files: {e}");
                return 1;
            }
            Ok(c) => chosen = Some(c),
        }
    }
    if chosen.is_none() {
        // One copy of the command list (FP-17): a second, started outside the
        // at menu, prints "fzt-files is already open" and exits 1 before the
        // terminal opens. A direct command is another app's one key and
        // stays outside it.
        one_copy::claim_or_exit("fzt-files");
    }
    let is_direct = chosen.is_some();
    app_log().info("start", &[("direct", &is_direct)]);
    set_window_title(TITLE);
    let items = if is_direct { Vec::new() } else { home_items(&list) };
    let slot: Arc<Mutex<Option<FlowRef>>> = Arc::new(Mutex::new(None));
    let (setup_slot, pick_slot) = (slot.clone(), slot.clone());
    let result = fzt::terminal::run_loop(
        items,
        home_config(),
        fzt::host::ENGINE_VERSION,
        move |live| {
            let f = new_flow(Arc::new(live.clone()), &folder, list, ops::Fs::default());
            if let Some((c, given)) = chosen {
                f.lock().expect("the flow").start_direct(c, given);
            }
            *setup_slot.lock().expect("the flow") = Some(f);
        },
        move |p, _| {
            let f = pick_slot.lock().expect("the flow").clone();
            if let Some(f) = f {
                f.lock().expect("the flow").on_pick(p);
            }
        },
    );
    if let Err(e) = result {
        app_log().error("the terminal wouldn't open", &[]);
        eprintln!("fzt-files: {e}");
        return 1;
    }
    let f = slot.lock().expect("the flow").clone().expect("the flow was set up");
    let f = f.lock().expect("the flow");
    if !f.output.is_empty() {
        println!("{}", f.output);
    }
    f.exit_code
}

/// Names the window: the person sees the app, not its path.
#[cfg(windows)]
fn set_window_title(text: &str) {
    use windows_sys::Win32::System::Console::SetConsoleTitleW;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { SetConsoleTitleW(wide.as_ptr()) };
}

#[cfg(not(windows))]
fn set_window_title(_text: &str) {}
