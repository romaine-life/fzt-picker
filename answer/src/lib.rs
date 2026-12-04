//! What the file dialog's picker pane says to the app that opened the dialog.
//!
//! The hook (in the app) makes a named pipe and opens a window in the `system`
//! session running `fzt-picker-frontend --result-pipe <name>`. The picker
//! connects at start, and when it ends it writes one line, [`Answer::line`]:
//! `pick\t<path>` or `cancel`. It then reads until the hook closes the pipe, so
//! its window stays until the hook has put at-terminal back on what it showed
//! before. A pipe that closes with no line (the pane was closed, the picker
//! crashed) is a cancel.

/// How the picker ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The full path of what was picked.
    Pick(String),
    Cancel,
}

/// The most a line may be: a path is at most 32,767 UTF-16 units, which is
/// at most 3 bytes each in UTF-8, plus the word and the tab.
pub const MAX_LINE: usize = 32_767 * 3 + 16;

impl Answer {
    /// The line sent on the pipe, ending in `\n`.
    pub fn line(&self) -> String {
        match self {
            Answer::Pick(path) => format!("pick\t{path}\n"),
            Answer::Cancel => "cancel\n".into(),
        }
    }

    /// Reads a line from the pipe (without its `\n`). Anything else, an empty
    /// path included, is an error naming what came.
    pub fn parse(line: &str) -> Result<Answer, String> {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line == "cancel" {
            return Ok(Answer::Cancel);
        }
        match line.strip_prefix("pick\t") {
            Some(path) if !path.is_empty() && !path.contains('\n') => Ok(Answer::Pick(path.to_string())),
            _ => Err(format!("not an answer: {:?}", truncate(line, 80))),
        }
    }
}

/// The pipe's full name for its short name: `\\.\pipe\<name>`.
pub fn pipe_path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

/// A pipe name for one dialog: the app's process and a number the app counts
/// up, so two dialogs in one app, or in two apps, never share one.
pub fn pipe_name(pid: u32, serial: u64) -> String {
    format!("fzt-picker-dialog-{pid}-{serial}")
}

fn truncate(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_go_and_come_back() {
        for a in [Answer::Pick(r"D:\repos\fzt picker\ünï.txt".into()), Answer::Cancel] {
            assert_eq!(Answer::parse(&a.line()), Ok(a));
        }
        assert_eq!(Answer::Pick(r"C:\x".into()).line(), "pick\tC:\\x\n");
        assert_eq!(Answer::parse("cancel\r\n"), Ok(Answer::Cancel));
    }

    #[test]
    fn anything_else_is_refused() {
        assert!(Answer::parse("").is_err());
        assert!(Answer::parse("pick\t").is_err());
        assert!(Answer::parse(r"pick C:\x").is_err());
        assert!(Answer::parse("select\tC:\\x").is_err());
    }

    #[test]
    fn names() {
        assert_eq!(pipe_name(42, 3), "fzt-picker-dialog-42-3");
        assert_eq!(pipe_path("a"), r"\\.\pipe\a");
    }
}
