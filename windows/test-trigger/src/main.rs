use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A stand-in app that opens the file dialog (TESTING.md, the hook).
///
/// - `--folders`: a folder picker (`FOS_PICKFOLDERS`).
/// - `--repeat N --gap-ms M`: N dialogs, M ms apart, living like an app between
///   them: it makes a window and pumps messages, so the hook can load, unload and
///   take over as it would in a long-running program.
/// - `--start-dir <folder>`: the app's start folder (`SetFolder`).
/// - `--hook <dll>`: loads that hook DLL into this process and attaches it, with no
///   injector, so a local build is tested in one process and nothing else on the
///   desktop is hooked.
/// - `--owner`: shows a window of its own, brings it to the front as a click on
///   File > Open would leave it, and opens the dialog owned by it. Each dialog's
///   lines then say which process had the foreground before and after.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let folders_only = args.iter().any(|a| a == "--folders");
    let with_owner = args.iter().any(|a| a == "--owner");
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let number = |flag: &str, default: u64| value(flag).and_then(|v| v.parse().ok()).unwrap_or(default);
    let repeat = number("--repeat", 1);
    let gap = std::time::Duration::from_millis(number("--gap-ms", 0));
    let start_dir = value("--start-dir");

    if let Some(hook) = value("--hook") {
        attach_hook(&hook)?;
    }

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }

    let owner = if with_owner { Some(owner_window()?) } else { None };

    for round in 0..repeat {
        if round > 0 {
            live_for(gap);
        }
        if let Some(owner) = owner {
            take_foreground(owner);
            println!("test-trigger: foreground before: {}", foreground_pid());
        }
        open_dialog(folders_only, start_dir.as_deref(), owner)?;
        if owner.is_some() {
            // The hook brings the app forward before Show returns.
            println!("test-trigger: foreground after: {}", foreground_pid());
        }
    }

    unsafe { CoUninitialize() };
    Ok(())
}

/// Loads a hook DLL and calls its `FztPickerAttach`, as the shim would.
fn attach_hook(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    unsafe {
        let module = LoadLibraryW(&HSTRING::from(path))?;
        let attach =
            GetProcAddress(module, windows::core::s!("FztPickerAttach")).ok_or("no FztPickerAttach in the hook")?;
        let attach: unsafe extern "system" fn() = std::mem::transmute(attach);
        attach();
    }
    println!("test-trigger: attached {path}");
    Ok(())
}

fn owner_window() -> Result<HWND, Box<dyn std::error::Error>> {
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::w!("STATIC"),
            windows::core::w!("test-trigger"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            100,
            400,
            200,
            None,
            None,
            None,
            None,
        )?
    };
    pump();
    Ok(hwnd)
}

/// Takes the foreground for the owner window, as a person's click gives it.
fn take_foreground(hwnd: HWND) {
    unsafe {
        if !SetForegroundWindow(hwnd).as_bool() {
            let nudge = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } },
            };
            SendInput(&[nudge], std::mem::size_of::<INPUT>() as i32);
            let _ = SetForegroundWindow(hwnd);
        }
    }
    pump();
}

/// The process that owns the foreground window, `this` for this one.
fn foreground_pid() -> String {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    if pid == std::process::id() {
        "this".into()
    } else {
        pid.to_string()
    }
}

fn pump() {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Live like an app for `gap`: pump messages, and make and destroy a window every
/// 100 ms, as an app's windows come and go and take focus.
fn live_for(gap: std::time::Duration) {
    let end = std::time::Instant::now() + gap;
    unsafe {
        while std::time::Instant::now() < end {
            if let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("STATIC"),
                windows::core::w!("test-trigger"),
                WINDOW_STYLE(0),
                0,
                0,
                10,
                10,
                None,
                None,
                None,
                None,
            ) {
                let _ = DestroyWindow(hwnd);
            }
            pump();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

fn open_dialog(
    folders_only: bool,
    start_dir: Option<&str>,
    owner: Option<HWND>,
) -> Result<(), Box<dyn std::error::Error>> {
    println!("test-trigger: calling CoCreateInstance for FileOpenDialog (folders_only={folders_only})...");

    let dialog: IFileOpenDialog = unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)? };

    if folders_only {
        unsafe {
            let mut opts = dialog.GetOptions()?;
            opts |= FILEOPENDIALOGOPTIONS(0x20); // FOS_PICKFOLDERS
            dialog.SetOptions(opts)?;
        }
        println!("test-trigger: set FOS_PICKFOLDERS");
    }

    if let Some(dir) = start_dir {
        unsafe {
            let wide = HSTRING::from(dir);
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
            dialog.SetFolder(&item)?;
        }
    }

    println!("test-trigger: calling Show()...");

    let result = unsafe { dialog.Show(owner.unwrap_or_default()) };

    match result {
        Ok(()) => {
            let item = unsafe { dialog.GetResult()? };
            let path = unsafe {
                let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                let s = name.to_string()?;
                CoTaskMemFree(Some(name.0 as *const _));
                s
            };
            println!("test-trigger: selected file: {path}");
        }
        Err(e) => {
            println!("test-trigger: dialog cancelled or failed: {e}");
        }
    }
    Ok(())
}
