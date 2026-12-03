//! The file dialog's picker (Go: cmd/frontend-dll). The hook DLL loads this
//! into the app that opened a file dialog and calls [`PickFile`], which opens
//! a visible window owned by the app's, disables the app's window as a modal
//! dialog does, runs a headless fzt session over the drives (inside the
//! app's start folder), draws each frame with GDI, and runs a modal message
//! loop until a pick or a cancel. It answers the picked path, which the hook
//! frees with [`FreeString`].
//!
//! The window is a real one owned by the app's: COM's `IModalWindow::Show`
//! must present a visible owned window and pump messages, or Windows marks
//! the app not responding.

use std::ffi::{CStr, CString, c_char};

use picker::stamp;

#[cfg(windows)]
mod window;

/// `char* PickFile(char* filter, int foldersOnly, char* startDir, uintptr_t hwndOwner)`:
/// the picked path (free it with [`FreeString`]), or null when cancelled.
/// The filter is not used yet, as in the Go one.
///
/// # Safety
/// `filter` and `start_dir` are null or NUL-terminated strings, and
/// `hwnd_owner` is a window handle or 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn PickFile(
    filter: *const c_char,
    folders_only: i32,
    start_dir: *const c_char,
    hwnd_owner: usize,
) -> *mut c_char {
    let _filter = unsafe { read(filter) };
    let start_dir = unsafe { read(start_dir) };
    #[cfg(windows)]
    let result = window::run_picker(folders_only != 0, &start_dir, hwnd_owner);
    #[cfg(not(windows))]
    let result = {
        let _ = (folders_only, start_dir, hwnd_owner);
        String::new()
    };
    if result.is_empty() {
        return std::ptr::null_mut();
    }
    give(result)
}

/// Frees a string this DLL returned.
///
/// # Safety
/// `s` is null or a string [`PickFile`] or [`PickerVersion`] returned, freed
/// once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn FreeString(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

/// The DLL's release tag, its repository and build time, one per line, or
/// "development build, not from CI"; the caller frees it with
/// [`FreeString`].
#[unsafe(no_mangle)]
pub extern "C" fn PickerVersion() -> *mut c_char {
    give(version_text(stamp::VERSION, stamp::SERVER, stamp::REPO, stamp::BUILD_TIME))
}

pub fn version_text(version: &str, server: &str, repo: &str, built: &str) -> String {
    if version.is_empty() {
        return "development build, not from CI".into();
    }
    format!("{version}\n{server}/{repo}\n{}", stamp::build_time_rfc3339(built))
}

unsafe fn read(s: *const c_char) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
}

/// A string for C, cut at a NUL as C.CString's reader would see it.
fn give(s: String) -> *mut c_char {
    let bytes: Vec<u8> = s.into_bytes().into_iter().take_while(|&b| b != 0).collect();
    CString::new(bytes).expect("no NUL").into_raw()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_as_the_go_dll_answered() {
        assert_eq!(version_text("", "", "", ""), "development build, not from CI");
        assert_eq!(
            version_text("v0.1.300", "https://forgejo.romaine.life", "romaine-life/fzt-picker", "1795125600"),
            "v0.1.300\nhttps://forgejo.romaine.life/romaine-life/fzt-picker\n2026-11-19T22:00:00.000Z"
        );
    }

    #[test]
    fn strings_cross_and_come_back() {
        let p = PickerVersion();
        let text = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        assert!(!text.is_empty());
        unsafe { FreeString(p) };
        unsafe { FreeString(std::ptr::null_mut()) };
    }
}
