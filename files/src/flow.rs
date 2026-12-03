//! A command walked through its blanks, one chooser at a time (Go:
//! flow.go). Each command is a row in the list: the things it needs (a
//! file, a folder, typed text, a yes) and what it does once they are filled.
//! The title is the sentence so far: `move take.wav to ▌`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use fzt::gopath;
use fzt::state::{Config, Item, ItemAction, PANEL_FAILED, PANEL_OK, PANEL_RUNNING, State};
use fzt::terminal::Pick;
use picker::{Options, new_config, start_items};

use crate::info::{app_log, info_lines};
use crate::ops::{self, Fs, Job, OpError};

pub const TITLE: &str = "fzt files";
/// The blank being filled, in the sentence.
pub const WAITING: &str = "\u{258C}";
const YES: &str = "yes";
const NO: &str = "no";

/// What a command needs next, and so which chooser asks for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlankKind {
    /// From the file picker.
    File,
    /// From the folder picker.
    Folder,
    /// Typed into the text box.
    Text,
    /// A yes or no row.
    Confirm,
}

/// One thing a command needs; `before` is the word ahead of it in the
/// sentence.
#[derive(Clone, Debug)]
pub struct Blank {
    pub kind: BlankKind,
    pub before: &'static str,
    pub hint: &'static str,
}

const fn blank(kind: BlankKind) -> Blank {
    Blank { kind, before: "", hint: "" }
}

/// What a finished command leaves: the path it produced and what the panel
/// says.
pub struct Outcome {
    pub path: String,
    pub said: String,
}

type Run = fn(&mut Job, &[String]) -> Result<Outcome, OpError>;

/// A row in the command list.
#[derive(Clone)]
pub struct Command {
    pub name: &'static str,
    pub description: &'static str,
    pub verb: &'static str,
    /// "Copying": a command that may take a while says so.
    pub working: &'static str,
    pub blanks: Vec<Blank>,
    pub run: Run,
}

fn open_run(job: &mut Job, a: &[String]) -> Result<Outcome, OpError> {
    ops::open_file(&job.fs, &a[0])?;
    Ok(Outcome { path: a[0].clone(), said: format!("Opened {}", gopath::base(&a[0])) })
}

fn rename_run(job: &mut Job, a: &[String]) -> Result<Outcome, OpError> {
    let target = ops::rename_entry(&job.fs, &a[0], &a[1])?;
    let said = format!("Renamed {} to {}", gopath::base(&a[0]), gopath::base(&target));
    Ok(Outcome { path: target, said })
}

fn move_run(job: &mut Job, a: &[String]) -> Result<Outcome, OpError> {
    let target = ops::move_entry(job, &a[0], &a[1])?;
    Ok(Outcome { path: target, said: format!("Moved {} to {}", gopath::base(&a[0]), a[1]) })
}

fn copy_run(job: &mut Job, a: &[String]) -> Result<Outcome, OpError> {
    let target = ops::copy_entry(job, &a[0], &a[1])?;
    Ok(Outcome { path: target, said: format!("Copied {} to {}", gopath::base(&a[0]), a[1]) })
}

fn delete_run(_: &mut Job, a: &[String]) -> Result<Outcome, OpError> {
    ops::delete_entry(&a[0])?;
    Ok(Outcome { path: a[0].clone(), said: format!("Deleted {}", gopath::base(&a[0])) })
}

fn new_folder_run(_: &mut Job, a: &[String]) -> Result<Outcome, OpError> {
    let target = ops::new_folder(&a[0], &a[1])?;
    Ok(Outcome { said: format!("Made {target}"), path: target })
}

fn command(
    name: &'static str,
    description: &'static str,
    verb: &'static str,
    working: &'static str,
    blanks: Vec<Blank>,
    run: Run,
) -> Command {
    Command { name, description, verb, working, blanks, run }
}

fn rename(name: &'static str, description: &'static str, kind: BlankKind) -> Command {
    let to = Blank { kind: BlankKind::Text, before: "to", hint: "new name" };
    command(name, description, "rename", "Renaming", vec![blank(kind), to], rename_run)
}

fn moving(name: &'static str, description: &'static str, kind: BlankKind) -> Command {
    let to = Blank { kind: BlankKind::Folder, before: "to", hint: "" };
    command(name, description, "move", "Moving", vec![blank(kind), to], move_run)
}

fn copying(name: &'static str, description: &'static str, kind: BlankKind) -> Command {
    let to = Blank { kind: BlankKind::Folder, before: "to", hint: "" };
    command(name, description, "copy", "Copying", vec![blank(kind), to], copy_run)
}

fn deleting(name: &'static str, description: &'static str, kind: BlankKind) -> Command {
    command(name, description, "delete", "Deleting", vec![blank(kind), blank(BlankKind::Confirm)], delete_run)
}

pub fn commands() -> Vec<Command> {
    use BlankKind::{File, Folder};
    vec![
        command(
            "open file",
            "Open a file in its app, as a double-click does",
            "open",
            "Opening",
            vec![blank(File)],
            open_run,
        ),
        rename("rename file", "Give a file a new name", File),
        rename("rename folder", "Give a folder a new name", Folder),
        moving("move file", "Move a file to another folder", File),
        moving("move folder", "Move a folder into another folder", Folder),
        copying("copy file", "Copy a file to another folder", File),
        copying("copy folder", "Copy a folder and what's in it", Folder),
        deleting("delete file", "Send a file to the Recycle Bin", File),
        deleting("delete folder", "Send a folder to the Recycle Bin", Folder),
        command(
            "new folder",
            "Make a folder",
            "new folder",
            "Making",
            vec![
                Blank { kind: Folder, before: "in", hint: "" },
                Blank { kind: BlankKind::Text, before: "named", hint: "folder name" },
            ],
            new_folder_run,
        ),
    ]
}

/// What the flow asks of the menu (fzt's [`fzt::terminal::Live`]); tests
/// stand in for it.
pub trait Menu: Send + Sync {
    fn show(&self, items: Vec<Item>, cfg: Config);
    fn ask(&self, hint: &str, text: &str, selected: isize);
    fn update(&self, f: Box<dyn FnOnce(&mut State) + Send>);
    fn on_abort(&self, f: Option<Box<dyn FnMut() + Send>>);
    fn close(&self);
}

impl Menu for fzt::terminal::Live {
    fn show(&self, items: Vec<Item>, cfg: Config) {
        fzt::terminal::Live::show(self, items, cfg);
    }
    fn ask(&self, hint: &str, text: &str, selected: isize) {
        fzt::terminal::Live::ask(self, hint, text, selected);
    }
    fn update(&self, f: Box<dyn FnOnce(&mut State) + Send>) {
        fzt::terminal::Live::update(self, f);
    }
    fn on_abort(&self, f: Option<Box<dyn FnMut() + Send>>) {
        fzt::terminal::Live::on_abort(self, f);
    }
    fn close(&self) {
        fzt::terminal::Live::close(self);
    }
}

/// A command being walked through its blanks. Every method runs on the
/// menu's thread but a run's job, which reports back through the menu.
pub struct Flow {
    menu: Arc<dyn Menu>,
    pub list: Vec<Command>,
    /// Where the next chooser opens: the last folder used.
    pub folder: String,
    pub current: Option<usize>,
    pub answers: Vec<String>,
    /// Answers that came from the command line.
    given: usize,
    /// Started on one command: finishing or leaving it ends the program.
    direct: bool,
    /// The info rows are showing.
    info: bool,
    /// Something has run, so the result panel has a job.
    reported: bool,
    pub exit_code: i32,
    /// A direct command's result, for whoever started it.
    pub output: String,
    stop: Option<Arc<AtomicBool>>,
    pub fs: Fs,
    me: Weak<Mutex<Flow>>,
}

pub type FlowRef = Arc<Mutex<Flow>>;

pub fn new_flow(menu: Arc<dyn Menu>, folder: &str, list: Vec<Command>, fs: Fs) -> FlowRef {
    Arc::new_cyclic(|me| {
        Mutex::new(Flow {
            menu,
            list,
            folder: folder.to_string(),
            current: None,
            answers: Vec::new(),
            given: 0,
            direct: false,
            info: false,
            reported: false,
            exit_code: 0,
            output: String::new(),
            stop: None,
            fs,
            me: me.clone(),
        })
    })
}

fn row(name: &str, description: &str, target: &str) -> Item {
    Item {
        fields: vec![name.into(), description.into()],
        parent_idx: -1,
        action: Some(ItemAction { kind: "command".into(), target: target.into() }),
        ..Default::default()
    }
}

pub fn home_items(list: &[Command]) -> Vec<Item> {
    let mut items: Vec<Item> = list.iter().map(|c| row(c.name, c.description, c.name)).collect();
    items.push(row("info", "Show this app's repo, build, install path and checkout", "info"));
    items.push(row("quit", &format!("Close {TITLE}"), "quit"));
    items
}

pub fn home_config() -> Config {
    Config {
        border: true,
        tiered: true,
        depth_penalty: 5,
        hide_palette: true,
        nth: vec![1],
        title: TITLE.into(),
        ..Default::default()
    }
}

/// How many characters of a name a rename selects: all of a folder's, and a
/// file's up to its extension, which a new name usually keeps.
pub fn stem_length(name: &str, file: bool) -> isize {
    if file
        && let Some(dot) = name.rfind('.')
        && dot > 0
    {
        return name[..dot].chars().count() as isize;
    }
    name.chars().count() as isize
}

impl Flow {
    fn command(&self) -> &Command {
        &self.list[self.current.expect("a command")]
    }

    /// Begins on a command with its first answers already given.
    pub fn start_direct(&mut self, c: usize, answers: Vec<String>) {
        self.direct = true;
        self.current = Some(c);
        self.given = answers.len();
        if let Some(first) = answers.first() {
            self.folder = gopath::dir(first);
        }
        self.answers = answers;
        self.next();
    }

    pub fn home(&mut self) {
        self.current = None;
        self.answers.clear();
        self.info = false;
        let cfg = self.with_panel(home_config());
        self.menu.show(home_items(&self.list), cfg);
    }

    /// Keeps the result panel off the screen until there's a result.
    fn with_panel(&self, mut cfg: Config) -> Config {
        cfg.show_panel = self.reported;
        cfg
    }

    /// The command so far, with a mark at the blank being filled.
    pub fn sentence(&self) -> String {
        let c = self.command();
        let mut words = vec![c.verb.to_string()];
        for (i, b) in c.blanks.iter().enumerate() {
            if !b.before.is_empty() {
                words.push(b.before.into());
            }
            if i >= self.answers.len() {
                words.push(WAITING.into());
                break;
            }
            words.push(gopath::base(&self.answers[i]));
        }
        words.join(" ")
    }

    /// Shows the chooser for the first unfilled blank, or runs the command.
    fn next(&mut self) {
        if self.answers.len() == self.command().blanks.len() {
            self.run();
            return;
        }
        let b = self.command().blanks[self.answers.len()].clone();
        match b.kind {
            BlankKind::File | BlankKind::Folder => self.show_picker(b.kind == BlankKind::Folder),
            BlankKind::Text => self.show_text(&b),
            BlankKind::Confirm => self.show_confirm(),
        }
    }

    fn show_picker(&mut self, folders_only: bool) {
        let mut cfg = new_config(&Options { folders_only, start_dir: self.folder.clone(), title: String::new() });
        cfg.title = self.sentence();
        let cfg = self.with_panel(cfg);
        self.menu.show(start_items(), cfg);
    }

    fn step_config(&self) -> Config {
        let mut cfg = home_config();
        cfg.title = self.sentence();
        self.with_panel(cfg)
    }

    fn show_text(&mut self, b: &Blank) {
        let (mut text, mut selected) = (String::new(), 0);
        if self.command().verb == "rename" {
            text = gopath::base(&self.answers[0]);
            selected = stem_length(&text, self.command().blanks[0].kind == BlankKind::File);
        }
        self.menu.show(Vec::new(), self.step_config());
        self.menu.ask(b.hint, &text, selected);
    }

    fn show_confirm(&mut self) {
        let (mut yes, mut why) = ("Send it to the Recycle Bin", "You can restore it from there");
        if !ops::has_recycle_bin(&self.answers[0]) {
            (yes, why) = ("Delete it for good", "This drive has no Recycle Bin, so this can't be undone");
        }
        self.menu.show(vec![row("Keep it", "Go back", NO), row(yes, why, YES)], self.step_config());
    }

    /// Takes whatever the last chooser returned.
    pub fn on_pick(&mut self, p: Pick) {
        if self.info {
            self.home();
        } else if self.current.is_none() {
            self.on_home_pick(p);
        } else if p.kind == "cancel" {
            self.back();
        } else if p.kind == "input" {
            self.answer(p.text);
        } else if p.kind == "select" {
            self.on_chooser_pick(p);
        }
    }

    fn on_home_pick(&mut self, p: Pick) {
        if p.kind == "cancel" {
            self.menu.close();
            return;
        }
        let target = match (&p.kind[..], p.item.as_ref().and_then(|i| i.action.as_ref())) {
            ("select", Some(a)) => a.target.clone(),
            _ => return,
        };
        match target.as_str() {
            "quit" => self.menu.close(),
            "info" => self.show_info(),
            _ => {
                if let Some(i) = self.list.iter().position(|c| c.name == target) {
                    self.current = Some(i);
                    self.answers.clear();
                    self.next();
                }
            }
        }
    }

    fn on_chooser_pick(&mut self, p: Pick) {
        if self.command().blanks[self.answers.len()].kind == BlankKind::Confirm {
            let yes = p.item.as_ref().and_then(|i| i.action.as_ref()).is_some_and(|a| a.target == YES);
            if yes {
                self.answer(YES.into());
            } else {
                self.back();
            }
            return;
        }
        let path = p.output.trim_matches(fzt::gostr::is_space);
        if !path.is_empty() {
            self.answer(path.to_string());
        }
    }

    fn answer(&mut self, text: String) {
        self.answers.push(text);
        self.next();
    }

    /// Undoes the last answer. Past the first it leaves the command: for the
    /// command list, or the program if that's what was asked for.
    fn back(&mut self) {
        if self.answers.len() > self.given {
            self.answers.pop();
            self.next();
        } else if self.direct {
            self.exit_code = 130;
            self.menu.close();
        } else {
            self.home();
        }
    }

    /// Asks for the last answer again, after a run it led to failed.
    fn repeat_last(&mut self) {
        self.answers.pop();
        self.next();
    }

    /// Does the filled-in command off the menu's thread, with the menu frozen
    /// and Escape stopping what can be stopped.
    fn run(&mut self) {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        let c = self.current.expect("a command");
        let (command, answers) = (self.list[c].clone(), self.answers.clone());
        let subject = gopath::base(&answers[0]);
        self.reported = true;
        self.menu.show(Vec::new(), self.step_config());
        let abort = stop.clone();
        self.menu.on_abort(Some(Box::new(move || abort.store(true, Ordering::SeqCst))));
        let (working, s) = (command.working, subject.clone());
        self.menu.update(Box::new(move |st: &mut State| {
            st.frozen = true;
            st.set_panel(&format!("{working} {s}\u{2026}"), PANEL_RUNNING);
        }));
        let menu = self.menu.clone();
        let mut shown = -1i64;
        let report = Box::new(move |done: i64, total: i64| {
            let percent = if total > 0 { done * 100 / total } else { 100 };
            if percent == shown {
                return;
            }
            shown = percent;
            let text = format!("{working} {subject}: {percent}%. Escape stops it.");
            menu.update(Box::new(move |st: &mut State| st.set_panel(&text, PANEL_RUNNING)));
        });
        let mut job = Job { stop, report, fs: self.fs.clone() };
        let (me, menu) = (self.me.clone(), self.menu.clone());
        std::thread::spawn(move || {
            let result = (command.run)(&mut job, &answers);
            menu.update(Box::new(move |_| {
                if let Some(flow) = me.upgrade() {
                    flow.lock().expect("the flow").finish(&command, result);
                }
            }));
        });
    }

    /// Reports a run. A failure goes back to the last blank, so the fix is
    /// one step away and nothing filled in is lost.
    fn finish(&mut self, c: &Command, result: Result<Outcome, OpError>) {
        if let Some(stop) = &self.stop {
            stop.store(true, Ordering::SeqCst);
        }
        self.menu.on_abort(None);
        let outcome = match result {
            Err(err) => {
                let mut message = err.text();
                let reason = err.log_reason();
                if reason == "stopped" {
                    app_log().info("command stopped", &[("command", &c.verb)]);
                    message = "Stopped. Nothing was left behind.".into();
                } else {
                    app_log().error("command failed", &[("command", &c.verb), ("reason", &reason)]);
                }
                self.menu.update(Box::new(move |st: &mut State| {
                    st.frozen = false;
                    st.set_panel(&message, PANEL_FAILED);
                }));
                self.repeat_last();
                return;
            }
            Ok(o) => o,
        };
        app_log().info("command done", &[("command", &c.verb)]);
        if self.direct {
            self.output = outcome.path;
            self.menu.close();
            return;
        }
        let dir = gopath::dir(&outcome.path);
        if is_folder(&dir) {
            self.folder = dir;
        }
        let said = outcome.said;
        self.menu.update(Box::new(move |st: &mut State| {
            st.frozen = false;
            st.set_panel(&said, PANEL_OK);
        }));
        self.home();
    }

    fn show_info(&mut self) {
        self.info = true;
        let items = info_lines(std::time::SystemTime::now())
            .into_iter()
            .map(|l| Item { fields: vec![l.label.into(), l.value], parent_idx: -1, ..Default::default() })
            .collect();
        let mut cfg = home_config();
        cfg.title = format!("{TITLE} info: Escape goes back");
        let cfg = self.with_panel(cfg);
        self.menu.show(items, cfg);
    }
}

pub fn is_folder(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}
