//! What the commands do to files (Go: ops.go). Nothing is ever replaced: a
//! rename or move fails rather than overwrite, a copy is written under a
//! part name and named when it is complete, and a delete goes to the Recycle
//! Bin where the drive has one.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use fzt::gopath;

/// Marks a copy in progress: a finished name in a folder is always a
/// finished copy.
pub const PART_SUFFIX: &str = ".fzt-files-part";

const ERROR_NOT_SAME_DEVICE: i32 = 17;

/// How a command failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpError {
    /// Something the person can act on, already in their terms; `reason`
    /// names its kind for the log, which never holds a path.
    Refusal { reason: &'static str, text: String },
    /// Escape stopped it.
    Stopped,
    /// Anything else, as the person reads it.
    Failed(String),
}

impl OpError {
    /// What the panel says.
    pub fn text(&self) -> String {
        match self {
            OpError::Refusal { text, .. } | OpError::Failed(text) => text.clone(),
            OpError::Stopped => "context canceled".into(),
        }
    }

    /// The failure named for the log: a refusal's kind, "stopped", or
    /// "unclassified" (Go: logReason; its other errors reach here wrapped).
    pub fn log_reason(&self) -> &'static str {
        match self {
            OpError::Refusal { reason, .. } => reason,
            OpError::Stopped => "stopped",
            OpError::Failed(_) => "unclassified",
        }
    }
}

fn refuse(reason: &'static str, text: impl Into<String>) -> OpError {
    OpError::Refusal { reason, text: text.into() }
}

/// An error about one of the person's files, without its path (the screen
/// has named the file): Windows' message for its code, as Go's Errno words
/// it.
pub fn plain(err: &io::Error) -> String {
    match err.raw_os_error() {
        Some(code) => errno_text(code as u32),
        None => err.to_string(),
    }
}

/// Windows' message for an error code in US English, its line break
/// trimmed, or `winapi error #<code>` when Windows has none (Go:
/// syscall.Errno.Error).
#[cfg(windows)]
pub fn errno_text(code: u32) -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        FORMAT_MESSAGE_ARGUMENT_ARRAY, FORMAT_MESSAGE_FROM_SYSTEM, FORMAT_MESSAGE_IGNORE_INSERTS, FormatMessageW,
    };
    let mut buf = [0u16; 300];
    let n = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_ARGUMENT_ARRAY | FORMAT_MESSAGE_IGNORE_INSERTS,
            std::ptr::null(),
            code,
            0x0409,
            buf.as_mut_ptr(),
            buf.len() as u32,
            std::ptr::null(),
        )
    };
    if n == 0 {
        return format!("winapi error #{code}");
    }
    let mut n = n as usize;
    while n > 0 && (buf[n - 1] == u16::from(b'\n') || buf[n - 1] == u16::from(b'\r')) {
        n -= 1;
    }
    String::from_utf16_lossy(&buf[..n])
}

#[cfg(not(windows))]
pub fn errno_text(code: u32) -> String {
    io::Error::from_raw_os_error(code as i32).to_string()
}

/// Moves a file or folder from one path to another.
pub type MoveFn = Arc<dyn Fn(&str, &str) -> io::Result<()> + Send + Sync>;
/// Opens a file as a double-click does.
pub type OpenFn = Arc<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

/// What the commands reach the system through; a test stands in for a
/// second drive or for opening a file.
#[derive(Clone)]
pub struct Fs {
    /// Moves within a drive, failing rather than replacing anything.
    pub move_file: MoveFn,
    /// Runs a file's default action, as a double-click in Explorer does.
    pub shell_open: OpenFn,
}

impl Default for Fs {
    fn default() -> Self {
        Fs { move_file: Arc::new(move_file), shell_open: Arc::new(shell_open) }
    }
}

fn wide(s: &str) -> io::Result<Vec<u16>> {
    if s.contains('\0') {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    Ok(s.encode_utf16().chain(std::iter::once(0)).collect())
}

/// MoveFileEx with no flags: within a drive, never replacing anything.
#[cfg(windows)]
pub fn move_file(from: &str, to: &str) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let (f, t) = (wide(from)?, wide(to)?);
    if unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn move_file(from: &str, to: &str) -> io::Result<()> {
    std::fs::rename(from, to)
}

fn check_name(name: &str) -> Result<(), OpError> {
    if name == "." || name == ".." {
        return Err(refuse("bad name", format!("{} can't be a name.", go_quote(name))));
    }
    if name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']) {
        return Err(refuse("bad name", r#"A name can't contain any of < > : " / \ | ? *"#));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(refuse("bad name", "A name can't end in a dot or a space."));
    }
    if name.ends_with(PART_SUFFIX) {
        return Err(refuse("bad name", format!("Names ending in {PART_SUFFIX} are kept for copies in progress.")));
    }
    if name.chars().any(|c| c < ' ') {
        return Err(refuse("bad name", "A name can't contain control characters."));
    }
    Ok(())
}

/// Go's %q of a name made only of dots: it in double quotes.
fn go_quote(s: &str) -> String {
    format!("\"{s}\"")
}

fn check_not_drive(path: &str) -> Result<(), OpError> {
    if gopath::dir(path) == path {
        return Err(refuse("drive", format!("{path} is a whole drive.")));
    }
    Ok(())
}

/// Whether anything is at path, or it can't be told (Go: Lstat's error is
/// anything but not-exist).
pub fn exists(path: &str) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

fn check_free(path: &str) -> Result<(), OpError> {
    if exists(path) {
        return Err(refuse(
            "name taken",
            format!("There's already a {} in {}.", gopath::base(path), gopath::dir(path)),
        ));
    }
    Ok(())
}

pub fn rename_entry(fs: &Fs, path: &str, name: &str) -> Result<String, OpError> {
    check_not_drive(path)?;
    check_name(name)?;
    let target = gopath::join(&[&gopath::dir(path), name]);
    if target == path {
        return Err(refuse("same name", "That's already its name."));
    }
    // A change of case alone names the same file, which is free to take it.
    if !fzt::gostr::equal_fold(target.as_bytes(), path.as_bytes()) {
        check_free(&target)?;
    }
    (fs.move_file)(path, &target).map_err(|e| OpError::Failed(format!("Couldn't rename it: {}", plain(&e))))?;
    Ok(target)
}

pub fn new_folder(parent: &str, name: &str) -> Result<String, OpError> {
    check_name(name)?;
    let target = gopath::join(&[parent, name]);
    check_free(&target)?;
    std::fs::create_dir(&target).map_err(|e| OpError::Failed(format!("Couldn't make the folder: {}", plain(&e))))?;
    Ok(target)
}

/// Whether path is folder or something under it.
pub fn inside(path: &str, folder: &str) -> bool {
    let (path, folder) = (path.to_lowercase(), folder.to_lowercase());
    path == folder || path.starts_with(&format!("{}\\", folder.trim_end_matches('\\')))
}

/// Where path lands in folder, refusing what can't go there.
fn destination(path: &str, folder: &str) -> Result<String, OpError> {
    check_not_drive(path)?;
    let info =
        std::fs::symlink_metadata(path).map_err(|e| OpError::Failed(format!("Couldn't read it: {}", plain(&e))))?;
    if info.is_dir() && inside(folder, path) {
        return Err(refuse("into itself", "A folder can't go inside itself."));
    }
    let target = gopath::join(&[folder, &gopath::base(path)]);
    check_free(&target)?;
    Ok(target)
}

/// A running command's way to be stopped and to say how far it is.
pub struct Job {
    pub stop: Arc<AtomicBool>,
    pub report: Box<dyn FnMut(i64, i64) + Send>,
    pub fs: Fs,
}

impl Job {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

pub fn move_entry(job: &mut Job, path: &str, folder: &str) -> Result<String, OpError> {
    let target = destination(path, folder)?;
    let err = match (job.fs.move_file)(path, &target) {
        Ok(()) => return Ok(target),
        Err(e) => e,
    };
    if err.raw_os_error() != Some(ERROR_NOT_SAME_DEVICE) {
        return Err(OpError::Failed(format!("Couldn't move it: {}", plain(&err))));
    }
    copy_to(job, path, &target)?;
    if let Err(e) = remove_all(path) {
        return Err(OpError::Failed(format!(
            "The copy in {folder} is complete, but the original couldn't be removed: {}",
            plain(&e)
        )));
    }
    Ok(target)
}

pub fn copy_entry(job: &mut Job, path: &str, folder: &str) -> Result<String, OpError> {
    let target = destination(path, folder)?;
    copy_to(job, path, &target)?;
    Ok(target)
}

/// Go's os.RemoveAll: nothing there is not an error.
fn remove_all(path: &str) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
    }
}

/// Whether an entry is what Go calls a link or irregular: on Windows any
/// reparse point (a symlink, a junction, a cloud placeholder), elsewhere a
/// symlink or anything not a plain file or folder.
#[cfg(windows)]
fn is_link(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(meta: &std::fs::Metadata) -> bool {
    let ft = meta.file_type();
    ft.is_symlink() || !(ft.is_dir() || ft.is_file())
}

/// What a copy has to write, refusing a link before any of it starts:
/// following one could copy far more than the folder holds, or loop.
fn measure(path: &str) -> Result<i64, OpError> {
    let read = |e: io::Error| OpError::Failed(format!("Couldn't read it: {}", plain(&e)));
    let meta = std::fs::symlink_metadata(path).map_err(read)?;
    if is_link(&meta) {
        return Err(refuse("link", format!("{path} is a link, and copying links isn't supported.")));
    }
    if !meta.is_dir() {
        return Ok(meta.len() as i64);
    }
    // Go's WalkDir: the folder's entries in name order, each one's own type.
    let mut names: Vec<String> = std::fs::read_dir(path)
        .map_err(read)?
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()
        .map_err(read)?;
    names.sort();
    let mut total = 0;
    for name in names {
        total += measure(&gopath::join(&[path, &name]))?;
    }
    Ok(total)
}

/// Writes path to a part name beside target, then gives it target's name, so
/// a stopped or failed copy leaves nothing behind that looks finished.
fn copy_to(job: &mut Job, path: &str, target: &str) -> Result<(), OpError> {
    let total = measure(path)?;
    let part = format!("{target}{PART_SUFFIX}");
    check_free(&part)?;
    let mut done = 0i64;
    let mut result = copy_tree(job, path, &part, total, &mut done);
    if result.is_ok() {
        result = (job.fs.move_file)(&part, target).map_err(CopyError::Io);
    }
    let Err(err) = result else { return Ok(()) };
    let removed = remove_all(&part);
    match err {
        CopyError::Stopped => match removed {
            Err(e) => Err(OpError::Failed(format!("Stopped, but {part} couldn't be removed: {}", plain(&e)))),
            Ok(()) => Err(OpError::Stopped),
        },
        CopyError::Io(e) => Err(OpError::Failed(format!("Couldn't copy it: {}", plain(&e)))),
    }
}

enum CopyError {
    Stopped,
    Io(io::Error),
}

impl From<io::Error> for CopyError {
    fn from(e: io::Error) -> Self {
        CopyError::Io(e)
    }
}

fn copy_tree(job: &mut Job, from: &str, to: &str, total: i64, done: &mut i64) -> Result<(), CopyError> {
    let info = std::fs::symlink_metadata(from)?;
    if !info.is_dir() {
        return copy_file(job, from, to, &info, total, done);
    }
    std::fs::create_dir(to)?;
    let mut names: Vec<String> = std::fs::read_dir(from)?
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()?;
    names.sort();
    for name in names {
        copy_tree(job, &gopath::join(&[from, &name]), &gopath::join(&[to, &name]), total, done)?;
    }
    set_modified(to, info.modified()?)?;
    Ok(())
}

fn copy_file(
    job: &mut Job,
    from: &str,
    to: &str,
    info: &std::fs::Metadata,
    total: i64,
    done: &mut i64,
) -> Result<(), CopyError> {
    use std::io::{Read, Write};
    let mut source = std::fs::File::open(from)?;
    let mut target = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if job.stopped() {
            return Err(CopyError::Stopped);
        }
        let n = match source.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if n == 0 {
            break;
        }
        target.write_all(&buffer[..n])?;
        *done += n as i64;
        (job.report)(*done, total);
    }
    drop(target);
    set_modified(to, info.modified()?)?;
    // Go creates the copy with the source's permission bits, so a read-only
    // source makes a read-only copy.
    if info.permissions().readonly() {
        let mut p = std::fs::metadata(to)?.permissions();
        p.set_readonly(true);
        std::fs::set_permissions(to, p)?;
    }
    Ok(())
}

/// Sets a file's or folder's modified time, leaving its access time (Go's
/// Chtimes with a zero access time).
fn set_modified(path: &str, when: SystemTime) -> io::Result<()> {
    let f = std::fs::OpenOptions::new().write(true).custom_flags_for_folders().open(path)?;
    f.set_modified(when)
}

trait FolderOpen {
    fn custom_flags_for_folders(&mut self) -> &mut Self;
}

impl FolderOpen for std::fs::OpenOptions {
    /// A folder opens only with backup semantics on Windows.
    #[cfg(windows)]
    fn custom_flags_for_folders(&mut self) -> &mut Self {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        self.custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
    }

    #[cfg(not(windows))]
    fn custom_flags_for_folders(&mut self) -> &mut Self {
        self
    }
}

/// Whether a delete on path's drive can be undone: Windows keeps no Recycle
/// Bin for network or removable drives. Only a path on a drive letter has
/// one (Go: a two-byte volume name).
#[cfg(windows)]
pub fn has_recycle_bin(path: &str) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    if path.len() < 2 || path.as_bytes()[1] != b':' {
        return false;
    }
    let Ok(root) = wide(&format!("{}\\", &path[..2])) else {
        return false;
    };
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

#[cfg(not(windows))]
pub fn has_recycle_bin(_path: &str) -> bool {
    false
}

/// Sends path to the Recycle Bin. Windows silently destroys an item too big
/// for the bin unless asked to warn, so that one case shows its own dialog.
#[cfg(windows)]
fn recycle(path: &str) -> Result<(), OpError> {
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    let mut from = wide(path).map_err(|e| OpError::Failed(plain(&e)))?;
    from.push(0); // the list ends in a second NUL
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING) as u16;
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        return Err(OpError::Failed(format!(
            "Windows wouldn't delete it (code {code:#x}); a program may have it open."
        )));
    }
    if op.fAnyOperationsAborted != 0 {
        return Err(refuse("kept", "The delete was stopped, so it's still there."));
    }
    Ok(())
}

#[cfg(not(windows))]
fn recycle(_path: &str) -> Result<(), OpError> {
    Err(OpError::Failed("no Recycle Bin here".into()))
}

pub fn delete_entry(path: &str) -> Result<(), OpError> {
    check_not_drive(path)?;
    if has_recycle_bin(path) {
        recycle(path)?;
        if exists(path) {
            return Err(refuse("still there", "Windows reported it deleted, but it's still there."));
        }
        return Ok(());
    }
    remove_all(path).map_err(|e| OpError::Failed(format!("Couldn't delete it: {}", plain(&e))))
}

/// Runs a file's default action, as a double-click in Explorer does: a file
/// with no app gets Windows' "How do you want to open this?".
#[cfg(windows)]
pub fn shell_open(path: &str) -> io::Result<()> {
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file = wide(path)?;
    let dir = wide(&gopath::dir(path))?;
    // Shell handlers may use COM, so the call gets a thread with an
    // apartment; S_FALSE, already set up, still takes an uninitialize. This
    // runs on the command's own thread.
    let hr = unsafe { CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) };
    let ret = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            file.as_ptr(),
            std::ptr::null(),
            dir.as_ptr(),
            SW_SHOWNORMAL,
        )
    };
    if hr >= 0 {
        unsafe { CoUninitialize() };
    }
    // x/sys/windows' ShellExecute: a result of 32 or less fails with the
    // thread's last error, or EINVAL ("invalid argument") when there is none.
    if (ret as isize) <= 32 {
        let last = io::Error::last_os_error();
        if last.raw_os_error() == Some(0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid argument"));
        }
        return Err(last);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn shell_open(_path: &str) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

pub fn open_file(fs: &Fs, path: &str) -> Result<(), OpError> {
    if !exists(path) {
        return Err(refuse("missing", "It's no longer there."));
    }
    (fs.shell_open)(path).map_err(|e| OpError::Failed(format!("Windows wouldn't open it: {}", plain(&e))))
}
