//! The info rows and the log (Go: info.go): what release this is, when it
//! was built (in Pacific time), where it runs from and where its checkout
//! is; and this PC's log, which never holds a path or a name, since it is
//! copied to the NAS.

use std::time::{Duration, SystemTime};

use fzt::gopath;
use logline::Logger;
use picker::stamp;

const UNSTAMPED: &str = "development build, not from CI";
const REPOS_ROOT: &str = r"D:\repos";
/// Points a test run's log somewhere else.
pub const DATA_ENV: &str = "FZT_FILES_DATA";

pub struct InfoLine {
    pub label: &'static str,
    pub value: String,
}

pub fn info_lines(now: SystemTime) -> Vec<InfoLine> {
    let or = |v: &str| if v.is_empty() { UNSTAMPED.to_string() } else { v.to_string() };
    let link = if !stamp::REPO.is_empty() && !stamp::SERVER.is_empty() {
        format!("{}/{}", stamp::SERVER.trim_end_matches('/'), stamp::REPO)
    } else {
        String::new()
    };
    vec![
        InfoLine { label: "Repo", value: or(stamp::REPO) },
        InfoLine { label: "Link", value: or(&link) },
        InfoLine { label: "Version", value: or(stamp::VERSION) },
        InfoLine { label: "Built", value: built_text(stamp::BUILD_TIME, now) },
        InfoLine { label: "Installed", value: installed_path() },
        InfoLine { label: "Checkout", value: checkout_text(stamp::REPO, REPOS_ROOT) },
    ]
}

/// When it was built, in Pacific time, and how long ago. The stamp is Unix
/// seconds (the Rust release suite's) or RFC 3339 (the Go builds').
pub fn built_text(stamp: &str, now: SystemTime) -> String {
    if stamp.is_empty() {
        return UNSTAMPED.into();
    }
    let built = if stamp.bytes().all(|b| b.is_ascii_digit()) {
        stamp.parse::<i64>().ok().and_then(|s| jiff::Timestamp::from_second(s).ok())
    } else {
        stamp.parse::<jiff::Timestamp>().ok()
    };
    let Some(built) = built else {
        return format!("unreadable build time {stamp:?}");
    };
    let Ok(pacific) = jiff::tz::TimeZone::get("America/Los_Angeles") else {
        return format!("{} UTC", built.to_zoned(jiff::tz::TimeZone::UTC).strftime("%b %-d, %-I:%M %p"));
    };
    let age = jiff::Timestamp::try_from(now)
        .ok()
        .and_then(|n| n.duration_since(built).try_into().ok())
        .unwrap_or(Duration::ZERO);
    format!("{} Pacific ({})", built.to_zoned(pacific).strftime("%b %-d, %Y, %-I:%M %p"), elapsed_text(age))
}

pub fn elapsed_text(age: Duration) -> String {
    let count = |n: u64, unit: &str| {
        let s = if n != 1 { "s" } else { "" };
        format!("{n} {unit}{s} ago")
    };
    let secs = age.as_secs();
    if secs < 60 {
        "just now".into()
    } else if secs < 3600 {
        count(secs / 60, "minute")
    } else if secs < 86_400 {
        count(secs / 3600, "hour")
    } else {
        count(secs / 86_400, "day")
    }
}

/// The running program's path, through the managed `current` junction to
/// its version folder.
fn installed_path() -> String {
    let path = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return format!("could not read the running program's path: {e}"),
    };
    match std::fs::canonicalize(&path) {
        Ok(p) => {
            let s = p.to_string_lossy();
            s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
        }
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

pub fn checkout_text(repo: &str, root: &str) -> String {
    if repo.is_empty() {
        return format!("{UNSTAMPED}, so its checkout is unknown");
    }
    let name = &repo[repo.rfind('/').map_or(0, |i| i + 1)..];
    let dir = gopath::join(&[root, name]);
    match std::fs::metadata(gopath::join(&[&dir, ".git"])) {
        Ok(_) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "no checkout on this PC".into(),
        Err(e) => format!("could not check {dir}: {e}"),
    }
}

/// This PC's log folder: %LOCALAPPDATA%\fzt-files, or FZT_FILES_DATA.
fn data_dir() -> String {
    if let Ok(dir) = std::env::var(DATA_ENV)
        && !dir.is_empty()
    {
        return dir;
    }
    match std::env::var("LocalAppData") {
        Ok(dir) if !dir.is_empty() => gopath::join(&[&dir, "fzt-files"]),
        _ => String::new(),
    }
}

pub fn log_path() -> String {
    let dir = data_dir();
    if dir.is_empty() {
        return String::new();
    }
    gopath::join(&[&dir, "fzt-files.log"])
}

/// This PC's log, in the estate's one line (logline): a level, a fixed
/// message and what varies as key=value fields. A line never holds a path
/// or a name.
pub fn app_log() -> Logger {
    Logger::open_file(log_path())
}

/// Logs a panic as Go's logline Panic did ("panic", its value and stack),
/// then lets it go on.
pub fn log_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let value = match info.payload().downcast_ref::<&str>() {
            Some(s) => s.to_string(),
            None => info.payload().downcast_ref::<String>().cloned().unwrap_or_default(),
        };
        let stack = std::backtrace::Backtrace::force_capture().to_string();
        app_log().error("panic", &[("value", &value), ("stack", &stack)]);
        previous(info);
    }));
}
