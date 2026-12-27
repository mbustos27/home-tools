//! Coverage search. A plan's Evidence of Coverage (the plan contract the insurer posts as a PDF) is split into pages and indexed with SQLite
//! full-text search, so "is physical therapy covered" finds the pages that say so, with page numbers to check against the PDF.
//! Plan documents are public, so this file is not encrypted.
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum CoverError {
    #[error("The coverage file could not be used: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0} could not be read as a PDF: {1}")]
    Pdf(String, String),
    #[error("{0} has no text to search. A scanned PDF needs OCR first.")]
    NoText(String),
    #[error("{0} has pages 1 to {2}; there is no page {1}.")]
    NoPage(String, i64, i64),
    #[error("No document named \"{0}\". `hs cover list` shows the names.")]
    NotFound(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    pub name: String,
    pub pages: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub doc: String,
    /// 1-based, as the PDF viewer numbers pages.
    pub page: i64,
    /// The matching passage; matched words are wrapped in `[` `]`.
    pub snippet: String,
}

pub struct CoverStore {
    conn: Connection,
}

impl CoverStore {
    pub fn open(path: &Path) -> Result<Self, CoverError> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, CoverError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, CoverError> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS doc (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, pages INTEGER NOT NULL);
             CREATE VIRTUAL TABLE IF NOT EXISTS page USING fts5(body, doc_id UNINDEXED, num UNINDEXED, tokenize='porter unicode61');",
        )?;
        Ok(CoverStore { conn })
    }

    /// Adds a document from its page texts, replacing any earlier one with the same name. Returns the number of pages with text.
    pub fn add_pages(&mut self, name: &str, pages: &[String]) -> Result<usize, CoverError> {
        if pages.iter().all(|p| p.trim().is_empty()) {
            return Err(CoverError::NoText(name.to_string()));
        }
        let tx = self.conn.transaction()?;
        if let Some(old) = tx.query_row("SELECT id FROM doc WHERE name=?1", [name], |r| r.get::<_, i64>(0)).optional()? {
            tx.execute("DELETE FROM page WHERE doc_id=?1", [old])?;
            tx.execute("DELETE FROM doc WHERE id=?1", [old])?;
        }
        tx.execute("INSERT INTO doc(name, pages) VALUES (?1, ?2)", params![name, pages.len() as i64])?;
        let id = tx.last_insert_rowid();
        let mut with_text = 0;
        for (i, body) in pages.iter().enumerate() {
            if !body.trim().is_empty() {
                tx.execute("INSERT INTO page(body, doc_id, num) VALUES (?1, ?2, ?3)", params![body, id, i as i64 + 1])?;
                with_text += 1;
            }
        }
        tx.commit()?;
        Ok(with_text)
    }

    pub fn add_pdf(&mut self, path: &Path, name: &str) -> Result<usize, CoverError> {
        let pages = extract_pages(path)?;
        self.add_pages(name, &pages)
    }

    pub fn docs(&self) -> Result<Vec<Doc>, CoverError> {
        let mut st = self.conn.prepare("SELECT name, pages FROM doc ORDER BY name")?;
        let v = st.query_map([], |r| Ok(Doc { name: r.get(0)?, pages: r.get(1)? }))?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    /// The full text of one page, 1-based. `Ok(None)` when the page exists but has no text.
    pub fn page(&self, name: &str, num: i64) -> Result<Option<String>, CoverError> {
        let (id, pages): (i64, i64) = self
            .conn
            .query_row("SELECT id, pages FROM doc WHERE name=?1", [name], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| CoverError::NotFound(name.into()))?;
        if !(1..=pages).contains(&num) {
            return Err(CoverError::NoPage(name.into(), num, pages));
        }
        Ok(self.conn.query_row("SELECT body FROM page WHERE doc_id=?1 AND num=?2", params![id, num], |r| r.get(0)).optional()?)
    }

    pub fn remove(&self, name: &str) -> Result<(), CoverError> {
        let id: i64 =
            self.conn.query_row("SELECT id FROM doc WHERE name=?1", [name], |r| r.get(0)).optional()?.ok_or_else(|| CoverError::NotFound(name.into()))?;
        self.conn.execute("DELETE FROM page WHERE doc_id=?1", [id])?;
        self.conn.execute("DELETE FROM doc WHERE id=?1", [id])?;
        Ok(())
    }

    /// Pages holding every word of the query, best match first. Words are matched by stem ("therapies" finds "therapy").
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>, CoverError> {
        let Some(q) = fts_query(query) else { return Ok(Vec::new()) };
        let mut st = self.conn.prepare(
            "SELECT doc.name, page.num, snippet(page, 0, '[', ']', '…', 24) FROM page JOIN doc ON doc.id = page.doc_id
             WHERE page MATCH ?1 ORDER BY bm25(page) LIMIT ?2",
        )?;
        let v = st
            .query_map(params![q, limit as i64], |r| Ok(Hit { doc: r.get(0)?, page: r.get(1)?, snippet: tidy(&r.get::<_, String>(2)?) }))?
            .collect::<Result<_, _>>()?;
        Ok(v)
    }
}

/// Each word becomes a quoted term, so punctuation and FTS operators in what was typed are treated as text.
fn fts_query(q: &str) -> Option<String> {
    let words: Vec<String> = q.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| format!("\"{}\"", w.to_lowercase())).collect();
    if words.is_empty() { None } else { Some(words.join(" ")) }
}

fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn extract_pages(path: &Path) -> Result<Vec<String>, CoverError> {
    let shown = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|e| CoverError::Pdf(shown.clone(), e.to_string()))?;
    // the PDF library can panic on damaged files; report that as an unreadable PDF instead of crashing
    match std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(&bytes)) {
        Ok(Ok(pages)) => Ok(pages),
        Ok(Err(e)) => Err(CoverError::Pdf(shown, e.to_string())),
        Err(_) => Err(CoverError::Pdf(shown, "the file is damaged or uses an unsupported feature".into())),
    }
}

#[cfg(test)]
mod tests;
