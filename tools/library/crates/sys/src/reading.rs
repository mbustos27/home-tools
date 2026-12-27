//! One read of the library as it is now: the manifest laid against the sizes on disk, grouped by shelf. Shared by the browser window (`library ui`) and the native app, so both say the same thing.
//! No file's bytes are read and nothing is written. A drive that cannot be read is an error, never an empty or calm picture.
use crate::{find_kiwix_serve, free_space, own_paths, read_manifest, walk};
use library_core::manifest;
use library_core::rel;
use library_core::shelf::Shelves;
use library_core::titles::Titles;
use library_core::view::{self, View};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Everything a window needs from one read, so a request or a redraw only filters it.
pub struct Reading {
    pub view: View,
    /// Folders or files the walk could not read, with the reason: the picture is incomplete by that much.
    pub unreadable: Vec<(String, String)>,
    /// Downloads that were started and not finished (`.library-part`), with the bytes so far: `fetch` continues them.
    pub partials: Vec<(String, u64)>,
    /// Rows in the manifest.
    pub items: usize,
    pub free: Option<u64>,
    pub program_found: bool,
    /// Seconds since 1970 when this read finished.
    pub epoch: u64,
}

/// Reads the library at `root`. The messages are written to be shown to a person as they are.
pub fn read_library(root: &Path, manifest_path: &Path, shelves: Option<&Shelves>, titles: &Titles) -> Result<Reading, String> {
    if let Err(e) = std::fs::read_dir(root) {
        return Err(format!("could not read the library folder {}: {e}. Is the drive plugged in and unlocked?", root.display()));
    }
    let text = match read_manifest(manifest_path) {
        Ok(Some(text)) => text,
        Ok(None) => return Err(format!("there is no manifest at {}", manifest_path.display())),
        Err(e) => return Err(format!("could not read the manifest {}: {e}", manifest_path.display())),
    };
    let manifest = manifest::parse(&text).map_err(|problems| {
        let lines: Vec<String> = problems.iter().take(5).map(|p| format!("line {}: {}", p.line, p.why)).collect();
        format!("the manifest {} has problems and was not used ({})", manifest_path.display(), lines.join("; "))
    })?;
    let walked = walk(root).map_err(|e| format!("could not list the library folder {}: {e}", root.display()))?;
    let own: Vec<String> = own_paths(root, manifest_path).iter().map(|p| rel::key(p)).collect();
    let unreadable_paths: Vec<String> = walked.unreadable.iter().map(|(path, _)| path.clone()).collect();
    let partials: Vec<(String, u64)> = walked.files.iter().filter(|(p, _)| p.to_lowercase().ends_with(rel::PART)).cloned().collect();
    let on_disk: Vec<(String, u64)> = walked.files.into_iter().filter(|(p, _)| !rel::is_own_artifact(p) && !own.contains(&rel::key(p))).collect();
    let mut view = view::build(&manifest, &on_disk, &unreadable_paths, shelves);
    view.apply_titles(titles);
    Ok(Reading {
        view,
        unreadable: walked.unreadable,
        partials,
        items: manifest.entries.len(),
        free: free_space(root).ok(),
        program_found: find_kiwix_serve(root).is_some(),
        epoch: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    })
}
