//! Everything that touches the machine. Reads are plain; the only write is the manifest, and it is written to a temporary file first and moved into place, so a crash or a pulled cable leaves either
//! the old manifest or the new one, never half of one. The content files of the library are never opened for writing.
pub mod http;
pub mod reading;

use library_core::date::Date;
use library_core::rel;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const CHUNK: usize = 1024 * 1024;

/// SHA-256 of a file as lowercase hex, and the number of bytes read. `progress` is told the running byte count after every megabyte.
pub fn hash_file(path: &Path, mut progress: impl FnMut(u64)) -> io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
        progress(total);
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

/// What a walk of the library folder found.
#[derive(Debug, Default)]
pub struct Walked {
    /// Every regular file: its path relative to the root, `/`-separated, and its size.
    pub files: Vec<(String, u64)>,
    /// Folders or files that could not be read, or whose names are not valid Unicode, with the reason. These make a verify run "could not determine" for those parts.
    pub unreadable: Vec<(String, String)>,
}

/// Lists every regular file under `root`. Links are not followed and not listed (a link could point outside the library or loop). The root itself failing to open is an error;
/// anything below it that fails is recorded in `unreadable` and the walk goes on.
pub fn walk(root: &Path) -> io::Result<Walked> {
    let mut walked = Walked::default();
    let mut pending: Vec<PathBuf> = vec![root.to_path_buf()];
    let mut first = true;
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if first => return Err(e),
            Err(e) => {
                walked.unreadable.push((relative(root, &dir), e.to_string()));
                continue;
            }
        };
        first = false;
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    walked.unreadable.push((relative(root, &dir), e.to_string()));
                    continue;
                }
            };
            let path = entry.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(e) => {
                    walked.unreadable.push((relative(root, &path), e.to_string()));
                    continue;
                }
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                pending.push(path);
            } else if meta.is_file() {
                match relative_checked(root, &path) {
                    Some(rel) => walked.files.push((rel, meta.len())),
                    None => walked.unreadable.push((relative(root, &path), "the name is not valid Unicode".into())),
                }
            }
        }
    }
    walked.files.sort();
    walked.unreadable.sort();
    Ok(walked)
}

fn relative_checked(root: &Path, path: &Path) -> Option<String> {
    let rest = path.strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = rest.components().map(|c| c.as_os_str().to_str()).collect();
    Some(parts?.join("/"))
}

fn relative(root: &Path, path: &Path) -> String {
    relative_checked(root, path).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The path of `path` below `root` in the manifest's spelling (empty for the root itself), if it lies inside it. Both are resolved first, so `..` and drive-letter tricks cannot reach outside.
pub fn inside(root: &Path, path: &Path) -> io::Result<Option<String>> {
    let root = fs::canonicalize(root)?;
    let path = fs::canonicalize(path)?;
    Ok(relative_checked(&root, &path))
}

/// Reads the manifest text. `Ok(None)` when the file does not exist (a library with no manifest yet); other failures are errors.
pub fn read_manifest(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(text))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Where the manifest's temporary copy lives while it is being written.
pub fn temp_path(manifest: &Path) -> PathBuf {
    let mut name = manifest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(rel::TMP);
    manifest.with_file_name(name)
}

/// The manifest and its temporary copy as paths below `root`, so a verify run does not report the tool's own files as unlisted. Empty if the manifest's folder is not inside the root.
pub fn own_paths(root: &Path, manifest: &Path) -> Vec<String> {
    let (Some(name), Ok(root)) = (manifest.file_name().and_then(|n| n.to_str()), fs::canonicalize(root)) else { return Vec::new() };
    let dir = match manifest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let Some(rel_dir) = fs::canonicalize(dir).ok().and_then(|d| relative_checked(&root, &d)) else { return Vec::new() };
    let prefix = if rel_dir.is_empty() { String::new() } else { format!("{rel_dir}/") };
    vec![format!("{prefix}{name}"), format!("{prefix}{name}{}", rel::TMP)]
}

/// Writes the manifest atomically: temporary file in the same folder, flushed to disk, then moved over the old one.
pub fn write_manifest(path: &Path, text: &str) -> io::Result<()> {
    let tmp = temp_path(path);
    let result = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Bytes free on the drive that holds `path`, for the current user (quotas count). `LIBRARY_FREE_BYTES` overrides it so tests never depend on a real drive.
pub fn free_space(path: &Path) -> io::Result<u64> {
    if let Some(forced) = std::env::var("LIBRARY_FREE_BYTES").ok().and_then(|v| v.parse::<u64>().ok()) {
        return Ok(forced);
    }
    free_space_of_drive(path)
}

#[cfg(windows)]
fn free_space_of_drive(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call; the three out pointers are valid, and null is allowed for the two this code does not want.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(free) }
}

#[cfg(not(windows))]
fn free_space_of_drive(_path: &Path) -> io::Result<u64> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "free space is only read on Windows"))
}

/// MD5 of a file as lowercase hex. Only for checking a download against a mirror's `.md5` file; the manifest never uses it.
pub fn md5_file(path: &Path) -> io::Result<String> {
    use md5::Md5;
    let mut file = File::open(path)?;
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Held while this process changes the manifest, so two runs cannot overwrite each other's rows. The lock is a file beside the manifest; it is removed when the guard is dropped.
/// A crash can leave it behind: the error says which file to delete once no run is active.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
}

pub fn lock(manifest: &Path) -> io::Result<Lock> {
    let mut name = manifest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(rel::LOCK);
    let path = manifest.with_file_name(name);
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            let _ = writeln!(file, "held by process {}", std::process::id());
            Ok(Lock { path })
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("another run is changing the manifest ({} exists); if no run is active, delete that file", path.display()),
        )),
        Err(e) => Err(e),
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// A `kiwix-serve.exe` somewhere under `<root>/tools`, if one has been unpacked there (the first by path when there are several).
pub fn find_kiwix_serve(root: &Path) -> Option<PathBuf> {
    let walked = walk(&root.join("tools")).ok()?;
    walked
        .files
        .into_iter()
        .map(|(rel, _)| rel)
        .find(|rel| rel.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case("kiwix-serve.exe")))
        .map(|rel| root.join("tools").join(rel))
}

/// Whether nothing is listening on this machine's `port`: a bind attempt on 127.0.0.1 that is dropped at once.
pub fn port_is_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// Today's date in UTC. The clock is read here so the rules in `library_core` stay pure.
pub fn today() -> Date {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Date::from_unix_days((secs / 86_400) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashing_matches_a_known_digest_and_reports_progress() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abc.txt");
        fs::write(&file, b"abc").unwrap();
        let mut seen = Vec::new();
        let (hash, bytes) = hash_file(&file, |n| seen.push(n)).unwrap();
        assert_eq!(hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!((bytes, seen), (3, vec![3]));
    }

    #[test]
    fn hashing_an_empty_file_and_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        fs::write(&empty, b"").unwrap();
        assert_eq!(hash_file(&empty, |_| {}).unwrap(), ("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".to_string(), 0));
        assert!(hash_file(&dir.path().join("nope"), |_| {}).is_err());
    }

    #[test]
    fn a_walk_lists_files_below_the_root_with_slashes_and_sizes() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("top.txt"), b"12").unwrap();
        fs::write(dir.path().join("a/b/deep.txt"), b"1234").unwrap();
        let walked = walk(dir.path()).unwrap();
        assert_eq!(walked.files, vec![("a/b/deep.txt".to_string(), 4), ("top.txt".to_string(), 2)]);
        assert!(walked.unreadable.is_empty());
    }

    #[test]
    fn a_walk_of_a_missing_root_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(walk(&dir.path().join("gone")).is_err());
    }

    #[test]
    fn inside_gives_the_manifest_spelling_and_refuses_paths_outside() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        fs::create_dir_all(root.join("x")).unwrap();
        fs::write(root.join("x/f.txt"), b"1").unwrap();
        fs::write(dir.path().join("outside.txt"), b"1").unwrap();
        assert_eq!(inside(&root, &root.join("x/f.txt")).unwrap(), Some("x/f.txt".to_string()));
        assert_eq!(inside(&root, &root.join("x/../x/f.txt")).unwrap(), Some("x/f.txt".to_string()));
        assert_eq!(inside(&root, &root.join("../outside.txt")).unwrap(), None);
        assert_eq!(inside(&root, &root).unwrap(), Some(String::new()));
    }

    #[test]
    fn the_manifest_is_written_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manifest.csv");
        assert_eq!(read_manifest(&path).unwrap(), None);
        write_manifest(&path, "one\n").unwrap();
        write_manifest(&path, "two\n").unwrap();
        assert_eq!(read_manifest(&path).unwrap().as_deref(), Some("two\n"));
        assert!(!temp_path(&path).exists());
    }

    #[test]
    fn a_failed_write_leaves_the_old_manifest_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manifest.csv");
        write_manifest(&path, "old\n").unwrap();
        fs::create_dir(temp_path(&path)).unwrap(); // a folder where the temporary file must go: creating it fails
        assert!(write_manifest(&path, "new\n").is_err());
        assert_eq!(read_manifest(&path).unwrap().as_deref(), Some("old\n"));
    }

    #[test]
    fn a_byte_order_mark_is_dropped_when_reading() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.csv");
        fs::write(&path, "\u{feff}path\n").unwrap();
        assert_eq!(read_manifest(&path).unwrap().as_deref(), Some("path\n"));
    }

    #[test]
    fn free_space_of_a_real_folder_is_readable_and_of_a_missing_one_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_space_of_drive(dir.path()).unwrap() > 0);
        assert!(free_space_of_drive(&dir.path().join("gone")).is_err());
    }

    #[test]
    fn md5_matches_a_known_digest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abc.txt");
        fs::write(&file, b"abc").unwrap();
        assert_eq!(md5_file(&file).unwrap(), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn a_second_lock_is_refused_until_the_first_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("manifest.csv");
        let first = lock(&manifest).unwrap();
        let err = lock(&manifest).unwrap_err();
        assert!(err.to_string().contains("another run") && err.to_string().contains("delete that file"), "{err}");
        drop(first);
        assert!(lock(&manifest).is_ok());
        assert!(!dir.path().join("manifest.csv.library-lock").exists());
    }

    #[test]
    fn finishing_a_download_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (part, dest) = (dir.path().join("a.part"), dir.path().join("a"));
        fs::write(&part, b"new").unwrap();
        fs::write(&dest, b"old").unwrap();
        assert!(http::finish(&part, &dest).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        assert!(part.exists());
        fs::remove_file(&dest).unwrap();
        http::finish(&part, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new");
    }

    #[test]
    fn kiwix_serve_is_found_below_tools_at_any_depth_and_only_there() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(find_kiwix_serve(root), None);
        fs::create_dir_all(root.join("tools/kiwix-tools_win-x86_64-3.8.1")).unwrap();
        fs::write(root.join("tools/kiwix-tools_win-x86_64-3.8.1/Kiwix-Serve.EXE"), b"x").unwrap();
        fs::write(root.join("kiwix-serve.exe"), b"outside tools: not used").unwrap();
        assert_eq!(find_kiwix_serve(root), Some(root.join("tools").join("kiwix-tools_win-x86_64-3.8.1/Kiwix-Serve.EXE")));
    }

    #[test]
    fn a_port_in_use_is_not_free() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(!port_is_free(port));
        drop(listener);
        assert!(port_is_free(port));
    }

    #[test]
    fn today_is_a_plausible_date() {
        assert!(today().year() >= 2026);
    }
}
