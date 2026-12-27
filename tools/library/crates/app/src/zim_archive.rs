//! The ZIM reader behind `reader::Archive`: a ZIM file opened for reading, read page by page. Nothing here writes, and nothing leaves the file.
use crate::documents::{self, Document};
use crate::reader::{Archive, Hit, Raw};
use library_zim::Zim;
use std::path::Path;
use std::sync::Arc;

struct ZimArchive {
    zim: Zim,
    name: String,
    documents: Vec<Document>,
}

fn text(e: library_zim::ZimError) -> String {
    e.to_string()
}

impl Archive for ZimArchive {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn read(&self, path: &str) -> Result<Option<Raw>, String> {
        let mut found = self.zim.content_by_path(path).map_err(text)?;
        if found.is_none() {
            // a link that names its namespace ("C/Albert_Einstein", "A/Albert_Einstein") is looked up there
            if let Some((ns, rest)) = path.split_once('/')
                && ns.chars().count() == 1
                && let Some(c) = ns.chars().next()
            {
                found = self.zim.entry_by_path(c, rest).map_err(text)?;
            }
        }
        let Some(entry) = found else { return Ok(None) };
        let target = self.zim.resolve(&entry).map_err(text)?;
        let bytes = self.zim.read(&target).map_err(text)?;
        Ok(Some(Raw { path: target.path.clone(), mime: target.mime.clone().unwrap_or_default(), bytes }))
    }

    fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>, String> {
        if !self.documents.is_empty() {
            return Ok(documents::search(&self.documents, query, limit));
        }
        let hits = self.zim.search_titles(query, limit).map_err(text)?;
        Ok(hits.into_iter().map(|h| Hit { path: h.page().path.clone(), title: h.entry.title.clone() }).collect())
    }

    fn documents(&self) -> &[Document] {
        &self.documents
    }
}

/// The PDF list of a zimgit library; empty for every other archive.
fn listed(zim: &Zim) -> Vec<Document> {
    let Ok(Some(entry)) = zim.content_by_path(documents::LIST_FILE) else { return vec![] };
    let Ok(bytes) = zim.read(&entry) else { return vec![] };
    if bytes.len() > crate::reader::MAX_TEXT_BYTES {
        return vec![];
    }
    let mut docs = documents::parse(&String::from_utf8_lossy(&bytes));
    docs.retain(|d| documents::is_pdf(&d.path) && matches!(zim.content_by_path(&d.path), Ok(Some(_))));
    docs
}

/// Opens a ZIM file for reading. Returns the archive and the path of its first page, when it has one.
pub fn open(path: &Path) -> Result<(Arc<dyn Archive>, Option<String>), String> {
    let zim = Zim::open(path).map_err(text)?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = zim.metadata("Title").ok().flatten().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or(stem);
    let main = zim.main_page().ok().flatten().map(|e| e.path);
    let documents = listed(&zim);
    Ok((Arc::new(ZimArchive { zim, name, documents }), main))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{self, Content};

    #[test]
    fn a_file_that_is_not_a_zim_is_an_error_that_says_so_and_never_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not.zim");
        std::fs::write(&path, b"this is not a zim file at all, just text").unwrap();
        assert!(open(&path).is_err());
        assert!(open(&dir.path().join("missing.zim")).is_err());
        std::fs::write(&path, b"").unwrap();
        assert!(open(&path).is_err());
    }

    /// Every PDF a zimgit library lists is there and is a PDF: `LIBRARY_ZIMGIT_TEST=<path>`, `cargo test -p library_app -- --ignored zimgit`.
    #[test]
    #[ignore = "needs a real zimgit ZIM: set LIBRARY_ZIMGIT_TEST to its path"]
    fn a_real_zimgit_library_lists_its_documents_and_each_one_is_a_pdf() {
        let Some(path) = std::env::var_os("LIBRARY_ZIMGIT_TEST") else { return };
        let (archive, main) = open(Path::new(&path)).unwrap();
        let Content::Page(page) = reader::load(archive.as_ref(), &main.unwrap()).unwrap().content else { panic!("not a page") };
        assert!(!page.needs_script);
        assert!(!archive.documents().is_empty());
        let dir = tempfile::tempdir().unwrap();
        for d in archive.documents() {
            let raw = archive.read(&d.path).unwrap().unwrap();
            documents::save_copy(dir.path(), "t", &raw.path, &raw.bytes).unwrap();
        }
        println!("{}: {} documents", archive.name(), archive.documents().len());
    }

    /// Runs against a real ZIM when `LIBRARY_ZIM_TEST` names one (read-only): `cargo test -p library_app -- --ignored`.
    #[test]
    #[ignore = "needs a real ZIM: set LIBRARY_ZIM_TEST to its path"]
    fn a_real_zim_opens_searches_and_reads_a_page() {
        let Some(path) = std::env::var_os("LIBRARY_ZIM_TEST") else { return };
        let (archive, main) = open(Path::new(&path)).unwrap();
        assert!(!archive.name().is_empty());
        let main = main.expect("a main page");
        let page = reader::load(archive.as_ref(), &main).unwrap();
        assert!(matches!(page.content, Content::Page(_)), "{:?}", page.title);
        let hits = archive.search("Albert", 10).unwrap();
        assert!(!hits.is_empty(), "a title search for Albert found nothing");
        let first = reader::load(archive.as_ref(), &hits[0].path).unwrap();
        println!("{} -> {} ({:?} blocks)", hits[0].title, first.title, if let Content::Page(p) = &first.content { p.blocks.len() } else { 0 });
        assert!(reader::load(archive.as_ref(), "no/such/entry/anywhere").is_err());
    }
}
