//! The Go fzt-files tests, carried over (ops_test.go, flow_test.go).

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use fzt::state::{Config, Item, PANEL_FAILED, PANEL_OK, State};
use fzt::terminal::Pick;

use crate::flow::{self, Flow, FlowRef, Menu, TITLE, WAITING, commands, new_flow, stem_length};
use crate::ops::{self, Fs, Job, OpError, PART_SUFFIX};
use crate::{DirectError, direct};

/// FZT_FILES_DATA is process-wide; every test that may log points it at one
/// folder of its own for the whole run.
fn quiet_log() {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: every test sets it to the same value before any reads it.
    unsafe { std::env::set_var(crate::info::DATA_ENV, dir.path()) };
}

fn temp() -> (tempfile::TempDir, String) {
    let t = tempfile::tempdir().unwrap();
    let long = std::fs::canonicalize(t.path()).unwrap();
    let s = long.to_string_lossy();
    let p = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
    (t, p)
}

fn join(a: &str, b: &str) -> String {
    fzt::gopath::join(&[a, b])
}

fn write(path: &str, text: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn job() -> Job {
    Job { stop: Arc::new(AtomicBool::new(false)), report: Box::new(|_, _| {}), fs: Fs::default() }
}

#[test]
fn rename_never_replaces_a_file() {
    let (_t, dir) = temp();
    write(&join(&dir, "a.wav"), "a");
    write(&join(&dir, "b.wav"), "b");
    let err = ops::rename_entry(&Fs::default(), &join(&dir, "a.wav"), "b.wav").unwrap_err();
    assert!(err.text().contains("already a b.wav"), "{err:?}");
    assert_eq!((read(&join(&dir, "a.wav")), read(&join(&dir, "b.wav"))), ("a".into(), "b".into()));
}

#[test]
fn rename_moves_the_name_and_can_change_case() {
    let (_t, dir) = temp();
    write(&join(&dir, "a.wav"), "a");
    let target = ops::rename_entry(&Fs::default(), &join(&dir, "a.wav"), "A.WAV").unwrap();
    assert_eq!(fzt::gopath::base(&target), "A.WAV");
    let names: Vec<String> =
        std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["A.WAV".to_string()]);
}

#[test]
fn rename_refuses_bad_names() {
    let (_t, dir) = temp();
    let path = join(&dir, "a.wav");
    write(&path, "a");
    let part = format!("x{PART_SUFFIX}");
    for name in ["..", r"x\y", "x/y", "x:y", "x?", "x.", "x ", "x\u{1}y", "a.wav", part.as_str()] {
        assert!(ops::rename_entry(&Fs::default(), &path, name).is_err(), "{name:?} was accepted");
    }
    assert_eq!(read(&path), "a");
}

#[cfg(windows)]
#[test]
fn drives_are_refused() {
    let (_t, dir) = temp();
    assert!(ops::rename_entry(&Fs::default(), r"D:\", "x").is_err(), "rename took a drive");
    assert!(ops::move_entry(&mut job(), r"D:\", &dir).is_err(), "move took a drive");
    assert!(ops::delete_entry(r"D:\").is_err(), "delete took a drive");
}

#[test]
fn move_within_a_drive() {
    let (_t, dir) = temp();
    let source = join(&dir, "a.wav");
    write(&source, "a");
    let folder = join(&dir, "sub");
    std::fs::create_dir(&folder).unwrap();
    let target = ops::move_entry(&mut job(), &source, &folder).unwrap();
    assert_eq!(read(&target), "a");
    assert!(!ops::exists(&source));
}

#[test]
fn move_and_copy_refuse_to_replace_and_to_nest() {
    let (_t, dir) = temp();
    write(&join(&dir, "a.wav"), "new");
    write(&join(&join(&dir, "sub"), "a.wav"), "old");
    let (source, folder) = (join(&dir, "a.wav"), join(&dir, "sub"));
    assert!(ops::move_entry(&mut job(), &source, &folder).is_err(), "move replaced a file");
    assert!(ops::copy_entry(&mut job(), &source, &folder).is_err(), "copy replaced a file");
    assert_eq!((read(&join(&folder, "a.wav")), read(&source)), ("old".into(), "new".into()));
    assert!(ops::move_entry(&mut job(), &folder, &folder).is_err(), "a folder moved into itself");
    assert!(ops::copy_entry(&mut job(), &folder, &join(&folder, "deeper")).is_err(), "a folder copied into itself");
    assert!(ops::copy_entry(&mut job(), &source, &dir).is_err(), "copy into its own folder replaced it");
}

#[test]
fn inside_is_not_fooled_by_a_shared_prefix() {
    assert!(!ops::inside(r"D:\music2", r"D:\music"));
    assert!(ops::inside(r"D:\MUSIC\a", r"d:\music") && ops::inside(r"D:\a", r"D:\"));
}

#[test]
fn copy_folder_keeps_contents_and_times_and_reports() {
    let (_t, dir) = temp();
    let source = join(&dir, "take");
    write(&join(&source, "a.wav"), "aaa");
    write(&join(&join(&source, "deep"), "b.wav"), "bb");
    let stamp = SystemTime::UNIX_EPOCH + Duration::from_secs(1_577_934_245); // 2020-01-02 03:04:05 UTC
    std::fs::File::options().write(true).open(join(&source, "a.wav")).unwrap().set_modified(stamp).unwrap();
    assert!(ops::copy_entry(&mut job(), &source, &dir).is_err(), "copied a folder over itself");
    let folder = join(&dir, "to");
    std::fs::create_dir(&folder).unwrap();
    let seen = Arc::new(Mutex::new((0, 0)));
    let s = seen.clone();
    let mut j = Job { report: Box::new(move |d, n| *s.lock().unwrap() = (d, n)), ..job() };
    let target = ops::copy_entry(&mut j, &source, &folder).unwrap();
    assert_eq!(read(&join(&join(&target, "deep"), "b.wav")), "bb");
    assert_eq!(*seen.lock().unwrap(), (5, 5));
    let modified = std::fs::metadata(join(&target, "a.wav")).unwrap().modified().unwrap();
    assert_eq!(modified, stamp);
    assert!(ops::exists(&join(&source, "a.wav")), "copy removed the source");
    assert!(!ops::exists(&format!("{target}{PART_SUFFIX}")), "a part folder was left behind");
}

#[test]
fn stopped_copy_leaves_nothing_behind() {
    let (_t, dir) = temp();
    let source = join(&dir, "take");
    write(&join(&source, "a.wav"), &"x".repeat(3 << 20));
    let folder = join(&dir, "to");
    std::fs::create_dir(&folder).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let mut j = Job { stop, report: Box::new(move |_, _| s.store(true, Ordering::SeqCst)), fs: Fs::default() };
    assert_eq!(ops::copy_entry(&mut j, &source, &folder), Err(OpError::Stopped));
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "left behind");
    assert!(ops::exists(&join(&source, "a.wav")), "the source went");
}

/// A second drive, as Windows reports it: the first move is refused, so the
/// command copies and then removes the source.
fn second_drive() -> Fs {
    let calls = Arc::new(AtomicUsize::new(0));
    Fs {
        move_file: Arc::new(move |from, to| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(io::Error::from_raw_os_error(17)); // ERROR_NOT_SAME_DEVICE
            }
            ops::move_file(from, to)
        }),
        ..Fs::default()
    }
}

#[test]
fn move_across_drives_copies_then_removes() {
    let (_t, dir) = temp();
    let source = join(&dir, "take");
    write(&join(&source, "a.wav"), "a");
    let folder = join(&dir, "to");
    std::fs::create_dir(&folder).unwrap();
    let mut j = Job { fs: second_drive(), ..job() };
    let target = ops::move_entry(&mut j, &source, &folder).unwrap();
    assert_eq!(read(&join(&target, "a.wav")), "a");
    assert!(!ops::exists(&source));
}

#[test]
fn move_across_drives_keeps_the_source_when_stopped() {
    let (_t, dir) = temp();
    let source = join(&dir, "a.wav");
    write(&source, &"x".repeat(3 << 20));
    let folder = join(&dir, "to");
    std::fs::create_dir(&folder).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let mut j = Job { stop, report: Box::new(move |_, _| s.store(true, Ordering::SeqCst)), fs: second_drive() };
    assert_eq!(ops::move_entry(&mut j, &source, &folder), Err(OpError::Stopped));
    assert!(ops::exists(&source) && !ops::exists(&join(&folder, "a.wav")));
}

#[test]
fn copy_refuses_a_folder_holding_a_link() {
    let (_t, dir) = temp();
    let source = join(&dir, "take");
    write(&join(&source, "a.wav"), "a");
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&dir, join(&source, "loop"));
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&dir, join(&source, "loop"));
    if made.is_err() {
        eprintln!("this account can't make links");
        return;
    }
    let folder = join(&dir, "to");
    std::fs::create_dir(&folder).unwrap();
    let err = ops::copy_entry(&mut job(), &source, &folder).unwrap_err();
    assert_eq!(err.log_reason(), "link");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "left behind");
}

#[test]
fn new_folder_refuses_a_taken_name() {
    let (_t, dir) = temp();
    let target = ops::new_folder(&dir, "songs").unwrap();
    assert!(flow::is_folder(&target));
    assert!(ops::new_folder(&dir, "songs").is_err(), "made the same folder twice");
}

#[test]
fn log_reason_never_holds_a_path() {
    let path = r"D:\Music\secret.wav";
    for err in [
        OpError::Refusal { reason: "name taken", text: format!("There's already a {path}") },
        OpError::Failed(format!("Couldn't copy it: {path}")),
        OpError::Stopped,
    ] {
        assert!(!err.log_reason().contains("secret"), "{err:?}");
    }
}

#[cfg(windows)]
#[test]
fn errors_are_worded_as_go_words_them() {
    assert_eq!(ops::errno_text(5), "Access is denied.");
    assert_eq!(ops::errno_text(2), "The system cannot find the file specified.");
    assert_eq!(ops::errno_text(0xDEAD_BEEF), "winapi error #3735928559");
}

/// Records what the flow asks of the menu. Updates are queued and run in
/// order, as the real menu runs them, by whichever thread finds the queue
/// idle.
/// The state has a lock of its own, held for the whole of each update, so a
/// test never reads it halfway through one.
#[derive(Default)]
struct FakeMenu {
    seen: Mutex<Seen>,
    state: Mutex<State>,
    queue: Mutex<VecDeque<Update>>,
    pumping: AtomicBool,
    closed: AtomicBool,
}

type Update = Box<dyn FnOnce(&mut State) + Send>;

#[derive(Default)]
struct Seen {
    titles: Vec<String>,
    asked: Vec<String>,
    sel: isize,
    items: Vec<Item>,
}

impl FakeMenu {
    fn title(&self) -> String {
        self.seen.lock().unwrap().titles.last().cloned().unwrap_or_default()
    }

    fn items(&self) -> Vec<Item> {
        self.seen.lock().unwrap().items.clone()
    }

    fn panel(&self) -> (i32, String) {
        let st = self.state.lock().unwrap();
        (st.panel.style, st.panel.lines.join(" "))
    }
}

impl Menu for FakeMenu {
    fn show(&self, items: Vec<Item>, cfg: Config) {
        let mut s = self.seen.lock().unwrap();
        s.items = items;
        s.titles.push(cfg.title);
    }
    fn ask(&self, _hint: &str, text: &str, selected: isize) {
        let mut s = self.seen.lock().unwrap();
        s.asked.push(text.into());
        s.sel = selected;
    }
    fn update(&self, f: Box<dyn FnOnce(&mut State) + Send>) {
        self.queue.lock().unwrap().push_back(f);
        if self.pumping.swap(true, Ordering::SeqCst) {
            return;
        }
        loop {
            let next = self.queue.lock().unwrap().pop_front();
            let Some(f) = next else { break };
            f(&mut self.state.lock().unwrap());
        }
        self.pumping.store(false, Ordering::SeqCst);
    }
    fn on_abort(&self, _f: Option<Box<dyn FnMut() + Send>>) {}
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

fn begin(folder: &str, fs: Fs) -> (FlowRef, Arc<FakeMenu>) {
    quiet_log();
    let m = Arc::new(FakeMenu::default());
    let f = new_flow(m.clone(), folder, commands(), fs);
    f.lock().unwrap().home();
    (f, m)
}

fn pick(f: &FlowRef, p: Pick) {
    f.lock().unwrap().on_pick(p);
}

fn pick_row(m: &FakeMenu, name: &str) -> Pick {
    let item = m.items().into_iter().find(|i| i.fields.first().map(String::as_str) == Some(name));
    Pick { kind: "select".into(), output: name.into(), item, ..Default::default() }
}

fn path(p: &str) -> Pick {
    Pick { kind: "select".into(), output: p.into(), ..Default::default() }
}

fn input(text: &str) -> Pick {
    Pick { kind: "input".into(), text: text.into(), ..Default::default() }
}

fn cancel() -> Pick {
    Pick { kind: "cancel".into(), ..Default::default() }
}

/// Lets a run's thread finish: the title comes back and the menu thaws.
fn wait(m: &FakeMenu, want: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let titled = m.title() == want;
        if titled && !m.state.lock().unwrap().frozen {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("title = {:?}, want {want:?}", m.title());
}

fn wait_closed(m: &FakeMenu) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !m.closed.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(m.closed.load(Ordering::SeqCst), "the menu wasn't closed");
}

#[test]
fn rename_file_walks_the_sentence_and_keeps_the_extension() {
    let (_t, dir) = temp();
    let source = join(&dir, "2026-11-07 00-24-32.wav");
    write(&source, "a");
    let (f, m) = begin(&dir, Fs::default());
    pick(&f, pick_row(&m, "rename file"));
    assert_eq!(m.title(), format!("rename {WAITING}"));
    pick(&f, path(&source));
    assert_eq!(m.title(), format!("rename 2026-11-07 00-24-32.wav to {WAITING}"));
    {
        let s = m.seen.lock().unwrap();
        assert_eq!((s.asked[0].as_str(), s.sel), ("2026-11-07 00-24-32.wav", 19));
    }
    pick(&f, input("verse.wav"));
    wait(&m, TITLE);
    assert_eq!(read(&join(&dir, "verse.wav")), "a");
    assert_eq!(m.panel().0, PANEL_OK);
}

#[test]
fn rename_folder_selects_the_whole_name() {
    assert_eq!(stem_length("my.songs", false), 8);
    assert_eq!(stem_length(".gitignore", true), 10);
    assert_eq!(stem_length("été.wav", true), 3, "selection counts characters");
}

#[test]
fn escape_walks_back_one_blank_at_a_time() {
    let (_t, dir) = temp();
    let (f, m) = begin(&dir, Fs::default());
    pick(&f, pick_row(&m, "move file"));
    pick(&f, path(&join(&dir, "a.wav")));
    assert_eq!(m.title(), format!("move a.wav to {WAITING}"));
    pick(&f, cancel());
    assert_eq!(m.title(), format!("move {WAITING}"));
    pick(&f, cancel());
    assert_eq!(m.title(), TITLE);
    assert!(f.lock().unwrap().current.is_none());
    pick(&f, cancel());
    assert!(m.closed.load(Ordering::SeqCst), "Escape on the command list should close the app");
}

#[test]
fn a_failed_rename_asks_again_with_the_reason() {
    let (_t, dir) = temp();
    write(&join(&dir, "a.wav"), "a");
    write(&join(&dir, "b.wav"), "b");
    let (f, m) = begin(&dir, Fs::default());
    pick(&f, pick_row(&m, "rename file"));
    pick(&f, path(&join(&dir, "a.wav")));
    pick(&f, input("b.wav"));
    wait(&m, &format!("rename a.wav to {WAITING}"));
    assert_eq!(m.seen.lock().unwrap().asked.len(), 2);
    let (style, text) = m.panel();
    assert_eq!(style, PANEL_FAILED);
    assert!(text.contains("already a b.wav"), "{text}");
}

fn opener(opened: Arc<Mutex<Vec<String>>>, fail: bool) -> Fs {
    Fs {
        shell_open: Arc::new(move |p| {
            if fail {
                return Err(io::Error::from_raw_os_error(5)); // ERROR_ACCESS_DENIED
            }
            opened.lock().unwrap().push(p.to_string());
            Ok(())
        }),
        ..Fs::default()
    }
}

#[test]
fn open_hands_the_file_to_windows_and_comes_back_to_the_list() {
    let (_t, dir) = temp();
    let source = join(&dir, "take.wav");
    write(&source, "a");
    let opened = Arc::new(Mutex::new(Vec::new()));
    let (_t2, elsewhere) = temp();
    let (f, m) = begin(&elsewhere, opener(opened.clone(), false));
    pick(&f, pick_row(&m, "open file"));
    assert_eq!(m.title(), format!("open {WAITING}"));
    pick(&f, path(&source));
    wait(&m, TITLE);
    assert_eq!(*opened.lock().unwrap(), vec![source]);
    assert_eq!(m.panel().0, PANEL_OK);
    assert_eq!(f.lock().unwrap().folder, dir);
}

#[test]
fn a_failed_open_says_why_and_asks_for_the_file_again() {
    let (_t, dir) = temp();
    let source = join(&dir, "take.wav");
    write(&source, "a");
    let (f, m) = begin(&dir, opener(Arc::default(), true));
    pick(&f, pick_row(&m, "open file"));
    pick(&f, path(&source));
    wait(&m, &format!("open {WAITING}"));
    let (style, text) = m.panel();
    assert_eq!(style, PANEL_FAILED);
    assert!(text.contains("Windows wouldn't open it"), "{text}");
}

#[test]
fn delete_asks_first_and_keep_it_leaves_the_file() {
    let (_t, dir) = temp();
    let source = join(&dir, "a.wav");
    write(&source, "a");
    let (f, m) = begin(&dir, Fs::default());
    pick(&f, pick_row(&m, "delete file"));
    pick(&f, path(&source));
    assert_eq!(m.title(), format!("delete a.wav {WAITING}"));
    pick(&f, pick_row(&m, "Keep it"));
    assert_eq!(m.title(), format!("delete {WAITING}"));
    assert!(ops::exists(&source));
}

#[test]
fn direct_command_ends_the_program_and_gives_the_path() {
    let (_t, dir) = temp();
    let source = join(&dir, "a.wav");
    write(&source, "a");
    quiet_log();
    let list = commands();
    let (c, given) = direct(&list, &["rename".into(), source.clone()]).unwrap();
    assert_eq!(list[c].name, "rename file");
    let m = Arc::new(FakeMenu::default());
    let f = new_flow(m.clone(), &dir, list, Fs::default());
    f.lock().unwrap().start_direct(c, given);
    assert_eq!(m.title(), format!("rename a.wav to {WAITING}"));
    pick(&f, input("b.wav"));
    wait_closed(&m);
    let flow = f.lock().unwrap();
    assert_eq!((flow.output.as_str(), flow.exit_code), (join(&dir, "b.wav").as_str(), 0));
}

#[test]
fn direct_cancel_exits_without_going_to_the_list() {
    let (_t, dir) = temp();
    let source = join(&dir, "take");
    std::fs::create_dir(&source).unwrap();
    quiet_log();
    let list = commands();
    let (c, given) = direct(&list, &["move".into(), source]).unwrap();
    assert_eq!(list[c].name, "move folder");
    let m = Arc::new(FakeMenu::default());
    let f = new_flow(m.clone(), &dir, list, Fs::default());
    f.lock().unwrap().start_direct(c, given);
    pick(&f, cancel());
    assert!(m.closed.load(Ordering::SeqCst), "Escape should end a direct command");
    let flow: std::sync::MutexGuard<Flow> = f.lock().unwrap();
    assert_eq!((flow.exit_code, flow.output.as_str()), (130, ""));
}

#[test]
fn direct_arguments() {
    let list = commands();
    let (_t, dir) = temp();
    let missing = join(&dir, "missing");
    match direct(&list, &["rename".into(), missing]) {
        Err(DirectError::Failed(e)) => assert!(e.contains("doesn't exist"), "{e}"),
        other => panic!("{:?}", other.map(|r| r.0)),
    }
    for args in [&["rename"][..], &["explode", "x"], &["move", "a", "b"], &["new-folder", "a", "b"]] {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert_eq!(direct(&list, &args).map(|r| r.0), Err(DirectError::Usage), "{args:?}");
    }
    let (c, given) = direct(&list, &["new-folder".into()]).unwrap();
    assert_eq!((list[c].name, given.len()), ("new folder", 0));
}

#[test]
fn every_row_on_the_list_does_something() {
    let (_t, dir) = temp();
    let (f, m) = begin(&dir, Fs::default());
    for item in m.items() {
        assert!(item.action.as_ref().is_some_and(|a| !a.target.is_empty()), "{:?} has no action", item.fields);
    }
    pick(&f, pick_row(&m, "info"));
    assert!(m.title().starts_with(&format!("{TITLE} info")), "{}", m.title());
    pick(&f, cancel());
    assert_eq!(m.title(), TITLE);
}

#[test]
fn log_lines_are_the_standard_line_and_hold_no_newline() {
    quiet_log();
    let path = crate::info::log_path();
    crate::info::app_log().error("command failed", &[("command", &"rename"), ("reason", &"name\ntaken")]);
    let data = std::fs::read_to_string(&path).unwrap();
    // Other tests log to the same file. This line is among them, written on
    // one line with its newline escaped, and reads back as a standard line.
    let line = data
        .lines()
        .find(|l| l.ends_with(r#"command=rename reason="name\ntaken""#))
        .unwrap_or_else(|| panic!("{data}"));
    let entry = logline::parse(line).unwrap();
    assert_eq!((entry.level, entry.message.as_str()), (logline::Level::Error, "command failed"));
}

#[test]
fn info_times_as_go_writes_them() {
    let built = SystemTime::UNIX_EPOCH + Duration::from_secs(1_795_125_600); // 2026-11-19 22:00 UTC
    let now = built + Duration::from_secs(3 * 3600 + 5);
    assert_eq!(crate::info::built_text("1795125600", now), "Nov 19, 2026, 2:00 PM Pacific (3 hours ago)");
    assert_eq!(crate::info::built_text("2026-11-19T22:00:00.000Z", built), "Nov 19, 2026, 2:00 PM Pacific (just now)");
    assert_eq!(crate::info::built_text("", now), "development build, not from CI");
    assert_eq!(crate::info::elapsed_text(Duration::from_secs(61)), "1 minute ago");
    assert_eq!(crate::info::elapsed_text(Duration::from_secs(2 * 86_400)), "2 days ago");
    assert_eq!(
        crate::info::checkout_text("", r"D:\repos"),
        "development build, not from CI, so its checkout is unknown"
    );
}

/// With FZT_FILES_CMP naming the cases the Go fzt-files recorded (an
/// operation or the command line's arguments on a fixed tree: its result,
/// error, log reason and the tree after), runs each here on the same tree
/// and fails on any difference: how the two were compared side by side.
#[test]
fn operations_named_by_fzt_files_cmp() {
    let Ok(file) = std::env::var("FZT_FILES_CMP") else { return };
    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        tree: Vec<String>,
        op: String,
        args: Vec<String>,
        result: String,
        err: String,
        reason: String,
        after: Vec<String>,
    }
    quiet_log();
    let cases: Vec<Case> = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let stamp = SystemTime::UNIX_EPOCH + Duration::from_secs(1_577_934_245);
    let rfc3339 = |t: SystemTime| jiff::Timestamp::try_from(t).unwrap().strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    fn walk(base: &str, dir: &str, out: &mut Vec<String>, stamp_of: &dyn Fn(SystemTime) -> String) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let p = e.path().to_string_lossy().into_owned();
            let rel = p[base.len() + 1..].replace('\\', "/");
            let m = e.metadata().unwrap();
            if m.is_dir() {
                out.push(format!("{rel}/"));
                walk(base, &p, out, stamp_of);
            } else {
                let text = std::fs::read_to_string(&p).unwrap();
                out.push(format!("{rel}={text} @{}", stamp_of(m.modified().unwrap())));
            }
        }
    }
    let mut differ = Vec::new();
    let wd = std::env::current_dir().unwrap();
    for c in &cases {
        let (_t, base) = temp();
        for e in &c.tree {
            let (rel, text) = e.split_once('=').unwrap_or((e, ""));
            let p = join(&base, &rel.replace('/', "\\"));
            if e.ends_with('/') {
                std::fs::create_dir_all(&p).unwrap();
                continue;
            }
            write(&p, text);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(stamp).unwrap();
        }
        let args: Vec<String> = c
            .args
            .iter()
            .map(|a| {
                if a == "<b>/take/" {
                    return format!("{base}\\take\\");
                }
                fzt::gopath::clean(&a.replace("<b>", &base))
            })
            .collect();
        std::env::set_current_dir(&base).unwrap();
        let mut j = job();
        let res: Result<String, (String, String)> = match c.op.as_str() {
            "rename" => {
                ops::rename_entry(&Fs::default(), &args[0], &c.args[1]).map_err(|e| (e.text(), e.log_reason().into()))
            }
            "newfolder" => ops::new_folder(&args[0], &c.args[1]).map_err(|e| (e.text(), e.log_reason().into())),
            "move" => ops::move_entry(&mut j, &args[0], &args[1]).map_err(|e| (e.text(), e.log_reason().into())),
            "copy" => ops::copy_entry(&mut j, &args[0], &args[1]).map_err(|e| (e.text(), e.log_reason().into())),
            "delete" => {
                ops::delete_entry(&args[0]).map(|_| String::new()).map_err(|e| (e.text(), e.log_reason().into()))
            }
            "open" => ops::open_file(&Fs::default(), &args[0])
                .map(|_| String::new())
                .map_err(|e| (e.text(), e.log_reason().into())),
            "direct" => {
                let list = commands();
                let mut da = vec![c.args[0].clone()];
                da.extend(args[1..].iter().cloned());
                match direct(&list, &da) {
                    Ok((i, given)) => Ok(format!("{} {}", list[i].name, given.join("|"))),
                    Err(DirectError::Usage) => Err(("usage".into(), "unclassified".into())),
                    Err(DirectError::Failed(e)) => Err((e, "unclassified".into())),
                }
            }
            other => panic!("{other}"),
        };
        std::env::set_current_dir(&wd).unwrap();
        let (result, err, reason) = match res {
            Ok(r) => (r.replace(&base, "<b>"), String::new(), String::new()),
            Err((e, r)) => (String::new(), e.replace(&base, "<b>"), r),
        };
        let mut after = Vec::new();
        walk(&base, &base, &mut after, &rfc3339);
        after.sort();
        if (&result, &err, &reason, &after) != (&c.result, &c.err, &c.reason, &c.after) {
            differ.push(format!(
                "{}: Rust {result:?} {err:?} {reason:?} {after:?}\n  Go {:?} {:?} {:?} {:?}",
                c.name, c.result, c.err, c.reason, c.after
            ));
        }
    }
    eprintln!("{} cases compared, {} differ", cases.len(), differ.len());
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}
