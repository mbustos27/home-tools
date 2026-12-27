//! Walks a folder tree in parallel and sizes every folder. Read-only: it lists names and sizes,
//! and reads only the first 1 KB of files named `.git` (to tell a git worktree from a repository).
//! Junctions and symbolic links are not followed; cloud-only files (OneDrive, Dropbox) count as 0
//! because they take no space on the drive. Folders named in `skip` are never opened.

use rayon::prelude::*;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Files this big are kept by name (FileGraph's big_files table).
pub const BIG_FILE: u64 = 100 * 1024 * 1024;

const OFFLINE: u32 = 0x1000;
const RECALL_ON_OPEN: u32 = 0x40000;
const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
const SPARSE: u32 = 0x200;
const COMPRESSED: u32 = 0x800;

pub const INSTALLER_EXTS: [&str; 8] = ["exe", "msi", "msix", "msixbundle", "iso", "zip", "7z", "rar"];

#[derive(Debug, Clone)]
pub struct FileRec {
    pub path: PathBuf,
    pub size: u64,
    pub mtime: u64,
}

#[derive(Debug, Default, Clone)]
pub struct Markers {
    pub cachedir_tag: bool,
    pub rustc_info: bool,
    /// Contents of a `.git` *file* (worktrees and submodules have one; repositories have a folder).
    pub git_file: Option<String>,
    /// A `.meta` file sits next to the files (Mod Organizer 2 and Wabbajack write one per download).
    pub mod_meta: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub depth: u32,
    pub own_bytes: u64,
    pub own_files: u64,
    pub total_bytes: u64,
    pub total_files: u64,
    /// Newest file change time below this folder (Unix seconds, 0 = no files).
    pub newest: u64,
    pub unreadable: bool,
    pub markers: Markers,
    /// Big files, and installer-type files sitting directly in a Downloads folder.
    pub files: Vec<FileRec>,
    /// Top extensions of this folder's own files, by bytes.
    pub exts: Vec<(String, u64)>,
    /// Sorted biggest first.
    pub children: Vec<Node>,
}

pub struct Scan {
    pub root: Node,
    pub unreadable: Vec<PathBuf>,
    /// Folders left out because the config names them (never opened, counted as 0).
    pub skipped: Vec<PathBuf>,
    pub seconds: f64,
    pub dirs: u64,
}

/// Lower-case path text without trailing separators, for comparing against `skip` entries.
pub fn key(p: &Path) -> String {
    p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase()
}

/// Whether `p` is a skipped folder or lies under one.
pub fn is_skipped(p: &Path, skip: &[PathBuf]) -> bool {
    let k = key(p);
    skip.iter()
        .map(|s| key(s))
        .any(|s| k == s || (k.starts_with(&s) && k[s.len()..].starts_with(['\\', '/'])))
}

pub fn scan(root: &Path, skip: &[PathBuf]) -> Scan {
    let errs = Mutex::new(Vec::new());
    let left_out = Mutex::new(Vec::new());
    let ctx = Walk {
        errs: &errs,
        left_out: &left_out,
        skip: skip.iter().map(|p| key(p)).collect(),
    };
    let started = Instant::now();
    let node = match rayon::ThreadPoolBuilder::new().stack_size(16 << 20).build() {
        Ok(pool) => pool.install(|| walk(root.to_path_buf(), 0, &ctx)),
        Err(_) => walk(root.to_path_buf(), 0, &ctx),
    };
    let mut unreadable = errs.into_inner().unwrap_or_default();
    unreadable.sort();
    let mut skipped = left_out.into_inner().unwrap_or_default();
    skipped.sort();
    let mut dirs = 0;
    visit(&node, &mut |_| dirs += 1);
    Scan {
        root: node,
        unreadable,
        skipped,
        seconds: started.elapsed().as_secs_f64(),
        dirs,
    }
}

/// Calls `f` on every folder, parents before children.
pub fn visit<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    f(n);
    for c in &n.children {
        visit(c, f);
    }
}

fn secs(t: std::io::Result<SystemTime>) -> u64 {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_small(p: &Path) -> Option<String> {
    let mut s = String::new();
    fs::File::open(p).ok()?.take(1024).read_to_string(&mut s).ok()?;
    Some(s)
}

#[cfg(windows)]
fn attributes(md: &fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    md.file_attributes()
}

#[cfg(not(windows))]
fn attributes(_md: &fs::Metadata) -> u32 {
    0
}

/// Bytes a sparse or compressed file actually uses (reads metadata only, never the contents).
#[cfg(windows)]
fn on_disk(p: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCompressedFileSizeW(name: *const u16, high: *mut u32) -> u32;
        fn GetLastError() -> u32;
    }
    let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut high = 0u32;
    // SAFETY: w is NUL-terminated and high is a valid u32.
    let low = unsafe { GetCompressedFileSizeW(w.as_ptr(), &mut high) };
    // SAFETY: plain call with no arguments.
    if low == u32::MAX && unsafe { GetLastError() } != 0 {
        return None;
    }
    Some((u64::from(high) << 32) | u64::from(low))
}

#[cfg(not(windows))]
fn on_disk(_p: &Path) -> Option<u64> {
    None
}

struct Walk<'a> {
    errs: &'a Mutex<Vec<PathBuf>>,
    left_out: &'a Mutex<Vec<PathBuf>>,
    skip: Vec<String>,
}

fn walk(path: PathBuf, depth: u32, ctx: &Walk) -> Node {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let mut n = Node {
        path: path.clone(),
        name,
        depth,
        own_bytes: 0,
        own_files: 0,
        total_bytes: 0,
        total_files: 0,
        newest: 0,
        unreadable: false,
        markers: Markers::default(),
        files: Vec::new(),
        exts: Vec::new(),
        children: Vec::new(),
    };
    let rd = match fs::read_dir(&path) {
        Ok(r) => r,
        Err(_) => {
            n.unreadable = true;
            if let Ok(mut e) = ctx.errs.lock() {
                e.push(path);
            }
            return n;
        }
    };
    let in_downloads = n.name.eq_ignore_ascii_case("downloads");
    let mut subdirs = Vec::new();
    let mut exts: HashMap<String, u64> = HashMap::new();
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue; // junctions and links point at space counted elsewhere
        }
        if ft.is_dir() {
            let p = e.path();
            if !ctx.skip.is_empty() && ctx.skip.contains(&key(&p)) {
                if let Ok(mut l) = ctx.left_out.lock() {
                    l.push(p);
                }
            } else {
                subdirs.push(p);
            }
            continue;
        }
        // On Windows this comes from the directory listing itself: no file is opened.
        let Ok(md) = e.metadata() else { continue };
        let attrs = attributes(&md);
        if attrs & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0 {
            continue; // cloud-only placeholder: no space used on this drive
        }
        // Sparse files (pre-allocated game downloads) and NTFS-compressed files use less than their length.
        let size = if attrs & (SPARSE | COMPRESSED) != 0 {
            on_disk(&e.path()).unwrap_or(md.len()).min(md.len())
        } else {
            md.len()
        };
        let mtime = secs(md.modified());
        n.own_bytes += size;
        n.own_files += 1;
        n.newest = n.newest.max(mtime);
        let fname = e.file_name().to_string_lossy().into_owned();
        match fname.as_str() {
            "CACHEDIR.TAG" => n.markers.cachedir_tag = true,
            ".rustc_info.json" => n.markers.rustc_info = true,
            ".git" => n.markers.git_file = read_small(&e.path()),
            _ => {}
        }
        let ext = Path::new(&fname)
            .extension()
            .map(|x| x.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if ext == "meta" {
            n.markers.mod_meta = true;
        }
        let installer = in_downloads && INSTALLER_EXTS.contains(&ext.as_str());
        *exts.entry(ext).or_default() += size;
        if size >= BIG_FILE || installer {
            n.files.push(FileRec {
                path: e.path(),
                size,
                mtime,
            });
        }
    }
    let mut top: Vec<(String, u64)> = exts.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top.truncate(8);
    n.exts = top;

    let mut children: Vec<Node> = subdirs.into_par_iter().map(|p| walk(p, depth + 1, ctx)).collect();
    children.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes).then_with(|| a.path.cmp(&b.path)));
    n.total_bytes = n.own_bytes + children.iter().map(|c| c.total_bytes).sum::<u64>();
    n.total_files = n.own_files + children.iter().map(|c| c.total_files).sum::<u64>();
    n.newest = children.iter().map(|c| c.newest).fold(n.newest, u64::max);
    n.children = children;
    n
}
