//! What the installer asks of Windows: shortcuts, the list of installed apps, running programs, folders and dialogs.
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HWND, WAIT_OBJECT_0};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyValueW, RegDeleteTreeW, RegEnumValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, IShellLinkW,
    KF_FLAG_DEFAULT, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SHCreateItemFromParsingName, SHGetKnownFolderPath,
    SIGDN_FILESYSPATH, ShellExecuteW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IDYES, IsIconic, MB_ICONERROR, MB_ICONINFORMATION, MB_YESNO, MSG, MessageBoxW, PostMessageW, SW_RESTORE, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindow,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR, w};

fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

unsafe fn taken(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

fn known(id: &GUID) -> PathBuf {
    unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)
            .map(|p| taken(p).into())
            .unwrap_or_default()
    }
}

pub fn local_app_data() -> PathBuf {
    known(&FOLDERID_LocalAppData)
}
pub fn start_menu() -> PathBuf {
    known(&FOLDERID_Programs)
}
pub fn desktop() -> PathBuf {
    known(&FOLDERID_Desktop)
}

pub fn shortcut(at: &Path, target: &Path, args: &str, about: &str, icon: &Path) -> Result<(), String> {
    com();
    if let Some(d) = at.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let made = unsafe {
        (|| -> windows::core::Result<()> {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            l.SetPath(&HSTRING::from(target))?;
            l.SetArguments(&HSTRING::from(args))?;
            l.SetDescription(&HSTRING::from(about))?;
            l.SetWorkingDirectory(&HSTRING::from(target.parent().unwrap_or(target)))?;
            l.SetIconLocation(&HSTRING::from(icon), 0)?;
            l.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
        })()
    };
    made.map_err(|e| format!("{}: {}", at.display(), e.message()))
}

/// Where a shortcut leads.
pub fn shortcut_target(at: &Path) -> Option<PathBuf> {
    com();
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        l.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(at), Default::default()).ok()?;
        let mut b = [0u16; 1024];
        l.GetPath(&mut b, std::ptr::null_mut(), 0).ok()?;
        Some(String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0)?]).into())
    }
}

/// Explorer draws the icons again.
pub fn icons_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) }
}

pub enum Value<'a> {
    Text(&'a str),
    Number(u32),
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Makes the key under HKEY_CURRENT_USER and writes its values.
pub fn write_key(key: &str, values: &[(&str, Value)]) -> Result<(), String> {
    let say = |e: windows::core::Error| format!("Windows did not save HKCU\\{key}: {}", e.message());
    unsafe {
        let mut h = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut h,
            None,
        )
        .ok()
        .map_err(say)?;
        let mut done = Ok(());
        for (name, v) in values {
            let (kind, bytes) = match v {
                Value::Text(t) => (REG_SZ, wide(t).iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>()),
                Value::Number(n) => (REG_DWORD, n.to_le_bytes().to_vec()),
            };
            done = done.and(RegSetValueExW(h, &HSTRING::from(*name), None, kind, Some(&bytes)).ok());
        }
        let _ = RegCloseKey(h);
        done.map_err(say)
    }
}

pub fn read_text(key: &str, name: &str) -> Option<String> {
    let mut b = [0u16; 2048];
    let mut n = size_of_val(&b) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(b.as_mut_ptr() as *mut c_void),
            Some(&mut n),
        )
        .ok()
        .ok()?;
    }
    Some(String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
}

#[cfg(test)]
pub fn write_text(key: &str, name: &str, text: &str) -> Result<(), String> {
    write_key(key, &[(name, Value::Text(text))])
}

pub fn delete_value(key: &str, name: &str) {
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name));
    }
}

pub fn delete_key(key: &str) -> Result<(), String> {
    let r = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    r.ok().map_err(|e| format!("Windows did not remove HKCU\\{key}: {}", e.message()))
}

/// The names of a key's values.
pub fn value_names(key: &str) -> Vec<String> {
    let mut out = vec![];
    unsafe {
        let mut h = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, KEY_READ, &mut h).is_err() {
            return out;
        }
        for i in 0.. {
            let mut b = [0u16; 512];
            let mut n = b.len() as u32;
            if RegEnumValueW(h, i, Some(PWSTR(b.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&b[..n as usize]));
        }
        let _ = RegCloseKey(h);
    }
    out
}

/// Every running program this user can see, with its file.
pub fn programs() -> Vec<(u32, PathBuf)> {
    let mut out = vec![];
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(all, &mut e).is_ok();
        while more {
            if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                let mut b = [0u16; 1024];
                let mut n = b.len() as u32;
                if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).is_ok() {
                    out.push((e.th32ProcessID, String::from_utf16_lossy(&b[..n as usize]).into()));
                }
                let _ = CloseHandle(h);
            }
            more = Process32NextW(all, &mut e).is_ok();
        }
        let _ = CloseHandle(all);
    }
    out
}

/// Ends a program and waits until it is gone.
pub fn end(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) else {
            return false;
        };
        let _ = TerminateProcess(h, 1);
        let gone = WaitForSingleObject(h, 5000) == WAIT_OBJECT_0;
        let _ = CloseHandle(h);
        gone
    }
}

/// Waits until a program has ended, at most half a minute.
pub fn wait_for(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 30_000);
            let _ = CloseHandle(h);
        }
    }
}

pub fn pick_folder(owner: isize, start: &Path) -> Option<PathBuf> {
    com();
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS).ok()?;
        d.SetTitle(w!("Where Home Tools goes")).ok()?;
        let near = start.ancestors().find(|p| p.is_dir());
        if let Some(i) = near.and_then(|p| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(p), None).ok()) {
            let _ = d.SetFolder(&i);
        }
        d.Show(Some(HWND(owner as *mut c_void))).ok()?;
        Some(taken(d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?).into())
    }
}

pub fn round_corners(hwnd: isize) {
    let round = DWMWCP_ROUND; // Windows 11; Windows 10 keeps square corners
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(hwnd as *mut c_void),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const c_void,
            4,
        );
    }
}

/// The title bar in this color, with black or white text, whichever reads better. Windows 10 only knows light and dark.
pub fn title_bar(hwnd: isize, (r, g, b): (u8, u8, u8)) {
    let dark = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 < 128_000;
    let back = u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16;
    let text: u32 = if dark { 0x00ff_ffff } else { 0x0020_2020 };
    let all = [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark)),
        (DWMWA_CAPTION_COLOR, back),
        (DWMWA_BORDER_COLOR, back),
        (DWMWA_TEXT_COLOR, text),
    ];
    for (what, value) in all {
        unsafe {
            let _ = DwmSetWindowAttribute(HWND(hwnd as *mut c_void), what, &value as *const u32 as *const c_void, 4);
        }
    }
}

/// Brings a tool's own window to the front, found by its title. False: there is none.
pub fn front_by_title(title: &str) -> bool {
    unsafe {
        let Ok(w) = FindWindowW(PCWSTR::null(), &HSTRING::from(title)) else {
            return false;
        };
        if IsIconic(w).as_bool() {
            let _ = ShowWindow(w, SW_RESTORE);
        }
        let _ = SetForegroundWindow(w);
        true
    }
}

pub fn is_open(class: &str) -> bool {
    unsafe { FindWindowW(&HSTRING::from(class), PCWSTR::null()).is_ok() }
}

/// Brings the window of this class to the front and posts it a message.
pub fn bring_forward(class: &str, message: u32) {
    unsafe {
        let Ok(w) = FindWindowW(&HSTRING::from(class), PCWSTR::null()) else {
            return;
        };
        if IsIconic(w).as_bool() {
            let _ = ShowWindow(w, SW_RESTORE);
        }
        let _ = SetForegroundWindow(w);
        let _ = PostMessageW(Some(w), message, Default::default(), Default::default());
    }
}

/// The number of a message from the event loop's hook.
pub fn message(m: *const c_void) -> u32 {
    // The hook hands over a MSG that lives for the length of the call.
    unsafe { (*(m as *const MSG)).message }
}

/// Windows groups taskbar buttons by this name. Without it every tool would share one button.
pub fn own_taskbar_button(id: &str) {
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(id));
    }
}

/// Opens a page, folder or program the way a double click does.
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

pub fn say(text: &str, wrong: bool) {
    let icon = if wrong { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Home Tools"), icon);
    }
}

pub fn ask(text: &str) -> bool {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Home Tools"), MB_YESNO | MB_ICONINFORMATION) == IDYES }
}
