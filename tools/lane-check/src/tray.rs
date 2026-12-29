//! One icon in the Windows notification area while lane-check runs.
//!
//! Left click (or double click) shows the window, the same way a second
//! start of the program does. Right click gives a two-line menu: open, quit.
//! Quit ends the program the way the page's Quit button does.
//!
//! The icon belongs to a window that is never shown, on a thread of its own
//! that sleeps inside Windows until a message for it arrives: no timer, no
//! polling. The window is an ordinary top-level one and not a message-only
//! one, because Windows announces a restarted taskbar ("TaskbarCreated") to
//! top-level windows only, and the icon has to be put back then.
//!
//! The picture is drawn here, in code; there is no icon file. With
//! `tray = false` in config.toml none of this runs and there is no thread.

#![cfg_attr(not(windows), allow(dead_code))]

/// The text shown when the pointer rests on the icon.
pub const TIP: &str = "Lane Check";
pub const MENU_OPEN: &str = "Open Lane Check";
pub const MENU_QUIT: &str = "Quit";

/// The message Windows sends to the hidden window for the icon (`WM_APP + 1`).
const CALLBACK: u32 = 0x8001;
const WM_COMMAND: u32 = 0x0111;
const WM_CONTEXTMENU: u32 = 0x007B;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONUP: u32 = 0x0205;
const COMMAND_OPEN: usize = 1;
const COMMAND_QUIT: usize = 2;
/// A double click arrives as two button releases. The second one, and any
/// other click this soon after the window was opened, opens nothing.
const OPEN_GAP_MS: u64 = 1000;

/// What a message to the hidden window asks for.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Action {
    /// Show the window.
    Open,
    /// Show the menu at the pointer.
    Menu,
    /// End the program.
    Quit,
    /// The taskbar was started again: the icon has to be put back.
    AddIcon,
    /// Not for us: Windows' own handling.
    Nothing,
}

/// `taskbar_created` is the number Windows gave for "TaskbarCreated", or 0
/// when it gave none.
fn action(message: u32, wparam: usize, lparam: isize, taskbar_created: u32) -> Action {
    if taskbar_created != 0 && message == taskbar_created {
        return Action::AddIcon;
    }
    match message {
        // The mouse message is in the low half of `lparam`.
        CALLBACK => match (lparam as u32) & 0xFFFF {
            WM_LBUTTONUP => Action::Open,
            WM_RBUTTONUP | WM_CONTEXTMENU => Action::Menu,
            _ => Action::Nothing,
        },
        // A line of the menu was chosen. The high half of `wparam` is 0 for a menu.
        WM_COMMAND => match wparam & 0xFFFF {
            COMMAND_OPEN if wparam >> 16 == 0 => Action::Open,
            COMMAND_QUIT if wparam >> 16 == 0 => Action::Quit,
            _ => Action::Nothing,
        },
        _ => Action::Nothing,
    }
}

/// Whether a click may open the window. `last` is when it last did, or 0.
fn open_due(last: u64, now: u64) -> bool {
    last == 0 || now.saturating_sub(last) >= OPEN_GAP_MS
}

/// The picture: a rounded square in the page's accent color with a dark
/// lane from the bottom left corner to the top right. `size` by `size`
/// pixels, top row first, four bytes each: blue, green, red, alpha.
fn icon_pixels(size: usize) -> Vec<u8> {
    const ACCENT: [f32; 3] = [168.0, 149.0, 255.0];
    const LANE: [f32; 3] = [17.0, 11.0, 41.0];
    /// Each pixel is looked at in 4 by 4 places, for smooth edges.
    const FINE: usize = 4;
    let n = size as f32;
    let radius = n * 0.25;
    let half_lane = n * 0.09;
    let mut out = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut inside) = ([0.0f32; 3], 0usize);
            for fine in 0..FINE * FINE {
                let px = x as f32 + ((fine % FINE) as f32 + 0.5) / FINE as f32;
                let py = y as f32 + ((fine / FINE) as f32 + 0.5) / FINE as f32;
                // How far outside the square that is left when the corners' radius is cut off each side.
                let dx = (radius - px).max(px - (n - radius)).max(0.0);
                let dy = (radius - py).max(py - (n - radius)).max(0.0);
                if dx * dx + dy * dy > radius * radius {
                    continue;
                }
                inside += 1;
                let on_lane = (px + py - n).abs() / std::f32::consts::SQRT_2 < half_lane;
                for (total, part) in sum.iter_mut().zip(if on_lane { LANE } else { ACCENT }) {
                    *total += part;
                }
            }
            if inside == 0 {
                out.extend([0, 0, 0, 0]);
                continue;
            }
            let channel = |i: usize| (sum[i] / inside as f32).round() as u8;
            out.extend([channel(2), channel(1), channel(0), (inside * 255 / (FINE * FINE)) as u8]);
        }
    }
    out
}

/// The one-bit mask Windows wants beside the picture: a set bit where the
/// pixel is fully see-through. Rows are padded to a whole number of 16 bits.
fn icon_mask(pixels: &[u8], size: usize) -> Vec<u8> {
    let row = size.div_ceil(16) * 2;
    let mut mask = vec![0u8; row * size];
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate().take(size * size) {
        if pixel[3] == 0 {
            mask[(i / size) * row + (i % size) / 8] |= 0x80 >> ((i % size) % 8);
        }
    }
    mask
}

/// Text as Windows reads it: UTF-16 with a zero at the end.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Shows the icon and returns at once. `port` is the window's port, for
/// opening it. False when the thread could not be started.
#[cfg(windows)]
pub fn start(port: u16) -> bool {
    win::start(port)
}

/// Takes the icon away. Called once, right before the program ends; an
/// icon left behind would stay in the notification area until the pointer
/// passes over it.
#[cfg(windows)]
pub fn remove() {
    win::remove();
}

#[cfg(not(windows))]
pub fn start(_port: u16) -> bool {
    false
}

#[cfg(not(windows))]
pub fn remove() {}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::null;
    use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU64, Ordering};
    use std::sync::OnceLock;
    use std::time::Instant;

    type WndProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

    /// `WNDCLASSW`, as Windows defines it.
    #[repr(C)]
    struct WndClass {
        style: u32,
        wnd_proc: Option<WndProc>,
        cls_extra: i32,
        wnd_extra: i32,
        instance: isize,
        icon: isize,
        cursor: isize,
        background: isize,
        menu_name: *const u16,
        class_name: *const u16,
    }

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    /// `MSG`, as Windows defines it.
    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        point: Point,
        private: u32,
    }

    /// `NOTIFYICONDATAW`, as Windows defines it since Vista.
    #[repr(C)]
    pub(super) struct NotifyIconData {
        size: u32,
        hwnd: isize,
        id: u32,
        flags: u32,
        callback_message: u32,
        icon: isize,
        tip: [u16; 128],
        state: u32,
        state_mask: u32,
        info: [u16; 256],
        version: u32,
        info_title: [u16; 64],
        info_flags: u32,
        guid: [u32; 4],
        balloon_icon: isize,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(class: *const WndClass) -> u16;
        fn CreateWindowExW(ex_style: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, width: i32, height: i32, parent: isize, menu: isize, instance: isize, param: *const c_void) -> isize;
        fn DefWindowProcW(hwnd: isize, message: u32, wparam: usize, lparam: isize) -> isize;
        fn GetMessageW(message: *mut Msg, hwnd: isize, first: u32, last: u32) -> i32;
        fn DispatchMessageW(message: *const Msg) -> isize;
        fn PostMessageW(hwnd: isize, message: u32, wparam: usize, lparam: isize) -> i32;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn CreatePopupMenu() -> isize;
        fn AppendMenuW(menu: isize, flags: u32, id: usize, text: *const u16) -> i32;
        fn SetMenuDefaultItem(menu: isize, item: u32, by_position: u32) -> i32;
        fn TrackPopupMenu(menu: isize, flags: u32, x: i32, y: i32, reserved: i32, hwnd: isize, rect: *const c_void) -> i32;
        fn DestroyMenu(menu: isize) -> i32;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn CreateIcon(instance: isize, width: i32, height: i32, planes: u8, bits_per_pixel: u8, and_bits: *const u8, xor_bits: *const u8) -> isize;
        fn LoadIconW(instance: isize, name: *const u16) -> isize;
        #[cfg(test)]
        fn DestroyIcon(icon: isize) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *const NotifyIconData) -> i32;
    }

    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
    }

    const NIM_ADD: u32 = 0;
    const NIM_DELETE: u32 = 2;
    /// `NIF_MESSAGE | NIF_ICON | NIF_TIP`.
    const ICON_FLAGS: u32 = 0x1 | 0x2 | 0x4;
    const ICON_ID: u32 = 1;
    /// `WS_EX_TOOLWINDOW`: never on the taskbar or in Alt+Tab, even if shown.
    const TOOL_WINDOW: u32 = 0x80;
    /// `SM_CXSMICON`: the width of a small icon at this screen's scaling.
    const SMALL_ICON_WIDTH: i32 = 49;
    /// `IDI_APPLICATION`: Windows' plain program icon.
    const PLAIN_ICON: usize = 32512;
    const MF_STRING: u32 = 0;
    /// `TPM_RIGHTBUTTON`: a line can be chosen with either mouse button.
    const EITHER_BUTTON: u32 = 0x2;
    const WM_NULL: u32 = 0;

    /// The hidden window, or 0 before it exists and after `remove`.
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    static ICON: AtomicIsize = AtomicIsize::new(0);
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
    static PORT: AtomicU32 = AtomicU32::new(0);
    static LAST_OPEN_MS: AtomicU64 = AtomicU64::new(0);

    /// Said on the error output of debug builds only.
    fn log(what: &str, ok: bool) {
        if cfg!(debug_assertions) {
            eprintln!("tray: {what}: {}", if ok { "ok" } else { "failed" });
        }
    }

    fn now_ms() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
    }

    pub(super) fn icon_data(hwnd: isize, icon: isize) -> NotifyIconData {
        // SAFETY: the structure is plain numbers and arrays of numbers, so
        // all zeros is a valid value.
        let mut data: NotifyIconData = unsafe { std::mem::zeroed() };
        data.size = std::mem::size_of::<NotifyIconData>() as u32;
        data.hwnd = hwnd;
        data.id = ICON_ID;
        data.flags = ICON_FLAGS;
        data.callback_message = CALLBACK;
        data.icon = icon;
        // The last place stays zero: the text's end.
        for (place, unit) in data.tip.iter_mut().take(127).zip(TIP.encode_utf16()) {
            *place = unit;
        }
        data
    }

    /// The picture as an icon of Windows' own, at the size the notification
    /// area uses on this screen. Windows' plain program icon if that fails.
    pub(super) fn make_icon(instance: isize) -> isize {
        // SAFETY: both buffers are as large as Windows reads for an icon of
        // this size (4 bytes per pixel; the mask in rows of whole 16 bits),
        // and Windows copies them before the call returns.
        unsafe {
            let size = GetSystemMetrics(SMALL_ICON_WIDTH).clamp(16, 64);
            let pixels = icon_pixels(size as usize);
            let mask = icon_mask(&pixels, size as usize);
            let icon = CreateIcon(instance, size, size, 1, 32, mask.as_ptr(), pixels.as_ptr());
            if icon != 0 {
                return icon;
            }
            LoadIconW(0, PLAIN_ICON as *const u16)
        }
    }

    fn add_icon(hwnd: isize) {
        if WINDOW.load(Ordering::SeqCst) != hwnd {
            return;
        }
        let data = icon_data(hwnd, ICON.load(Ordering::SeqCst));
        // SAFETY: `data` is a whole, correctly sized structure that lives
        // through the call.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0;
        // When this fails the taskbar is not there yet (right after
        // sign-in): Windows announces it later and the icon is added then.
        log("icon added", ok);
    }

    pub(super) fn remove() {
        let hwnd = WINDOW.swap(0, Ordering::SeqCst);
        if hwnd == 0 {
            return;
        }
        let data = icon_data(hwnd, 0);
        // SAFETY: as in `add_icon`. This may run on any thread: the icon is
        // named by its window and number.
        let ok = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) } != 0;
        log("icon removed", ok);
    }

    /// The same as a second start of the program: the window is opened.
    fn open() {
        let now = now_ms();
        if !open_due(LAST_OPEN_MS.load(Ordering::Relaxed), now) {
            return;
        }
        LAST_OPEN_MS.store(now, Ordering::Relaxed);
        log("open", true);
        crate::open_in_browser(&format!("http://127.0.0.1:{}/", PORT.load(Ordering::Relaxed)));
    }

    /// The menu at the pointer. The line chosen comes back as a message of
    /// its own (`WM_COMMAND`); this returns when the menu closes.
    fn menu(hwnd: isize) {
        let (open, quit) = (wide(MENU_OPEN), wide(MENU_QUIT));
        // SAFETY: the menu is made, shown and destroyed here; the texts
        // live through the calls and end in a zero. The window is ours.
        unsafe {
            let menu = CreatePopupMenu();
            if menu == 0 {
                return;
            }
            AppendMenuW(menu, MF_STRING, COMMAND_OPEN, open.as_ptr());
            AppendMenuW(menu, MF_STRING, COMMAND_QUIT, quit.as_ptr());
            // What a left click does is shown in bold.
            SetMenuDefaultItem(menu, COMMAND_OPEN as u32, 0);
            let mut at = Point { x: 0, y: 0 };
            GetCursorPos(&mut at);
            // Without these two calls around it, the menu would stay open
            // when the user clicks somewhere else.
            SetForegroundWindow(hwnd);
            TrackPopupMenu(menu, EITHER_BUTTON, at.x, at.y, 0, hwnd, null());
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: isize, message: u32, wparam: usize, lparam: isize) -> isize {
        match action(message, wparam, lparam, TASKBAR_CREATED.load(Ordering::Relaxed)) {
            Action::AddIcon => add_icon(hwnd),
            Action::Open => open(),
            Action::Menu => menu(hwnd),
            Action::Quit => {
                log("quit", true);
                crate::server::quit();
            }
            // SAFETY: the arguments are passed on exactly as Windows gave them.
            Action::Nothing => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
        0
    }

    /// The thread's whole life: make the window, add the icon, then sleep
    /// inside `GetMessageW` until Windows has a message for the window.
    fn run() {
        let (class, name, announced) = (wide("lane-check-tray"), wide(TIP), wide("TaskbarCreated"));
        // SAFETY: the class and the window are made once, on this thread,
        // with texts that end in a zero and outlive the calls; the window
        // procedure has the signature Windows calls. `Msg` is plain numbers,
        // so all zeros is a valid start, and Windows fills it in.
        unsafe {
            let instance = GetModuleHandleW(null());
            let class_data = WndClass {
                style: 0,
                wnd_proc: Some(wnd_proc),
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: 0,
                cursor: 0,
                background: 0,
                menu_name: null(),
                class_name: class.as_ptr(),
            };
            if RegisterClassW(&class_data) == 0 {
                return log("window class", false);
            }
            // Known before the window exists, so its first message can be told apart.
            TASKBAR_CREATED.store(RegisterWindowMessageW(announced.as_ptr()), Ordering::Relaxed);
            // Never shown: no size, no style, no place on the taskbar.
            let hwnd = CreateWindowExW(TOOL_WINDOW, class.as_ptr(), name.as_ptr(), 0, 0, 0, 0, 0, 0, 0, instance, null());
            if hwnd == 0 {
                return log("window", false);
            }
            ICON.store(make_icon(instance), Ordering::SeqCst);
            WINDOW.store(hwnd, Ordering::SeqCst);
            add_icon(hwnd);
            let mut message: Msg = std::mem::zeroed();
            while GetMessageW(&mut message, 0, 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    }

    pub(super) fn start(port: u16) -> bool {
        PORT.store(u32::from(port), Ordering::Relaxed);
        // A small stack: the thread only ever handles a click.
        std::thread::Builder::new().name("tray".to_string()).stack_size(256 * 1024).spawn(run).is_ok()
    }

    #[cfg(test)]
    pub(super) fn destroy_icon(icon: isize) -> bool {
        // SAFETY: the handle is one `make_icon` returned and is not used again.
        unsafe { DestroyIcon(icon) != 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASKBAR: u32 = 0xC123;
    const WM_LBUTTONDBLCLK: isize = 0x0203;
    const WM_MOUSEMOVE: isize = 0x0200;

    #[test]
    fn clicks_on_the_icon_open_the_window_or_the_menu() {
        assert_eq!(action(CALLBACK, 0, WM_LBUTTONUP as isize, TASKBAR), Action::Open);
        assert_eq!(action(CALLBACK, 0, WM_RBUTTONUP as isize, TASKBAR), Action::Menu);
        // The menu key on the keyboard, with the icon selected.
        assert_eq!(action(CALLBACK, 0, WM_CONTEXTMENU as isize, TASKBAR), Action::Menu);
        // Only the low half of the number is the mouse message.
        assert_eq!(action(CALLBACK, 0, (7 << 16) | WM_LBUTTONUP as isize, TASKBAR), Action::Open);
        // A double click is two releases; the double click message itself,
        // the pointer passing over and a button going down do nothing.
        for other in [WM_LBUTTONDBLCLK, WM_MOUSEMOVE, 0x0201, 0x0204, 0] {
            assert_eq!(action(CALLBACK, 0, other, TASKBAR), Action::Nothing, "{other:#x}");
        }
    }

    #[test]
    fn the_menu_lines_open_and_quit() {
        assert_eq!(action(WM_COMMAND, COMMAND_OPEN, 0, TASKBAR), Action::Open);
        assert_eq!(action(WM_COMMAND, COMMAND_QUIT, 0, TASKBAR), Action::Quit);
        // Another number, or the same number from something that is not a menu.
        for wparam in [0, 3, 0xFFFF, (1 << 16) | COMMAND_QUIT, (1 << 16) | COMMAND_OPEN] {
            assert_eq!(action(WM_COMMAND, wparam, 0, TASKBAR), Action::Nothing, "{wparam:#x}");
        }
        assert_eq!((MENU_OPEN, MENU_QUIT, TIP), ("Open Lane Check", "Quit", "Lane Check"));
    }

    #[test]
    fn a_restarted_taskbar_gets_the_icon_back_and_other_messages_are_left_alone() {
        assert_eq!(action(TASKBAR, 0, 0, TASKBAR), Action::AddIcon);
        assert_eq!(action(TASKBAR, COMMAND_QUIT, WM_LBUTTONUP as isize, TASKBAR), Action::AddIcon);
        // Windows gave no number for the announcement: message 0 is not it.
        assert_eq!(action(0, 0, 0, 0), Action::Nothing);
        // Messages every window gets (created, closed, destroyed, a timer).
        for message in [0x0001, 0x0010, 0x0002, 0x0113, 0x8000, 0x8002] {
            assert_eq!(action(message, COMMAND_QUIT, WM_LBUTTONUP as isize, TASKBAR), Action::Nothing, "{message:#x}");
        }
    }

    #[test]
    fn a_double_click_opens_one_window() {
        assert!(open_due(0, 1));
        assert!(open_due(0, 5_000));
        // The second release of a double click, and impatient clicks.
        assert!(!open_due(5_000, 5_000));
        assert!(!open_due(5_000, 5_300));
        assert!(!open_due(5_000, 5_000 + OPEN_GAP_MS - 1));
        assert!(open_due(5_000, 5_000 + OPEN_GAP_MS));
        assert!(!open_due(5_000, 4_000), "a clock that went backwards");
    }

    #[test]
    fn the_picture_is_a_rounded_square_with_a_lane_across() {
        for size in [16usize, 20, 24, 32, 64] {
            let pixels = icon_pixels(size);
            assert_eq!(pixels.len(), size * size * 4);
            let at = |x: usize, y: usize| <[u8; 4]>::try_from(&pixels[(y * size + x) * 4..][..4]).unwrap();
            // Corners are cut off; the edges' middles are filled.
            for (x, y) in [(0, 0), (size - 1, 0), (0, size - 1), (size - 1, size - 1)] {
                assert_eq!(at(x, y)[3], 0, "{size} corner {x},{y}");
            }
            assert_eq!(at(size / 2, 0)[3], 255, "{size}");
            assert_eq!(at(0, size / 2)[3], 255, "{size}");
            // The accent color away from the lane (blue, green, red, alpha).
            assert_eq!(at(size / 4, size / 4), [255, 149, 168, 255], "{size}");
            assert_eq!(at(size * 3 / 4, size * 3 / 4), [255, 149, 168, 255], "{size}");
            // The lane runs from the bottom left to the top right, through the middle.
            assert_eq!(at(size / 2, size / 2 - 1), [41, 11, 17, 255], "{size}");
            assert_eq!(at(size / 4, size - 1 - size / 4), [41, 11, 17, 255], "{size}");
        }
        assert!(icon_pixels(0).is_empty());
    }

    #[test]
    fn the_mask_marks_the_see_through_pixels_in_rows_of_whole_16_bits() {
        for (size, row) in [(16usize, 2usize), (20, 4), (32, 4), (33, 6), (64, 8)] {
            let pixels = icon_pixels(size);
            let mask = icon_mask(&pixels, size);
            assert_eq!(mask.len(), row * size, "{size}");
            for y in 0..size {
                for x in 0..size {
                    let set = mask[y * row + x / 8] & (0x80 >> (x % 8)) != 0;
                    assert_eq!(set, pixels[(y * size + x) * 4 + 3] == 0, "{size} {x},{y}");
                }
            }
            // The first pixel is a cut-off corner: the first bit of the first byte.
            assert_eq!(mask[0] & 0x80, 0x80);
        }
    }

    #[test]
    fn text_for_windows_ends_in_a_zero() {
        assert_eq!(wide("ab"), [97, 98, 0]);
        assert_eq!(wide(""), [0]);
    }

    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn the_icon_record_has_the_size_and_text_windows_expects() {
        assert_eq!(std::mem::size_of::<win::NotifyIconData>(), 976);
        let data = win::icon_data(5, 6);
        // SAFETY: the record is plain numbers; this reads its first four bytes.
        let size = unsafe { *(&data as *const win::NotifyIconData as *const u32) };
        assert_eq!(size, 976);
    }

    #[cfg(windows)]
    #[test]
    fn windows_makes_an_icon_from_the_picture() {
        let icon = win::make_icon(0);
        assert_ne!(icon, 0);
        assert!(win::destroy_icon(icon));
        // Taking away an icon that was never added does nothing.
        remove();
    }
}
