//! The Go picker package's tests, carried over (items_test.go,
//! hidden_windows_test.go, hidden_darwin_test.go).

#[cfg(windows)]
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use fzt::provider::{TreeProvider, item_full_path};
use fzt::session::Session;

use super::*;

/// A temp folder by its long name (a runner's TEMP can be an 8.3 short
/// name, which no folder listing shows).
fn long_temp() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let long = std::fs::canonicalize(dir.path()).unwrap();
    let s = long.to_string_lossy();
    let p = PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string());
    (dir, p)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn drive_roots_original_is_openable_root() {
    let roots = drive_roots();
    assert!(!roots.is_empty(), "no roots");
    let sep = gopath::SEPARATOR.to_string();
    for r in roots {
        assert!(r.original.ends_with(&sep), "{}: {} lacks a trailing separator", r.fields[0], r.original);
        assert!(!r.original.ends_with(&sep.repeat(2)), "{}: {} has a doubled separator", r.fields[0], r.original);
        assert!(Path::new(&r.original).is_dir(), "{}: {} is not an openable folder", r.fields[0], r.original);
    }
}

#[cfg(windows)]
fn symlink_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[cfg(unix)]
fn symlink_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// The work Mac's /d is a symlink; the folder picker must show it and go in.
#[test]
fn folders_only_keeps_linked_folders() {
    let (_t, dir) = long_temp();
    std::fs::create_dir_all(dir.join("real").join("repos")).unwrap();
    if let Err(e) = symlink_dir(&dir.join("real"), &dir.join("d")) {
        eprintln!("symlinks unavailable here: {e}");
        return;
    }
    let p = DirProvider::new(true, "");
    assert!(
        p.load_children(&s(&dir)).iter().any(|it| it.fields[0] == "d" && it.has_children),
        "folder reached through a link is missing from a folders-only listing"
    );
    let inside = p.load_children(&s(&dir.join("d")));
    assert_eq!(inside.len(), 1);
    assert_eq!(inside[0].original, s(&dir.join("d").join("repos")));
}

#[test]
fn load_children_folders_only_and_full_paths() {
    let (_t, dir) = long_temp();
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::write(dir.join("file.txt"), b"").unwrap();
    let items = DirProvider::new(true, "").load_children(&s(&dir));
    assert_eq!(items.len(), 1, "folders-only");
    assert_eq!(items[0].fields[0], "sub");
    assert_eq!(items[0].original, s(&dir.join("sub")));
    assert_eq!(DirProvider::new(false, "").load_children(&s(&dir)).len(), 2, "files and folders");
}

#[test]
fn config_names_the_mode_and_purpose() {
    assert_eq!(new_config(&Options::default()).title, "\u{F15B} File picker");
    let cfg = new_config(&Options { folders_only: true, title: "Launch Claude in".into(), ..Default::default() });
    assert_eq!(cfg.title, "\u{F024B} Folder picker \u{b7} Launch Claude in");
    assert!(cfg.scoped_view && cfg.folders_only && cfg.hide_palette && cfg.border);
    assert_eq!((cfg.header_lines, cfg.nth.clone(), cfg.depth_penalty), (1, vec![1], 5));
    assert_eq!((default_title(true), default_title(false)), ("Pick a folder", "Pick a file"));
}

/// dir\hid\inner and dir\other, with hid and other hidden.
#[cfg(windows)]
fn hidden_tree() -> (tempfile::TempDir, PathBuf) {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW,
    };
    let (t, dir) = long_temp();
    std::fs::create_dir_all(dir.join("hid").join("inner")).unwrap();
    std::fs::create_dir_all(dir.join("other")).unwrap();
    for name in ["hid", "other"] {
        let wide: Vec<u16> = s(&dir.join(name)).encode_utf16().chain(std::iter::once(0)).collect();
        assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_HIDDEN) }, 0);
    }
    (t, dir)
}

#[cfg(windows)]
fn names(items: &[Item]) -> HashSet<String> {
    items.iter().map(|it| it.fields[0].clone()).collect()
}

#[cfg(windows)]
#[test]
fn start_path_shows_its_hidden_folders() {
    let (_t, dir) = hidden_tree();
    let got = names(&DirProvider::new(true, &s(&dir.join("hid").join("inner"))).load_children(&s(&dir)));
    assert!(got.contains("hid"), "hidden folder on the start path is missing");
    assert!(!got.contains("other"), "hidden folder off the start path is shown");
    let got = names(&DirProvider::new(true, "").load_children(&s(&dir)));
    assert!(!got.contains("hid") && !got.contains("other"), "no start folder: hidden folders shown: {got:?}");
}

/// The file dialog's session, given an app's start folder inside a hidden
/// one, opens there with nothing in the title but the mode.
#[cfg(windows)]
#[test]
fn opens_inside_a_hidden_start_folder() {
    let (_t, dir) = hidden_tree();
    let inner = s(&dir.join("hid").join("inner"));
    let cfg = new_config(&Options { folders_only: true, start_dir: inner.clone(), ..Default::default() });
    let sess = Session::new(start_items(), cfg, 90, 20, "v0.0.0-test");
    let st = sess.state();
    let ctx = st.top();
    assert_eq!(item_full_path(ctx, ctx.scope.last().unwrap().parent_idx), inner);
    assert_eq!(st.title_override, "");
}

/// A start folder that isn't there opens at the last folder found and says so.
#[cfg(windows)]
#[test]
fn missing_start_folder_says_so() {
    let (_t, dir) = hidden_tree();
    let missing = s(&dir.join("gone"));
    let cfg = new_config(&Options { folders_only: true, start_dir: missing.clone(), ..Default::default() });
    let sess = Session::new(start_items(), cfg, 90, 20, "v0.0.0-test");
    assert_eq!(sess.state().title_override, format!("no folder {missing}"));
}

#[cfg(target_os = "macos")]
#[test]
fn darwin_hidden_files() {
    let (_t, dir) = long_temp();
    for name in ["shown", ".dotted", "flagged"] {
        std::fs::create_dir(dir.join(name)).unwrap();
    }
    let c = std::ffi::CString::new(s(&dir.join("flagged"))).unwrap();
    assert_eq!(unsafe { libc::chflags(c.as_ptr(), 0x8000) }, 0);
    std::os::unix::fs::symlink(dir.join("missing"), dir.join("broken")).unwrap();
    let items = DirProvider::new(false, "").load_children(&s(&dir));
    let got: Vec<&str> = items.iter().map(|it| it.fields[0].as_str()).collect();
    assert_eq!(got, vec!["shown"]);
}

/// With FZT_PICKER_FRAMES naming frames the Go fzt-picker's session wrote
/// (a start folder, a size and scripted keys over the real disk), plays the
/// same keys here and fails on the first frame, cursor, action or picked
/// path that differs: how the two were compared side by side.
#[test]
fn real_folders_named_by_fzt_picker_frames() {
    use fzt::input::Key;
    let Ok(file) = std::env::var("FZT_PICKER_FRAMES") else { return };
    #[derive(serde::Deserialize)]
    struct Step {
        key: String,
        #[serde(default)]
        shift: bool,
        ansi: String,
        cx: isize,
        cy: isize,
        action: String,
        original: String,
    }
    #[derive(serde::Deserialize)]
    struct Scenario {
        folders: bool,
        start: String,
        w: isize,
        h: isize,
        steps: Vec<Step>,
    }
    let scenarios: Vec<Scenario> = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let (mut steps, mut differ) = (0, Vec::new());
    for (n, sc) in scenarios.iter().enumerate() {
        let cfg = new_config(&Options { folders_only: sc.folders, start_dir: sc.start.clone(), title: String::new() });
        let mut sess = Session::new(start_items(), cfg, sc.w, sc.h, "v0.0.0-compare");
        for st in &sc.steps {
            steps += 1;
            let (action, original) = if st.key == "open" {
                (String::new(), String::new())
            } else {
                let (key, ch) = match st.key.as_str() {
                    "up" => (Key::Up, '\0'),
                    "down" => (Key::Down, '\0'),
                    "left" => (Key::Left, '\0'),
                    "right" => (Key::Right, '\0'),
                    "enter" => (Key::Enter, '\0'),
                    "esc" => (Key::Escape, '\0'),
                    "bs" => (Key::Backspace, '\0'),
                    "tab" => (Key::Tab, '\0'),
                    "backtab" => (Key::Backtab, '\0'),
                    "del" => (Key::Delete, '\0'),
                    "home" => (Key::Home, '\0'),
                    "end" => (Key::End, '\0'),
                    "pgup" => (Key::PgUp, '\0'),
                    "pgdn" => (Key::PgDn, '\0'),
                    "ctrlc" => (Key::CtrlC, '\0'),
                    "ctrlu" => (Key::CtrlU, '\0'),
                    k => (Key::Rune, k.strip_prefix("c:").unwrap().chars().next().unwrap()),
                };
                let (_, res) = sess.handle_key(key, ch, st.shift);
                (res.action, res.item.map(|i| i.original).unwrap_or_default())
            };
            sess.state_mut().pulse_until = 0;
            let f = sess.render();
            if f.ansi != st.ansi
                || (f.cursor_x, f.cursor_y) != (st.cx, st.cy)
                || action != st.action
                || original != st.original
            {
                differ.push(format!(
                    "scenario {n} ({:?}, folders {}, {}x{}), after {:?}: Rust {:?} {:?} cursor {},{}; Go {:?} {:?} cursor {},{}\n  Rust:\n{}\n  Go:\n{}",
                    sc.start, sc.folders, sc.w, sc.h, st.key, action, original, f.cursor_x, f.cursor_y,
                    st.action, st.original, st.cx, st.cy, fzt::ansi::strip_ansi(&f.ansi), fzt::ansi::strip_ansi(&st.ansi)
                ));
                break;
            }
        }
    }
    eprintln!("{} scenarios, {steps} frames compared, {} differ", scenarios.len(), differ.len());
    assert!(differ.is_empty(), "{}", differ.iter().take(3).cloned().collect::<Vec<_>>().join("\n"));
}
