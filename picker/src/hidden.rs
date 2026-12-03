//! Which entries a picker hides, as each system's own file browser hides
//! them (Go: hidden_windows.go, hidden_darwin.go).

/// Windows: the hidden or system attribute. An entry whose attributes can't
/// be read (a protected system folder) is hidden too.
#[cfg(windows)]
pub fn is_hidden_file(path: &str) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
    };
    // Go's UTF16PtrFromString refuses a NUL, and the attributes call then
    // reads an empty path, which fails: hidden.
    if path.contains('\0') {
        return true;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        return true;
    }
    attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
}

/// macOS: a dot name, or the UF_HIDDEN flag (`chflags hidden`, as on
/// ~/Library), as Finder hides them. A broken link or an entry that can't be
/// read is hidden too: there is nothing to open.
#[cfg(target_os = "macos")]
pub fn is_hidden_file(path: &str) -> bool {
    if fzt::gopath::base(path).starts_with('.') {
        return true;
    }
    let Ok(c) = std::ffi::CString::new(path) else {
        return true;
    };
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::stat(c.as_ptr(), &mut st) } != 0 {
        return true;
    }
    const UF_HIDDEN: u32 = 0x8000;
    st.st_flags & UF_HIDDEN != 0
}

/// Elsewhere (no picker ships there; it builds for the tests): a dot name.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn is_hidden_file(path: &str) -> bool {
    fzt::gopath::base(path).starts_with('.')
}
