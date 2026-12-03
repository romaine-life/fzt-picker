//! The picker's window: created owned by the app's, sized to 80% of the
//! screen in cells of the house's Nerd Font, a headless fzt session drawn
//! into it with GDI, and a modal message loop (Go: picker.go).

use std::cell::RefCell;

use fzt::ansi::{StyledRune, parse_ansi};
use fzt::input::Key;
use fzt::session::Session;
use fzt::style::{
    BASE_BG_RGB, BOLD, Color, DEFAULT_FONT_NAME, DEFAULT_FONT_SIZE, ITALIC, Style, TEXT_FG_RGB, color_to_rgb,
};
use picker::{Options, default_title, new_config, start_items};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, DeleteDC, DeleteObject, ETO_OPAQUE,
    EndPaint, ExtTextOutW, GetDC, GetTextMetricsW, HDC, HFONT, InvalidateRect, PAINTSTRUCT, ReleaseDC, SRCCOPY,
    SelectObject, SetBkColor, SetTextColor, TEXTMETRICW, TextOutW, UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, SetFocus, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, GetSystemMetrics,
    IDC_ARROW, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW,
    SetForegroundWindow, ShowWindow, TranslateMessage, WM_CHAR, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_PAINT,
    WNDCLASSEXW, WS_CAPTION, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};

/// What the window procedure reads: the session, its last frame as a grid,
/// the fonts and cell size, and the pick.
struct Picker {
    session: Option<Session>,
    grid: Vec<Vec<StyledRune>>,
    result: String,
    hwnd: HWND,
    char_w: i32,
    char_h: i32,
    font: HFONT,
    font_bold: HFONT,
    font_italic: HFONT,
    cols: isize,
    rows: isize,
}

impl Default for Picker {
    fn default() -> Self {
        Picker {
            session: None,
            grid: Vec::new(),
            result: String::new(),
            hwnd: std::ptr::null_mut(),
            char_w: 0,
            char_h: 0,
            font: std::ptr::null_mut(),
            font_bold: std::ptr::null_mut(),
            font_italic: std::ptr::null_mut(),
            cols: 0,
            rows: 0,
        }
    }
}

thread_local! {
    static PICKER: RefCell<Picker> = RefCell::new(Picker::default());
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Opens the picker over `owner` and answers the picked path, or "" when
/// cancelled or the window couldn't be made.
pub fn run_picker(folders_only: bool, start_dir: &str, owner: usize) -> String {
    let owner = owner as HWND;
    // A clean state for each call.
    PICKER.with(|p| *p.borrow_mut() = Picker::default());
    let hwnd = create_window(default_title(folders_only), owner);
    if hwnd.is_null() {
        return String::new();
    }
    let (cols, rows) = PICKER.with(|p| {
        let mut p = p.borrow_mut();
        p.hwnd = hwnd;
        (p.cols, p.rows)
    });
    let cfg = new_config(&Options { folders_only, start_dir: start_dir.into(), title: String::new() });
    let session = Session::new(start_items(), cfg, cols, rows, fzt::host::ENGINE_VERSION);
    PICKER.with(|p| p.borrow_mut().session = Some(session));

    unsafe {
        if !owner.is_null() {
            EnableWindow(owner, 0);
        }
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
    render_and_invalidate();

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let ret = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if ret == 0 || ret == -1 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        if !owner.is_null() {
            EnableWindow(owner, 1);
            SetForegroundWindow(owner);
        }
        DestroyWindow(hwnd);
    }
    PICKER.with(|p| {
        let mut p = p.borrow_mut();
        for f in [p.font, p.font_bold, p.font_italic] {
            if !f.is_null() {
                unsafe { DeleteObject(f) };
            }
        }
        p.font = std::ptr::null_mut();
        p.font_bold = std::ptr::null_mut();
        p.font_italic = std::ptr::null_mut();
        p.session = None;
        std::mem::take(&mut p.result)
    })
}

fn render_and_invalidate() {
    let hwnd = PICKER.with(|p| {
        let mut p = p.borrow_mut();
        let (cols, rows) = (p.cols, p.rows);
        let frame = p.session.as_mut().map(Session::render);
        if let Some(frame) = frame {
            p.grid = parse_grid(&frame.ansi, cols, rows);
        }
        p.hwnd
    });
    if !hwnd.is_null() {
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 1) };
    }
}

fn shift_down() -> bool {
    unsafe { GetKeyState(VK_SHIFT as i32) as u16 & 0x8000 != 0 }
}

fn handle_key(key: Key, ch: char) {
    let shift = shift_down();
    let (hwnd, action, original) = PICKER.with(|p| {
        let mut p = p.borrow_mut();
        let (cols, rows) = (p.cols, p.rows);
        let Some(session) = p.session.as_mut() else {
            return (p.hwnd, String::new(), String::new());
        };
        let (frame, result) = session.handle_key(key, ch, shift);
        p.grid = parse_grid(&frame.ansi, cols, rows);
        let original = result.item.map(|i| i.original).unwrap_or_default();
        (p.hwnd, result.action, original)
    });
    if action.starts_with("select:") {
        PICKER.with(|p| p.borrow_mut().result = original);
        unsafe { PostQuitMessage(0) };
        return;
    }
    if action == "cancel" {
        PICKER.with(|p| p.borrow_mut().result.clear());
        unsafe { PostQuitMessage(0) };
        return;
    }
    unsafe { InvalidateRect(hwnd, std::ptr::null(), 1) };
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let key = match wparam as u16 {
                VK_UP => Some(Key::Up),
                VK_DOWN => Some(Key::Down),
                VK_LEFT => Some(Key::Left),
                VK_RIGHT => Some(Key::Right),
                VK_RETURN => Some(Key::Enter),
                VK_ESCAPE => Some(Key::Escape),
                VK_BACK => Some(Key::Backspace),
                VK_TAB => Some(Key::Tab),
                VK_DELETE => Some(Key::Delete),
                VK_HOME => Some(Key::Home),
                VK_END => Some(Key::End),
                VK_PRIOR => Some(Key::PgUp),
                VK_NEXT => Some(Key::PgDn),
                _ => None,
            };
            if let Some(key) = key {
                handle_key(key, '\0');
                return 0;
            }
        }
        WM_CHAR => {
            let unit = wparam as u32;
            if unit >= 32 {
                // A character outside the BMP arrives as two halves, each of
                // which Go took as a character that isn't one (U+FFFD).
                handle_key(Key::Rune, char::from_u32(unit).unwrap_or('\u{FFFD}'));
                return 0;
            }
            // fzt's Ctrl keys: Ctrl+C closes the picker from any folder,
            // Ctrl+U erases the search line; other Ctrl letters do nothing.
            match unit {
                0x03 => {
                    handle_key(Key::CtrlC, '\0');
                    return 0;
                }
                0x15 => {
                    handle_key(Key::CtrlU, '\0');
                    return 0;
                }
                _ => {}
            }
        }
        WM_PAINT => {
            paint(hwnd);
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_CLOSE => {
            PICKER.with(|p| p.borrow_mut().result.clear());
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn create_font(size: i32, weight: i32, italic: u32, name: &[u16]) -> HFONT {
    // DEFAULT_CHARSET, FIXED_PITCH.
    unsafe { CreateFontW(size, 0, 0, 0, weight, italic, 0, 0, 1, 0, 0, 0, 1, name.as_ptr()) }
}

fn create_window(title: &str, owner: HWND) -> HWND {
    let class = wide("FztPicker");
    let title = wide(title);
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0x0003, // CS_HREDRAW | CS_VREDRAW
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: std::ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    unsafe { RegisterClassExW(&wc) };

    // Points to pixels at the system's DPI, as Windows Terminal sizes its font.
    let mut dpi = unsafe { GetDpiForSystem() } as i32;
    if dpi == 0 {
        dpi = 96;
    }
    let size = -(dpi * DEFAULT_FONT_SIZE as i32 / 72);
    let name = wide(DEFAULT_FONT_NAME);
    let font = create_font(size, 400, 0, &name);
    let font_bold = create_font(size, 700, 0, &name);
    let font_italic = create_font(size, 400, 1, &name);

    // The cell size, measured with the font.
    let mut tm: TEXTMETRICW = unsafe { std::mem::zeroed() };
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let old = SelectObject(dc, font);
        GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        ReleaseDC(std::ptr::null_mut(), dc);
    }
    let (char_w, char_h) = (tm.tmAveCharWidth, tm.tmHeight);

    // 80% of the screen, the grid what fits inside the borders and title.
    let (screen_w, screen_h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let (win_w, win_h) = (screen_w * 80 / 100, screen_h * 80 / 100);
    let (cols, rows) = if char_w > 0 && char_h > 0 { ((win_w - 16) / char_w, (win_h - 40) / char_h) } else { (0, 0) };
    PICKER.with(|p| {
        let mut p = p.borrow_mut();
        p.font = font;
        p.font_bold = font_bold;
        p.font_italic = font_italic;
        p.char_w = char_w;
        p.char_h = char_h;
        p.cols = cols as isize;
        p.rows = rows as isize;
    });
    let (x, y) = ((screen_w - win_w) / 2, (screen_h - win_h) / 2);
    unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            x,
            y,
            win_w,
            win_h,
            owner,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    }
}

/// A colour as GDI's BGR, from the house palette; the terminal's own colour
/// is `default`.
fn bgr(c: Color, default: (u8, u8, u8)) -> u32 {
    let (r, g, b) = if c.is_default() { default } else { color_to_rgb(c) };
    (b as u32) << 16 | (g as u32) << 8 | r as u32
}

/// Composes the frame off-screen and copies it to the window in one blit,
/// so the window never shows a half-drawn frame.
fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let mem = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
        let old = SelectObject(mem, bmp);
        draw_frame(mem, &rc);
        BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

/// A Nerd Font icon (the private use area) or a character past the BMP:
/// drawn across two cells, centred.
fn is_wide(c: char) -> bool {
    let cp = c as u32;
    cp > 0xFFFF || (0xE000..=0xF8FF).contains(&cp)
}

/// Draws the grid onto hdc, filling the whole client area first so the
/// strip past the last full cell is background too.
fn draw_frame(hdc: HDC, client: &RECT) {
    PICKER.with(|p| {
        let p = p.borrow();
        unsafe {
            SetBkColor(hdc, bgr(Color::DEFAULT, BASE_BG_RGB));
            ExtTextOutW(hdc, 0, 0, ETO_OPAQUE, client, std::ptr::null(), 0, std::ptr::null());
            let old_font = SelectObject(hdc, p.font);
            let mut last_font = p.font;
            let (cw, ch) = (p.char_w, p.char_h);
            for (y, row) in p.grid.iter().enumerate() {
                let y = y as i32;
                let mut x = 0usize;
                while x < row.len() {
                    let cell = row[x];
                    let c = if cell.ch == '\0' { ' ' } else { cell.ch };
                    let Style { fg, bg, attrs } = cell.style;
                    let want = if attrs & BOLD != 0 {
                        p.font_bold
                    } else if attrs & ITALIC != 0 {
                        p.font_italic
                    } else {
                        p.font
                    };
                    if want != last_font {
                        SelectObject(hdc, want);
                        last_font = want;
                    }
                    SetTextColor(hdc, bgr(fg, TEXT_FG_RGB));
                    SetBkColor(hdc, bgr(bg, BASE_BG_RGB));
                    if is_wide(c) {
                        let rc =
                            RECT { left: x as i32 * cw, top: y * ch, right: (x as i32 + 2) * cw, bottom: (y + 1) * ch };
                        ExtTextOutW(hdc, rc.left, rc.top, ETO_OPAQUE, &rc, std::ptr::null(), 0, std::ptr::null());
                        let units: Vec<u16> = c.encode_utf16(&mut [0; 2]).to_vec();
                        TextOutW(hdc, x as i32 * cw + cw / 2, rc.top, units.as_ptr(), units.len() as i32);
                        x += 2;
                        continue;
                    }
                    // A run of cells in one style, up to the next icon.
                    let start = x;
                    let mut run = String::new();
                    while x < row.len() {
                        let cell = row[x];
                        let c = if cell.ch == '\0' { ' ' } else { cell.ch };
                        if is_wide(c) || cell.style != (Style { fg, bg, attrs }) {
                            break;
                        }
                        run.push(c);
                        x += 1;
                    }
                    let rc = RECT { left: start as i32 * cw, top: y * ch, right: x as i32 * cw, bottom: (y + 1) * ch };
                    let units: Vec<u16> = run.encode_utf16().collect();
                    let len = units.len().max(1) as u32;
                    let units = if units.is_empty() { vec![0] } else { units };
                    ExtTextOutW(hdc, rc.left, rc.top, ETO_OPAQUE, &rc, units.as_ptr(), len, std::ptr::null());
                }
            }
            SelectObject(hdc, old_font);
        }
    });
}

/// The frame's ANSI text as a grid of styled cells, a character to a cell as
/// the Go one parsed it: each line's characters from the left, spaces past
/// them.
pub fn parse_grid(ansi: &str, cols: isize, rows: isize) -> Vec<Vec<StyledRune>> {
    let blank = StyledRune { ch: ' ', style: Style::DEFAULT };
    let lines: Vec<&str> = ansi.split('\n').collect();
    (0..rows.max(0) as usize)
        .map(|y| {
            let mut row = vec![blank; cols.max(0) as usize];
            if let Some(line) = lines.get(y) {
                for (x, sr) in parse_ansi(line).into_iter().enumerate() {
                    if x >= row.len() {
                        break;
                    }
                    row[x] = sr;
                }
            }
            row
        })
        .collect()
}
