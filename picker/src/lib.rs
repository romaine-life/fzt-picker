//! What fzt-picker's programs share (Go: the `picker` package): the fzt config
//! every picker session uses, its folder provider, which hides hidden and
//! system files except the folders on the start path, and the drive roots.
//! The file dialog, `fzt-picker-frontend` and `fzt-files` build their
//! sessions from it, so they behave the same.

use fzt::gopath;
use fzt::gostr::equal_fold;
use fzt::provider::{Provider, TreeProvider};
use fzt::state::{Config, Item};

mod hidden;
pub mod stamp;
#[cfg(test)]
mod tests;

/// What differs between the pickers: a folder or a file to pick, where to
/// start, and a purpose shown after the mode.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub folders_only: bool,
    pub start_dir: String,
    /// Shown after the mode, as "Launch Claude in".
    pub title: String,
}

/// "Pick a file" or "Pick a folder", the file dialog's caption.
pub fn default_title(folders_only: bool) -> &'static str {
    if folders_only { "Pick a folder" } else { "Pick a file" }
}

/// What the picker returns, with its icon, so a folder picker (where Enter
/// picks a folder) never looks like a file picker.
pub fn mode_title(folders_only: bool) -> &'static str {
    if folders_only { "\u{F024B} Folder picker" } else { "\u{F15B} File picker" }
}

/// The fzt config of a picker session: one folder at a time, a `Name`
/// header, no `:` palette, the mode in the title, and the provider for the
/// start folder.
pub fn new_config(opts: &Options) -> Config {
    let mut title = mode_title(opts.folders_only).to_string();
    if !opts.title.is_empty() {
        title.push_str(" \u{b7} ");
        title.push_str(&opts.title);
    }
    Config {
        border: true,
        tiered: true,
        depth_penalty: 5,
        header_lines: 1,
        nth: vec![1],
        title,
        scoped_view: true,
        hide_palette: true,
        folders_only: opts.folders_only,
        frontend_name: "picker".into(),
        provider: Some(Provider::new(DirProvider::new(opts.folders_only, &opts.start_dir))),
        focused_dir: opts.start_dir.clone(),
        ..Default::default()
    }
}

/// The filesystem's folders as fzt's [`fzt::provider::DirProvider`] lists
/// them, less hidden and system entries (but for the start folder and the
/// folders above it: naming a hidden folder asks for it), and less files in
/// a folder picker. Each row's `original` is its full path, which a pick
/// returns.
pub struct DirProvider {
    inner: fzt::provider::DirProvider,
    pub folders_only: bool,
    /// The start folder and each folder above it.
    start_path: Vec<String>,
}

impl DirProvider {
    pub fn new(folders_only: bool, start_dir: &str) -> DirProvider {
        let mut start_path = Vec::new();
        if !start_dir.is_empty() {
            let mut dir = gopath::clean(start_dir);
            loop {
                start_path.push(dir.clone());
                let parent = gopath::dir(&dir);
                if parent == dir {
                    break;
                }
                dir = parent;
            }
        }
        DirProvider { inner: fzt::provider::DirProvider::new(), folders_only, start_path }
    }

    /// Whether path is the start folder or above it, names compared without
    /// case as Windows and macOS compare them.
    fn on_start_path(&self, path: &str) -> bool {
        self.start_path.iter().any(|d| equal_fold(d.as_bytes(), path.as_bytes()))
    }
}

impl TreeProvider for DirProvider {
    fn load_children(&self, parent_path: &str) -> Vec<Item> {
        let mut out = Vec::new();
        for mut item in self.inner.load_children(parent_path) {
            if self.folders_only && !item.has_children {
                continue;
            }
            let full = gopath::join(&[parent_path, &item.fields[0]]);
            if hidden::is_hidden_file(&full) && !self.on_start_path(&full) {
                continue;
            }
            item.original = full;
            out.push(item);
        }
        out
    }
}

/// A header row over the columns (depth -1).
pub fn header_item(fields: &[&str]) -> Item {
    Item { fields: fields.iter().map(|f| f.to_string()).collect(), depth: -1, ..Default::default() }
}

/// The filesystem's roots, each with `original` the path that opens it:
/// `D:\` for Windows' bare `D:`, `/` on macOS. A pick returns it.
pub fn drive_roots() -> Vec<Item> {
    let mut items = fzt::provider::list_drive_roots();
    for it in &mut items {
        let mut root = it.fields[0].clone();
        if !root.ends_with(gopath::SEPARATOR) {
            root.push(gopath::SEPARATOR);
        }
        it.original = root;
    }
    items
}

/// The items a picker session opens over: the header, then the roots.
pub fn start_items() -> Vec<Item> {
    let mut items = vec![header_item(&["Name"])];
    items.extend(drive_roots());
    items
}
