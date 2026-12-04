use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};

/// The folder of the module this code was loaded from: the hook DLL in an app
/// (its release folder, where the picker is too), the test binary under cargo
/// test.
pub fn own_folder() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut module = HMODULE::default();
    let mut buffer = vec![0u16; 32768];
    let length = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(own_folder as *const () as *const u16),
            &mut module,
        )?;
        GetModuleFileNameW(module, &mut buffer)
    };
    if length == 0 {
        return Err("couldn't read the hook DLL's own path".into());
    }
    let path = PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize]));
    Ok(path.parent().ok_or("the hook DLL's path has no folder")?.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_folder_is_the_loaded_module_folder() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(own_folder().unwrap(), exe.parent().unwrap());
    }
}
