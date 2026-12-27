//! Finds a tool's running programs and closes them: asked first (Ctrl+C, or its window's close), ended only if that is not enough.

use crate::config::Tool;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use std::process::Child;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::System::Console::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR};

/// How long a tool gets to close by itself.
const GRACE: Duration = Duration::from_secs(3);
/// Programs that run someone else's file, so their own name says nothing about which tool it is.
const RUNNERS: [&str; 9] = [
    "python.exe",
    "pythonw.exe",
    "py.exe",
    "node.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "java.exe",
    "javaw.exe",
];
const SHELLS: [&str; 5] = ["cmd.exe", "powershell.exe", "pwsh.exe", "bash.exe", "conhost.exe"];

/// What launch-deck itself started, by tool name.
static STARTED: Mutex<Option<HashMap<String, Child>>> = Mutex::new(None);
/// A program can be attached to one console at a time.
static CONSOLE: Mutex<()> = Mutex::new(());

pub fn remember(tool: &str, child: Child) {
    let mut s = STARTED.lock().unwrap_or_else(|e| e.into_inner());
    s.get_or_insert_default().insert(tool.into(), child);
}

/// The process launch-deck started for this tool, while it runs.
fn started(tool: &str) -> Option<u32> {
    let mut s = STARTED.lock().unwrap_or_else(|e| e.into_inner());
    let c = s.as_mut()?.get_mut(tool)?;
    matches!(c.try_wait(), Ok(None)).then(|| c.id())
}

struct Open(HANDLE);
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Holding the process open also keeps its number from being given to another one.
fn handle(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> Option<Open> {
    unsafe { OpenProcess(rights, false, pid).ok().map(Open) }
}

fn image(pid: u32) -> Option<String> {
    let h = handle(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()? };
    Some(String::from_utf16_lossy(&buf[..len as usize]).to_lowercase())
}

fn file_name(path: &str) -> String {
    path.rsplit('\\').next().unwrap_or(path).to_lowercase()
}

/// Every process: (number, parent, file name).
fn processes() -> Vec<(u32, u32, String)> {
    let mut out = vec![];
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let _h = Open(h);
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(h, &mut e).is_ok();
        while more {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            out.push((
                e.th32ProcessID,
                e.th32ParentProcessID,
                String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase(),
            ));
            more = Process32NextW(h, &mut e).is_ok();
        }
    }
    out
}

/// Who answers on this port of 127.0.0.1.
fn port_owner(port: u16) -> Option<u32> {
    let mut len = 0u32;
    unsafe {
        let ask =
            |p: Option<*mut c_void>, len: &mut u32| GetExtendedTcpTable(p, len, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_LISTENER, 0);
        ask(None, &mut len);
        len += 4096; // the table may grow in between
        let mut buf = vec![0u32; len as usize / 4 + 1];
        if ask(Some(buf.as_mut_ptr() as *mut c_void), &mut len) != 0 {
            return None;
        }
        let t = buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID;
        let rows = std::slice::from_raw_parts(
            std::ptr::addr_of!((*t).table) as *const MIB_TCPROW_OWNER_PID,
            (*t).dwNumEntries as usize,
        );
        let on = |ip: [u8; 4]| {
            rows.iter()
                .find(|r| r.dwLocalAddr == u32::from_ne_bytes(ip) && u16::from_be(r.dwLocalPort as u16) == port)
                .map(|r| r.dwOwningPid)
        };
        on([127, 0, 0, 1]).or_else(|| on([0, 0, 0, 0]))
    }
}

/// A build renames a running program before it writes the new one, and Windows then reports the new name:
/// `x\notes.old.exe` is what `x\notes.exe` was.
fn set_aside(image: &str, run: &Path) -> bool {
    let run = run.to_string_lossy().to_lowercase();
    let Some(stem) = run.strip_suffix(".exe") else { return false };
    image
        .to_lowercase()
        .strip_prefix(stem)
        .and_then(|r| r.strip_prefix('.')?.strip_suffix(".exe"))
        .is_some_and(|mid| !mid.is_empty() && !mid.contains('\\'))
}

/// Is the program that holds the tool's port the tool? `run` is what the settings start.
fn is_tool(owner: &str, run: &Path) -> bool {
    if set_aside(owner, run) {
        return true;
    }
    let (owner, run) = (file_name(owner), file_name(&run.to_string_lossy()));
    let script = !run.ends_with(".exe"); // a .bat, or a bare name such as "python"
    owner == run || (script && RUNNERS.contains(&owner.as_str()))
}

/// The tool's processes. An error names the other program on its port.
fn find(t: &Tool) -> Result<Vec<u32>, String> {
    let mut out: Vec<u32> = started(&t.name).into_iter().collect();
    if t.port != 0 {
        if let Some(pid) = port_owner(t.port).filter(|p| !out.contains(p)) {
            let who = image(pid).unwrap_or_default();
            let ours = started(&t.name).is_some_and(|c| is_below(pid, c, &processes()));
            if !ours && !is_tool(&who, &t.program()) {
                let who = if who.is_empty() {
                    "another program".into()
                } else {
                    file_name(&who)
                };
                return Err(format!("Port {} is used by {who}, not {}. Nothing was closed.", t.port, t.name));
            }
            out.insert(0, pid);
        }
    } else {
        let run = t.program();
        // A bare name such as "python" could be anyone's; only what launch-deck started counts then.
        if run.is_absolute() {
            let (path, name) = (run.to_string_lossy().to_lowercase(), file_name(&run.to_string_lossy()));
            let stem = format!("{}.", name.trim_end_matches(".exe"));
            let same = processes().into_iter().filter(|p| p.2.starts_with(&stem)).map(|p| p.0);
            out.extend(same.filter(|p| image(*p).is_some_and(|i| i == path || set_aside(&i, &run))));
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

fn is_below(pid: u32, top: u32, all: &[(u32, u32, String)]) -> bool {
    let mut at = pid;
    for _ in 0..16 {
        if at == top {
            return true;
        }
        match all.iter().find(|p| p.0 == at) {
            Some(p) => at = p.1,
            None => return false,
        }
    }
    false
}

/// Positions of the tools that run.
pub fn running(tools: &[Tool]) -> HashSet<usize> {
    let ports: Vec<u16> = tools.iter().map(|t| t.port).collect();
    let mut up = crate::start::ports_up(&ports);
    up.extend(
        tools
            .iter()
            .enumerate()
            .filter(|(_, t)| t.port == 0 && find(t).is_ok_and(|p| !p.is_empty()))
            .map(|(i, _)| i),
    );
    up
}

/// When the process began.
fn began(pid: u32) -> Option<SystemTime> {
    let h = handle(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let (mut start, mut other) = (FILETIME::default(), [FILETIME::default(); 3]);
    let [a, b, c] = &mut other;
    unsafe { GetProcessTimes(h.0, &mut start, a, b, c).ok()? };
    let ticks = (start.dwHighDateTime as u64) << 32 | start.dwLowDateTime as u64; // 100 ns each, since 1601
    let since_1970 = ticks.checked_sub(116_444_736_000_000_000)?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_nanos(since_1970 * 100))
}

/// The tool runs, and its program file was replaced after it started. A script's own file says nothing about that.
fn outdated(t: &Tool) -> bool {
    let run = t.program();
    let path = run.to_string_lossy().to_lowercase();
    if !path.ends_with(".exe") {
        return false;
    }
    let Ok(m) = std::fs::metadata(&run) else { return false };
    // A copied file keeps its old "modified" time, but is created anew.
    let Some(put) = m.modified().ok().max(m.created().ok()) else {
        return false;
    };
    find(t).is_ok_and(|pids| {
        pids.iter()
            .any(|p| image(*p).is_some_and(|i| set_aside(&i, &run) || (i == path && began(*p).is_some_and(|b| b < put))))
    })
}

/// Which of the running tools have a newer program on the disk.
pub fn all_outdated(tools: &[Tool], up: &HashSet<usize>) -> HashSet<usize> {
    up.iter().copied().filter(|n| tools.get(*n).is_some_and(outdated)).collect()
}

unsafe extern "system" fn ignore(_: u32) -> BOOL {
    true.into()
}

/// Tools started from here listen to Ctrl+C even if whatever started launch-deck had it turned off, which is inherited.
pub fn hear_ctrl_c() {
    unsafe {
        let _ = SetConsoleCtrlHandler(None, false);
    }
}

/// Presses Ctrl+C in the program's console, unless something other than a shell shares that console. True: pressed.
fn ctrl_c(pid: u32, ours: &[u32], all: &[(u32, u32, String)]) -> bool {
    let _one = CONSOLE.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        if AttachConsole(pid).is_err() {
            return false; // it has no console
        }
        let _ = SetConsoleCtrlHandler(Some(ignore), true); // launch-deck is on that console for a moment too
        let mut there = [0u32; 64];
        let n = GetConsoleProcessList(&mut there) as usize;
        let me = GetCurrentProcessId();
        let alone = (1..=there.len()).contains(&n)
            && there[..n]
                .iter()
                .all(|p| *p == me || ours.contains(p) || all.iter().any(|a| a.0 == *p && SHELLS.contains(&a.2.as_str())));
        if alone {
            let _ = GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0);
            std::thread::sleep(Duration::from_millis(150));
        }
        let _ = FreeConsole();
        alone
    }
}

/// The windows on screen that belong to these processes.
fn windows_of(pids: &[u32]) -> Vec<HWND> {
    struct Look<'a>(&'a [u32], Vec<HWND>);
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            let look = &mut *(l.0 as *mut Look);
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if look.0.contains(&pid) && IsWindowVisible(h).as_bool() {
                look.1.push(h);
            }
        }
        true.into()
    }
    let mut look = Look(pids, vec![]);
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut look as *mut _ as isize));
    }
    look.1
}

fn wait_gone(open: &[Open], until: Instant) -> bool {
    open.iter().all(|h| {
        let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
        unsafe { WaitForSingleObject(h.0, left) == WAIT_OBJECT_0 }
    })
}

/// Closes the tool. An error says why it still runs.
pub fn close(t: &Tool) -> Result<(), String> {
    let pids = find(t)?;
    let rights = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    let open: Vec<Open> = pids.iter().filter_map(|p| handle(*p, rights)).collect();
    if open.len() < pids.len() && find(t)?.iter().any(|p| pids.contains(p) && handle(*p, rights).is_none()) {
        return Err(format!("Windows did not allow closing {}; it may run as administrator.", t.name));
    }
    let all = processes();
    let windows = windows_of(&pids);
    let mut asked = !windows.is_empty();
    for h in windows {
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    for p in &pids {
        asked |= ctrl_c(*p, &pids, &all);
    }
    let until = Instant::now() + GRACE;
    // A page has nothing to ask; a window may ask to save, so it is never ended while it is still up.
    while asked && !wait_gone(&open, Instant::now()) && Instant::now() < until {
        if t.port == 0 && windows_of(&pids).is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !wait_gone(&open, Instant::now()) {
        if !windows_of(&pids).is_empty() {
            return Err(format!("{} still has its window open. It may be asking something.", t.name));
        }
        for h in &open {
            unsafe {
                let _ = TerminateProcess(h.0, 1);
            }
        }
        if !wait_gone(&open, Instant::now() + GRACE) {
            return Err(format!("{} did not close.", t.name));
        }
    }
    if t.port != 0 && crate::start::port_up(t.port) {
        return Err(format!("{} closed, but something still answers on port {}.", t.name, t.port));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    #[test]
    fn a_port_is_closed_only_when_the_tool_holds_it() {
        assert!(is_tool("C:\\x\\Notes.exe", Path::new("D:\\other build\\notes.exe")));
        assert!(!is_tool("C:\\x\\chrome.exe", Path::new("C:\\x\\notes.exe")));
        assert!(!is_tool("C:\\x\\python.exe", Path::new("C:\\x\\notes.exe")));
        assert!(is_tool("C:\\x\\python.exe", Path::new("C:\\x\\Start.bat")));
        assert!(!is_tool("C:\\x\\chrome.exe", Path::new("C:\\x\\Start.bat")));
        // Replaced while it ran.
        assert!(is_tool("C:\\x\\notes.old.exe", Path::new("C:\\x\\Notes.exe")));
        assert!(!is_tool("C:\\y\\notes.old.exe", Path::new("C:\\x\\notes.exe")));
        assert!(!is_tool("C:\\x\\notes2.exe", Path::new("C:\\x\\notes.exe")));
    }

    #[test]
    fn a_strangers_port_is_named_and_left_alone() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(port_owner(port), Some(std::process::id()));
        let t = Tool {
            name: "Notes".into(),
            run: vec!["C:/none/notes.exe".into()],
            port,
            ..Tool::default()
        };
        let e = close(&t).unwrap_err();
        assert!(e.contains("not Notes. Nothing was closed."), "{e}");
    }

    #[test]
    fn a_program_replaced_while_it_runs_is_outdated() {
        let d = std::env::temp_dir().join(format!("launch-deck-new-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("deck-test-tool.exe");
        let ping = "C:/Windows/System32/ping.exe";
        std::fs::copy(ping, &exe).unwrap();
        let t = Tool {
            name: "Replace test".into(),
            dir: d.to_string_lossy().into(),
            run: vec![exe.to_string_lossy().into(), "-n".into(), "60".into(), "127.0.0.1".into()],
            ..Tool::default()
        };
        let one = std::slice::from_ref(&t);
        std::thread::sleep(Duration::from_millis(50));
        crate::start::start(&t, &d).unwrap();
        let before = all_outdated(one, &running(one));
        // The way a rebuild replaces a running program: the old file is renamed, a new one takes its place.
        std::fs::rename(&exe, d.join("deck-test-tool.old.exe")).unwrap();
        std::fs::copy(ping, &exe).unwrap();
        let replaced = all_outdated(one, &running(one));
        let closed = close(&t);
        crate::start::start(&t, &d).unwrap();
        let after = all_outdated(one, &running(one));
        let _ = close(&t);
        assert_eq!((before, replaced), (HashSet::new(), HashSet::from([0])));
        assert_eq!((closed, after), (Ok(()), HashSet::new()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_started_program_is_seen_and_closed() {
        let t = Tool {
            name: "Close test".into(),
            run: vec!["ping".into(), "-n".into(), "60".into(), "127.0.0.1".into()],
            ..Tool::default()
        };
        assert!(running(std::slice::from_ref(&t)).is_empty());
        let child = Command::new("ping")
            .args(&t.run[1..])
            .stdout(Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        remember(&t.name, child);
        assert_eq!(running(std::slice::from_ref(&t)), HashSet::from([0]));
        assert_eq!(close(&t), Ok(()));
        assert!(running(std::slice::from_ref(&t)).is_empty());
        assert_eq!(close(&t), Ok(()), "closing twice is fine");
    }
}
