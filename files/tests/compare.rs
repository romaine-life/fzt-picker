//! fzt-files' command line against the Go program's: every case in `files/compare/cases.jsonl`
//! is a command line the last Go build (8781f08^) was run with, and its exit code, standard
//! output and standard error as Go gave them. `matches_go` runs the Rust build on each and
//! compares all three.
//!
//! Recording again, from a Go build of that commit (`git archive 8781f08^`,
//! `go build ./cmd/fzt-files`):
//! `GO_FZT_FILES=<its .exe> cargo test -p fzt-files --test compare record -- --ignored`.
//! `FZT_FILES_EXE=<an .exe>` runs `matches_go` on another build than this one.
//!
//! Only command lines that end on their own are cases: one naming a path that exists opens
//! the terminal. They are the ones that reach Go's `filepath.Abs` and stop: a path that
//! doesn't exist, can't be read, or isn't a folder, and the usage. Each runs in a fresh
//! folder holding `file.txt`, inside a fresh folder of its own. A case writes the first as
//! `{dir}`, the second as `{parent}` and their drive as `{drive}` (`{ldrive}` in lower case),
//! as the answers do, so neither depends on the drive or folder they ran in. Windows only, as
//! the program is.
//!
//! One difference is known, and only it is let through: a name Windows refuses (`a<b`) is
//! `lstat <path>: ...` here and `CreateFile <path>: ...` in Go, whose `os.Lstat` on Windows
//! names the call that failed. It goes when goos, the house's port of Go's file calls, has
//! `lstat` and fzt-files takes it.
#![cfg(windows)]

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const CASES: &[&[&str]] = &[
    &["help"],
    &["--help"],
    &["-h"],
    &["help", "x"],
    &["-h", "-h"],
    &["bogus"],
    &["rename"],
    &["RENAME", "missing"],
    &["rename", "a", "b"],
    &["move", "missing", "extra"],
    &["new-folder", "a", "b"],
    &["--start-dir"],
    &["--start-dir", "a", "b"],
    &["--start-dir", "missing"],
    &["--start-dir", "file.txt"],
    &["--start-dir", r"{dir}\file.txt"],
    &["--start-dir", r"{drive}\fzt-cmp-none"],
    &["rename", "missing"],
    &["move", r"sub\missing"],
    &["copy", "./missing"],
    &["delete", r"sub\..\missing"],
    &["rename", r".\x\..\..\fzt-cmp-none"],
    &["rename", "{drive}missing"],
    &["rename", r"{drive}sub\missing"],
    &["rename", r"\fzt-cmp-none"],
    &["rename", "/fzt-cmp-none"],
    &["rename", "missing."],
    &["rename", "missing "],
    &["rename", "missing. ."],
    &["rename", r"missing\."],
    &["rename", "missing//x/"],
    &["rename", r"{drive}\fzt-cmp-none\x"],
    &["rename", "{ldrive}/fzt-cmp-none//x/"],
    &["rename", r"{drive}\fzt-cmp-none\..\fzt-cmp-none2"],
    &["rename", r"\\?\{drive}\fzt-cmp-none\x"],
    &["rename", r"\\?\{drive}\fzt-cmp-none\..\x"],
    &["rename", r"\\.\{drive}\fzt-cmp-none\x"],
    &["rename", r"\??\{drive}\fzt-cmp-none\x"],
    &["rename", r"{dir}\missing"],
    &["rename", "{dir}/missing/"],
    &["rename", r"{dir}\\missing"],
    &["rename", r"~\missing"],
    &["rename", "%TEMP%"],
    &["rename", "a<b"],
    &["rename", "a|b"],
    &["rename", "a\"b"],
    &["rename", "fzt:cmp"],
    &["rename", r"file.txt\x"],
    &["rename", "é-missing"],
    &["delete", "missing"],
    &["copy", r"{dir}\sub\..\missing"],
];

#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
struct Case {
    args: Vec<String>,
    code: i32,
    stdout: String,
    stderr: String,
}

fn cases_file() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("compare").join("cases.jsonl")
}

/// The folder a case runs in, `w` inside a fresh folder of its own so that `..` from it is
/// ours too: both by their long names, as Windows gives a program's working folder.
fn fresh() -> (tempfile::TempDir, String, String) {
    let t = tempfile::tempdir().unwrap();
    let w = t.path().join("w");
    std::fs::create_dir(&w).unwrap();
    std::fs::write(w.join("file.txt"), "x").unwrap();
    let long = |p: &Path| {
        let long = std::fs::canonicalize(p).unwrap();
        let s = long.to_string_lossy();
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
    };
    let (dir, parent) = (long(&w), long(t.path()));
    (t, dir, parent)
}

/// `s` with each `drive` (`C:`) that starts a word written as `mark`: `found:` keeps its `d:`.
fn mask_drive(s: &str, drive: &str, mark: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(drive) {
        let before = rest[..i].chars().last().or(out.chars().last());
        let starts = before.is_none_or(|c| !c.is_alphanumeric());
        out.push_str(&rest[..i]);
        out.push_str(if starts { mark } else { drive });
        rest = &rest[i + drive.len()..];
    }
    out.push_str(rest);
    out
}

fn run(exe: &str, args: &[&str]) -> Case {
    let (_t, dir, parent) = fresh();
    let data = tempfile::tempdir().unwrap();
    let (drive, ldrive) = (dir[..2].to_string(), dir[..2].to_lowercase());
    let real: Vec<String> = args
        .iter()
        .map(|a| {
            a.replace("{dir}", &dir)
                .replace("{parent}", &parent)
                .replace("{drive}", &drive)
                .replace("{ldrive}", &ldrive)
        })
        .collect();
    let mut child = Command::new(exe)
        .args(&real)
        .current_dir(&dir)
        .env("FZT_FILES_DATA", data.path())
        .env("ONE_COPY_SCOPE", "fzt-files-compare")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            panic!("{args:?} didn't end on its own");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    let text = |b: &[u8]| {
        let s = String::from_utf8_lossy(b).replace(&dir, "{dir}").replace(&parent, "{parent}");
        mask_drive(&mask_drive(&s, &drive, "{drive}"), &ldrive, "{ldrive}")
    };
    Case {
        args: args.iter().map(|a| a.to_string()).collect(),
        code: out.status.code().unwrap(),
        stdout: text(&out.stdout),
        stderr: text(&out.stderr),
    }
}

#[test]
#[ignore = "records the Go build's answers: GO_FZT_FILES=<its .exe>"]
fn record() {
    let exe = std::env::var("GO_FZT_FILES").expect("GO_FZT_FILES names the Go build");
    let mut lines = String::new();
    for args in CASES {
        lines.push_str(&serde_json::to_string(&run(&exe, args)).unwrap());
        lines.push('\n');
    }
    std::fs::create_dir_all(cases_file().parent().unwrap()).unwrap();
    std::fs::write(cases_file(), lines).unwrap();
}

/// The known difference: the same answer but `lstat` for Go's `CreateFile`.
fn lstat_wording(go: &Case, rust: &Case) -> bool {
    let (gp, rp) = ("fzt-files: CreateFile ", "fzt-files: lstat ");
    go.code == rust.code
        && go.stdout == rust.stdout
        && go.stderr.strip_prefix(gp).is_some_and(|g| rust.stderr.strip_prefix(rp) == Some(g))
}

#[test]
fn matches_go() {
    let exe = std::env::var("FZT_FILES_EXE").unwrap_or_else(|_| env!("CARGO_BIN_EXE_fzt-files").to_string());
    let text = std::fs::read_to_string(cases_file()).unwrap();
    let want: Vec<Case> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(want.len(), CASES.len(), "cases.jsonl is recorded from CASES; record it again");
    let mut differ = Vec::new();
    let mut known = 0;
    for w in &want {
        let args: Vec<&str> = w.args.iter().map(String::as_str).collect();
        let got = run(&exe, &args);
        if &got != w && lstat_wording(w, &got) {
            known += 1;
        } else if &got != w {
            differ.push(format!("{:?}\n  go:   {:?}\n  rust: {:?}", w.args, w, got));
        }
    }
    println!("{} cases compared, {} differ, {known} only in lstat's wording", want.len(), differ.len());
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}
