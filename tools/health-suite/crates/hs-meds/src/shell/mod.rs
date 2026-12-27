//! Windows-only parts: time zone, toasts, the tray icon, one copy running, start with Windows, the app icon.
pub mod toast;
pub mod tray;
pub mod tz;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::{PCWSTR, w};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// True if this is the only copy running. A second copy asks the first to show its window, then exits.
pub fn first_instance() -> bool {
    let h = unsafe { CreateMutexW(None, true, w!("Local\\HealthSuite.Meds.Running")) };
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    // the handle is kept for the life of the process
    std::mem::forget(h);
    !exists
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "HealthSuiteMeds";

fn run_command(app: &std::path::Path) -> String {
    format!("\"{}\" --hidden", app.display())
}

/// Is "start with Windows" on, for this copy of the program?
pub fn autostart_on() -> bool {
    std::env::current_exe().is_ok_and(|exe| autostart_on_for(&exe))
}

/// The same for the app at `app` (the command line asks about the hs-meds.exe next to it).
pub fn autostart_on_for(app: &std::path::Path) -> bool {
    let path = wide(RUN_KEY);
    let name = wide(RUN_VALUE);
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return false;
    }
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe { RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, None, Some(buf.as_mut_ptr() as *mut u8), Some(&mut size)) };
    let _ = unsafe { RegCloseKey(key) };
    if rc != ERROR_SUCCESS {
        return false;
    }
    let got = String::from_utf16_lossy(&buf[..(size as usize / 2)]).trim_end_matches('\0').to_string();
    got == run_command(app)
}

/// Turns "start with Windows" on or off: the per-user Run key, which Settings > Apps > Startup also lists.
pub fn set_autostart(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|_| "the program's own path is not known")?;
    set_autostart_for(&exe, on)
}

/// The same for the app at `app`.
pub fn set_autostart_for(app: &std::path::Path, on: bool) -> Result<(), String> {
    let path = wide(RUN_KEY);
    let name = wide(RUN_VALUE);
    let mut key = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, KEY_WRITE, &mut key) };
    if rc != ERROR_SUCCESS {
        return Err(format!("the startup list could not be opened: error {}", rc.0));
    }
    let rc = if on {
        let cmd = run_command(app);
        let bytes: Vec<u8> = wide(&cmd).iter().flat_map(|c| c.to_le_bytes()).collect();
        unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)) }
    } else {
        match unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) } {
            e if e == ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            e => e,
        }
    };
    let _ = unsafe { RegCloseKey(key) };
    if rc != ERROR_SUCCESS {
        return Err(format!("the startup entry could not be changed: error {}", rc.0));
    }
    Ok(())
}

/// Where a backup goes by default: Documents.
pub fn backup_dir() -> std::path::PathBuf {
    std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default().join("Documents")
}

/// Opens Settings > System > Notifications.
pub fn open_notification_settings() {
    let _ = std::process::Command::new("explorer.exe").arg("ms-settings:notifications").spawn();
}

/// The app icon as RGBA: a capsule on a diagonal, one half in the accent blue, the other light. Drawn in code, so no image file ships.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let (ax, ay, bx, by) = (0.30 * s, 0.70 * s, 0.70 * s, 0.30 * s);
    let r = 0.21 * s;
    let mut px = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((fx - ax) * dx + (fy - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            let (cx, cy) = (ax + t * dx, ay + t * dy);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            let edge = (r - 0.09 * s - d + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            // which half: the side of the line through the middle, perpendicular to the capsule
            let half = (fx - s / 2.0) * dx + (fy - s / 2.0) * dy < 0.0;
            let fill: [f32; 3] = if half { [0x8d as f32, 0xb4 as f32, 0xee as f32] } else { [0xee as f32, 0xf2 as f32, 0xf8 as f32] };
            let rim: [f32; 3] = [0x1f as f32, 0x3a as f32, 0x5f as f32];
            let i = ((y * size + x) * 4) as usize;
            for c in 0..3 {
                px[i + c] = (rim[c] + (fill[c] - rim[c]) * edge) as u8;
            }
            px[i + 3] = (cover * 255.0) as u8;
        }
    }
    px
}
