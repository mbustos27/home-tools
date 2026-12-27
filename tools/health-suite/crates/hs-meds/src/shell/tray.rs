//! The tray icon, on its own thread with a hidden window, in the reminder process. "Open" starts the window process (or brings it
//! forward); the window process tells this one when it wrote something or when Quit was chosen, through messages to the tray window.
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, GetDC, ReleaseDC};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_MAIN: u32 = WM_APP + 2;
const WM_TOOLTIP: u32 = WM_APP + 3;
const WM_SYNC: u32 = WM_APP + 4;
const ID_OPEN: usize = 1;
const ID_QUIT: usize = 2;
const CLASS: PCWSTR = w!("HealthSuiteMedsTray");

/// What the tray, the window and the scheduler share.
#[derive(Default)]
pub struct Control {
    pub tooltip: Mutex<String>,
    tray: AtomicIsize,
    /// Ends the program (set by main).
    pub quit: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Opens the window or brings it forward (set by main).
    pub open: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// The window process wrote to the data (set by main).
    pub sync: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

static CONTROL: OnceLock<Arc<Control>> = OnceLock::new();

fn hwnd(v: isize) -> HWND {
    HWND(v as *mut _)
}

fn show_main(c: &Control) {
    if let Some(open) = c.open.get() {
        open();
    }
}

/// Ask the tray thread to refresh the tooltip from `Control::tooltip`.
pub fn refresh_tooltip(c: &Control) {
    let t = c.tray.load(Ordering::SeqCst);
    if t != 0 {
        unsafe {
            let _ = PostMessageW(Some(hwnd(t)), WM_TOOLTIP, WPARAM(0), LPARAM(0));
        }
    }
}

/// From a second copy of the program: ask the running one to show its window.
pub fn signal_running_copy() -> bool {
    unsafe {
        match FindWindowW(CLASS, PCWSTR::null()) {
            Ok(h) if !h.is_invalid() => {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                PostMessageW(Some(h), WM_SHOW_MAIN, WPARAM(0), LPARAM(0)).is_ok()
            }
            _ => false,
        }
    }
}

fn post_to_running(msg: u32, wp: usize) -> bool {
    unsafe {
        match FindWindowW(CLASS, PCWSTR::null()) {
            Ok(h) if !h.is_invalid() => PostMessageW(Some(h), msg, WPARAM(wp), LPARAM(0)).is_ok(),
            _ => false,
        }
    }
}

/// From the window process: the data changed, read it now.
pub fn signal_sync() -> bool {
    post_to_running(WM_SYNC, 0)
}

/// From the window process: Quit was chosen, so the reminders stop too.
pub fn signal_quit() -> bool {
    post_to_running(WM_COMMAND, ID_QUIT)
}

/// Brings forward the top-level window of process `pid`, if it has one. False when there is none.
pub fn focus_process(pid: u32) -> bool {
    struct Find {
        pid: u32,
        found: HWND,
    }
    extern "system" fn each(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let f = unsafe { &mut *(lp.0 as *mut Find) };
        let mut p = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut p)) };
        if p == f.pid && unsafe { IsWindowVisible(h) }.as_bool() {
            f.found = h;
            return false.into();
        }
        true.into()
    }
    let mut f = Find { pid, found: HWND::default() };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut Find as isize));
        if f.found.is_invalid() {
            return false;
        }
        if IsIconic(f.found).as_bool() {
            let _ = ShowWindow(f.found, SW_RESTORE);
        }
        let _ = SetForegroundWindow(f.found);
    }
    true
}

fn make_icon(size: i32) -> HICON {
    let rgba = super::icon_rgba(size as u32);
    unsafe {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = GetDC(None);
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0);
        ReleaseDC(None, dc);
        let Ok(color) = color else { return LoadIconW(None, IDI_APPLICATION).unwrap_or_default() };
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        for (i, p) in rgba.chunks(4).enumerate() {
            // BGRA, premultiplied
            let a = p[3] as u32;
            dst[i * 4] = (p[2] as u32 * a / 255) as u8;
            dst[i * 4 + 1] = (p[1] as u32 * a / 255) as u8;
            dst[i * 4 + 2] = (p[0] as u32 * a / 255) as u8;
            dst[i * 4 + 3] = p[3];
        }
        let mask = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

fn tip_into(buf: &mut [u16; 128], text: &str) {
    let mut t: String = text.chars().take(120).collect();
    if t.is_empty() {
        t = super::toast::DISPLAY_NAME.to_string();
    }
    let w: Vec<u16> = t.encode_utf16().take(127).collect();
    buf.fill(0);
    buf[..w.len()].copy_from_slice(&w);
}

fn icon_data(h: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }
}

fn add_icon(h: HWND, icon: HICON, c: &Control) {
    let mut d = icon_data(h);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = icon;
    tip_into(&mut d.szTip, &c.tooltip.lock().map(|s| s.clone()).unwrap_or_default());
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
    }
}

static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
static ICON: AtomicIsize = AtomicIsize::new(0);

fn menu(h: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, ID_OPEN, w!("Open"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, ID_QUIT, w!("Quit (reminders stop)"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h);
        let _ = TrackPopupMenu(m, TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
        let _ = DestroyMenu(m);
    }
}

extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(c) = CONTROL.get() else { return unsafe { DefWindowProcW(h, msg, wp, lp) } };
    match msg {
        WM_TRAY => {
            match (lp.0 & 0xffff) as u32 {
                WM_LBUTTONUP => show_main(c),
                WM_RBUTTONUP | WM_CONTEXTMENU => menu(h),
                _ => {}
            }
            LRESULT(0)
        }
        WM_SHOW_MAIN => {
            show_main(c);
            LRESULT(0)
        }
        WM_SYNC => {
            if let Some(f) = c.sync.get() {
                f();
            }
            LRESULT(0)
        }
        WM_TOOLTIP => {
            let mut d = icon_data(h);
            d.uFlags = NIF_TIP;
            tip_into(&mut d.szTip, &c.tooltip.lock().map(|s| s.clone()).unwrap_or_default());
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xffff {
                ID_OPEN => show_main(c),
                ID_QUIT => {
                    unsafe {
                        let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(h));
                    }
                    if let Some(q) = c.quit.get() {
                        q();
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        m if Some(&m) == TASKBAR_CREATED.get() => {
            // Explorer restarted: the icon must be added again
            add_icon(h, HICON(ICON.load(Ordering::SeqCst) as *mut _), c);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// Starts the tray thread. Returns once the tray window exists.
pub fn start(c: Arc<Control>) {
    let _ = CONTROL.set(c.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || unsafe {
            let inst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: CLASS, ..Default::default() };
            RegisterClassW(&wc);
            let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
            // a real (hidden) top-level window, so it also gets broadcast messages
            let h = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, w!("Medications tray"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(inst.into()), None);
            let Ok(h) = h else {
                let _ = tx.send(());
                return;
            };
            c.tray.store(h.0 as isize, Ordering::SeqCst);
            let icon = make_icon(GetSystemMetrics(SM_CXSMICON).max(16));
            ICON.store(icon.0 as isize, Ordering::SeqCst);
            add_icon(h, icon, &c);
            let _ = tx.send(());
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        })
        .expect("the tray thread starts");
    let _ = rx.recv();
}

/// Removes the tray icon (on exit).
pub fn remove(c: &Control) {
    let t = c.tray.load(Ordering::SeqCst);
    if t != 0 {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd(t)));
        }
    }
}
