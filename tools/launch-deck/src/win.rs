//! Everything asked of Windows: the shortcut, the tray icon, installed apps and their pictures, opening things.

use crate::items::{Item, Kind, Target, is_clutter, shortcut_name};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Signal {
    Hotkey,
    Show,
    Settings,
    Quit,
    /// Another window came to the front.
    Front(isize),
    /// The shortcut could not be taken; another program has it.
    HotkeyTaken,
}

/// The clock on the wall.
pub fn local_now() -> crate::today::Now {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (t.wYear.into(), t.wMonth.into(), t.wDay.into(), t.wHour.into(), t.wMinute.into())
}

const CLASS: PCWSTR = w!("LaunchDeckSignals");
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_NAME: PCWSTR = w!("launch-deck");
const MSG_TRAY: u32 = WM_APP + 1;
const MSG_SHOW: u32 = WM_APP + 2;
const MSG_REKEY: u32 = WM_APP + 3;

struct Side {
    send: Box<dyn Fn(Signal)>,
    taskbar_made: u32,
}
thread_local!(static SIDE: RefCell<Option<Side>> = const { RefCell::new(None) });

fn send(s: Signal) {
    SIDE.with_borrow(|x| {
        if let Some(x) = x {
            (x.send)(s)
        }
    });
}

/// A program with a window has no console: borrow the one it was typed in, so what a command says is seen there.
pub fn use_callers_console() {
    use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        // A tool started from here must not hold the caller's pipe, or the caller waits until that tool closes.
        // PowerShell hands down more pipes than the three standard ones, so every handle this program was given counts.
        // Handles are small multiples of four, and a number that is not one is refused.
        for n in 1..4096usize {
            let _ = SetHandleInformation(HANDLE((n * 4) as *mut _), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
        }
    }
}

/// If launch-deck already runs, brings its window up and returns true.
pub fn wake_other() -> bool {
    unsafe {
        let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) else { return false };
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        PostMessageW(Some(h), MSG_SHOW, WPARAM(0), LPARAM(0)).is_ok()
    }
}

/// Tells the signals thread to take a new shortcut.
pub fn rekey(mods: u32, key: u32) {
    unsafe {
        if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
            let _ = PostMessageW(Some(h), MSG_REKEY, WPARAM(mods as usize), LPARAM(key as isize));
        }
    }
}

/// A hidden window on its own thread that receives the shortcut and the tray icon's clicks.
pub fn listen(mods: u32, key: u32, on: impl Fn(Signal) + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let taskbar_made = RegisterWindowMessageW(w!("TaskbarCreated"));
        SIDE.set(Some(Side {
            send: Box::new(on),
            taskbar_made,
        }));
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: hinst,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let made = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("launch-deck signals"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        );
        let Ok(h) = made else { return };
        take_key(h, mods, key);
        tray(h, NIM_ADD);
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(front),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    });
}

unsafe fn take_key(h: HWND, mods: u32, key: u32) {
    unsafe {
        let _ = UnregisterHotKey(Some(h), 1);
        if RegisterHotKey(Some(h), 1, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, key).is_err() {
            send(Signal::HotkeyTaken);
        }
    }
}

unsafe extern "system" fn front(_: HWINEVENTHOOK, _: u32, h: HWND, _: i32, _: i32, _: u32, _: u32) {
    send(Signal::Front(h.0 as isize));
}

fn tray(h: HWND, what: NOTIFY_ICON_MESSAGE) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let size = GetSystemMetrics(SM_CXSMICON);
        #[allow(clippy::manual_dangling_ptr)]
        let icon = LoadImageW(Some(hinst), PCWSTR(1 as *const u16), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
            .map(|i| HICON(i.0))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default();
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: h,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: MSG_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        for (a, b) in d.szTip.iter_mut().zip("launch-deck".encode_utf16()) {
            *a = b;
        }
        let _ = Shell_NotifyIconW(what, &d);
    }
}

/// A Windows notification from the tray icon.
pub fn notify(body: &str) {
    unsafe {
        let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) else { return };
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: h,
            uID: 1,
            uFlags: NIF_INFO,
            ..Default::default()
        };
        let room = d.szInfo.len() - 1;
        for (a, b) in d.szInfo[..room].iter_mut().zip(body.encode_utf16()) {
            *a = b;
        }
        for (a, b) in d.szInfoTitle.iter_mut().zip("launch-deck".encode_utf16()) {
            *a = b;
        }
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

/// Takes the tray icon away; Windows would otherwise keep a dead one until the mouse passes over it.
pub fn drop_tray() {
    unsafe {
        if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
            tray(h, NIM_DELETE);
        }
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_HOTKEY => send(Signal::Hotkey),
            MSG_SHOW => send(Signal::Show),
            MSG_REKEY => take_key(h, w.0 as u32, l.0 as u32),
            MSG_TRAY => match l.0 as u32 {
                WM_LBUTTONUP => send(Signal::Show),
                WM_RBUTTONUP => menu(h),
                _ => {}
            },
            _ if m == SIDE.with_borrow(|s| s.as_ref().map_or(0, |s| s.taskbar_made)) && m != 0 => tray(h, NIM_ADD),
            _ => return DefWindowProcW(h, m, w, l),
        }
        LRESULT(0)
    }
}

unsafe fn menu(h: HWND) {
    unsafe {
        let Ok(pop) = CreatePopupMenu() else { return };
        let on = starts_with_windows();
        let _ = AppendMenuW(pop, MF_STRING, 1, w!("Open"));
        let _ = AppendMenuW(pop, MF_STRING, 2, w!("Settings file"));
        let _ = AppendMenuW(
            pop,
            if on { MF_STRING | MF_CHECKED } else { MF_STRING },
            3,
            w!("Start with Windows"),
        );
        let _ = AppendMenuW(pop, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(pop, MF_STRING, 4, w!("Quit"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h); // without this the menu stays up after a click elsewhere
        let pick = TrackPopupMenu(pop, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, None, h, None);
        let _ = DestroyMenu(pop);
        match pick.0 {
            1 => send(Signal::Show),
            2 => send(Signal::Settings),
            3 => {
                let _ = set_starts_with_windows(!on);
            }
            4 => send(Signal::Quit),
            _ => {}
        }
    }
}

pub fn starts_with_windows() -> bool {
    startup_in(RUN_KEY)
}

/// An error says why Windows kept the old setting.
pub fn set_starts_with_windows(on: bool) -> Result<(), String> {
    set_startup_in(RUN_KEY, on)
}

fn startup_in(key: PCWSTR) -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, key, RUN_NAME, RRF_RT_REG_SZ, None, None, None).is_ok() }
}

fn set_startup_in(key: PCWSTR, on: bool) -> Result<(), String> {
    unsafe {
        let done = if !on {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key, RUN_NAME)
        } else {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let v: Vec<u16> = format!("\"{}\" --hidden", exe.display()).encode_utf16().chain([0]).collect();
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                RUN_NAME,
                REG_SZ.0,
                Some(v.as_ptr() as *const c_void),
                (v.len() * 2) as u32,
            )
        };
        done.ok().map_err(|e| format!("Windows did not save the setting: {}", e.message()))
    }
}

/// A full-screen game, video or presentation is in front.
pub fn full_screen_in_front() -> bool {
    unsafe {
        SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE)
    }
}

/// Shows the window in front at this place, with no frame at all (tao's own frameless window keeps a white edge).
pub fn show(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
    let hw = HWND(hwnd as *mut c_void);
    unsafe {
        SetWindowLongPtrW(hw, GWL_STYLE, (WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS).0 as isize);
        let round = DWMWCP_ROUND; // Windows 11; Windows 10 keeps square corners
        let _ = DwmSetWindowAttribute(hw, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const c_void, 4);
        let _ = SetWindowPos(hw, Some(HWND_TOPMOST), x, y, w, h, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        let _ = SetForegroundWindow(hw);
    }
}

pub fn hide(hwnd: isize) {
    unsafe {
        let _ = ShowWindow(HWND(hwnd as *mut c_void), SW_HIDE);
    }
}

/// Opens a path, page or app the way a double click does.
pub fn open(what: &str) -> Result<(), String> {
    let r = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(what),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("Windows could not open {what} (code {})", r.0 as isize))
    }
}

unsafe fn text(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// Every program Windows lists in its app folder, desktop and Store alike. `icons` keeps pictures between calls; new ones are
/// drawn only with `draw`, since that takes seconds the first time.
pub fn apps(icons: &mut HashMap<String, Option<String>>, draw: bool) -> Vec<Item> {
    let mut out = vec![];
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else {
            return out;
        };
        let Ok(list) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return out;
        };
        loop {
            let mut one = [None];
            let mut got = 0;
            if list.Next(&mut one, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(item) = one[0].take() else { break };
            let (Ok(name), Ok(id)) = (
                item.GetDisplayName(SIGDN_NORMALDISPLAY),
                item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING),
            ) else {
                continue;
            };
            let (name, id) = (text(name), text(id));
            if is_clutter(&name, &id) {
                continue;
            }
            let mut it = Item::new(Kind::App, &name, "", "", Target::Open(format!("shell:AppsFolder\\{id}")));
            if draw && !icons.contains_key(&id) {
                icons.insert(id.clone(), picture(&item));
            }
            it.icon = icons.get(&id).cloned().flatten();
            out.push(it);
        }
    }
    out
}

/// The shortcuts in a folder, by the name Explorer shows less "Shortcut".
pub fn shortcuts(dir: &std::path::Path, kind: Kind, icons: &mut HashMap<String, Option<String>>, draw: bool) -> Vec<Item> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let mut out = vec![];
    for e in rd.flatten() {
        let file = e.file_name().to_string_lossy().to_string();
        let path = e.path().to_string_lossy().to_string();
        let Some(name) = shortcut_name(&file).filter(|n| !is_clutter(n, "")) else {
            continue;
        };
        let mut it = Item::new(kind, name, "", "", Target::Open(path.clone()));
        if draw && !icons.contains_key(&path) {
            let made = unsafe {
                SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(&path), None)
                    .ok()
                    .and_then(|i| picture(&i))
            };
            icons.insert(path.clone(), made);
        }
        it.icon = icons.get(&path).cloned().flatten();
        out.push(it);
    }
    out
}

/// The item's icon as a PNG data: address.
unsafe fn picture(item: &IShellItem) -> Option<String> {
    use base64::Engine;
    const N: i32 = 48;
    unsafe {
        let f: IShellItemImageFactory = item.cast().ok()?;
        let bmp = f.GetImage(SIZE { cx: N, cy: N }, SIIGBF_ICONONLY).ok()?;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: N,
                biHeight: -N, // top row first
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (N * N * 4) as usize];
        let dc = GetDC(None);
        let rows = GetDIBits(
            dc,
            bmp,
            0,
            N as u32,
            Some(px.as_mut_ptr() as *mut c_void),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp.into());
        if rows != N {
            return None;
        }
        for p in px.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            let a = p[3] as u32;
            if a > 0 && a < 255 {
                for c in &mut p[..3] {
                    *c = (*c as u32 * 255 / a).min(255) as u8; // Windows stores colors already multiplied by alpha
                }
            }
        }
        let mut file = vec![];
        let mut enc = png::Encoder::new(&mut file, N as u32, N as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().ok()?.write_image_data(&px).ok()?;
        Some(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(file)
        ))
    }
}

/// Where Steam is installed.
pub fn steam_folder() -> Option<String> {
    let mut buf = [0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut len),
        )
        .ok()
        .ok()?;
    }
    let s = String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]);
    (!s.is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a key of its own, so the real setting is never touched.
    #[test]
    fn starting_with_windows_turns_on_and_off() {
        let key = w!("Software\\launch-deck-test");
        assert!(!startup_in(key));
        assert_eq!(set_startup_in(key, true), Ok(()));
        assert!(startup_in(key));
        assert_eq!(set_startup_in(key, false), Ok(()));
        assert!(!startup_in(key));
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, key);
        }
    }
}
