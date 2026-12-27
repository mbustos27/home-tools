//! Turns an article's HTML into blocks a native window can draw, and works out where a link goes. No GUI here, so all of it is tested. The reader shows text, headings, lists, quotes,
//! preformatted text and simple tables; it does not run scripts, load styles or fetch anything, and a link to a web address is shown but never opened.
use scraper::{Html, Node};

/// How a run of text is drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    /// Superscript, subscript: drawn smaller.
    pub small: bool,
    /// Where the text links to, as written in the page (resolve it with `resolve_link`).
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    Text(String, Style),
    Break,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(u8, Vec<Run>),
    Paragraph(Vec<Run>),
    /// One list item; `marker` is "•" or "3."; `depth` is how many lists deep it sits (0 is the outermost).
    Item {
        depth: usize,
        marker: String,
        runs: Vec<Run>,
    },
    Quote(Vec<Run>),
    Pre(String),
    /// Rows of cells; a cell is inline runs, so a link in a table stays a link.
    Table(Vec<Vec<Vec<Run>>>),
    Rule,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub title: Option<String>,
    pub blocks: Vec<Block>,
    /// The page is a small web app: it has scripts and hardly any text of its own, so what the reader shows is a shell. The reader runs no scripts.
    pub needs_script: bool,
}

/// Elements that are never drawn (and whose contents are skipped).
const SKIPPED: [&str; 10] = ["head", "script", "style", "noscript", "template", "svg", "canvas", "iframe", "object", "audio"];
/// Block containers: their contents start on a new line.
const BLOCKS: [&str; 17] = [
    "p",
    "div",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "aside",
    "figure",
    "figcaption",
    "details",
    "summary",
    "address",
    "dl",
    "dt",
    "dd",
    "center",
];
/// Class words that mark page furniture of the wikis (navigation boxes, edit links, print-hidden parts): not content.
const FURNITURE: [&str; 6] = ["navbox", "mw-editsection", "noprint", "vertical-navbox", "sistersitebox", "bday"];
/// Deeper than this is not drawn (a hostile or broken page must not overflow the stack).
const MAX_DEPTH: usize = 256;

struct List {
    ordered: bool,
    next: usize,
}

struct Ctx {
    runs: Vec<Run>,
    blocks: Vec<Block>,
    lists: Vec<List>,
    /// The marker of the list item being built, so a nested list closes the item's own text first.
    item: Option<(usize, String)>,
    quote: bool,
    title: Option<String>,
    depth: usize,
}

/// Collapses whitespace the way a browser does: runs of space, tab and newline become one space.
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
        } else {
            if space {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

fn push_text(ctx: &mut Ctx, text: &str, style: &Style) {
    let collapsed = collapse(text);
    if collapsed.is_empty() {
        return;
    }
    // a space right after a space (or at the start of the line) adds nothing
    let at_start = matches!(ctx.runs.last(), None | Some(Run::Break));
    let after_space = matches!(ctx.runs.last(), Some(Run::Text(t, _)) if t.ends_with(' '));
    let collapsed = if (at_start || after_space) && collapsed.starts_with(' ') { collapsed[1..].to_string() } else { collapsed };
    if collapsed.is_empty() {
        return;
    }
    if let Some(Run::Text(last, last_style)) = ctx.runs.last_mut()
        && last_style == style
    {
        last.push_str(&collapsed);
        return;
    }
    ctx.runs.push(Run::Text(collapsed, style.clone()));
}

/// Ends the line being built: the runs become a paragraph, a list item, or a quote, whichever is open. Blank lines are dropped.
fn flush(ctx: &mut Ctx) {
    let mut runs = std::mem::take(&mut ctx.runs);
    while matches!(runs.last(), Some(Run::Break)) {
        runs.pop();
    }
    if let Some(Run::Text(t, _)) = runs.last_mut() {
        *t = t.trim_end().to_string();
    }
    if let Some(Run::Text(t, _)) = runs.first_mut() {
        *t = t.trim_start().to_string();
    }
    runs.retain(|r| !matches!(r, Run::Text(t, _) if t.is_empty()));
    if runs.is_empty() {
        return;
    }
    if let Some((depth, marker)) = ctx.item.take() {
        ctx.blocks.push(Block::Item { depth, marker, runs });
    } else if ctx.quote {
        ctx.blocks.push(Block::Quote(runs));
    } else {
        ctx.blocks.push(Block::Paragraph(runs));
    }
}

fn classes(el: &scraper::node::Element) -> String {
    el.attr("class").unwrap_or("").to_lowercase()
}

fn hidden(el: &scraper::node::Element) -> bool {
    el.attr("hidden").is_some() || el.attr("style").is_some_and(|s| s.replace(' ', "").to_lowercase().contains("display:none"))
}

/// The inline runs of a table cell. Items of a list, line breaks and paragraphs inside the cell are separated with "; ", hidden parts and page furniture are left out, and links stay links.
fn cell_runs(node: ego_tree::NodeRef<Node>, depth: usize) -> Vec<Run> {
    let mut inner = Ctx { runs: Vec::new(), blocks: Vec::new(), lists: Vec::new(), item: None, quote: false, title: None, depth: depth + 1 };
    for child in node.children() {
        walk(child, &Style::default(), &mut inner);
    }
    flush(&mut inner);
    let separator = || Run::Text("; ".to_string(), Style::default());
    let mut out: Vec<Run> = Vec::new();
    let add = |parts: Vec<Run>, out: &mut Vec<Run>| {
        if parts.is_empty() {
            return;
        }
        if !out.is_empty() {
            out.push(separator());
        }
        for run in parts {
            out.push(if matches!(run, Run::Break) { separator() } else { run });
        }
    };
    for block in inner.blocks {
        match block {
            Block::Paragraph(r) | Block::Quote(r) | Block::Heading(_, r) | Block::Item { runs: r, .. } => add(r, &mut out),
            Block::Pre(t) => add(vec![Run::Text(collapse(&t).trim().to_string(), Style { code: true, ..Style::default() })], &mut out),
            Block::Table(rows) => {
                for row in rows {
                    for cell in row {
                        add(cell, &mut out);
                    }
                }
            }
            Block::Rule => {}
        }
    }
    out
}

fn raw_text_of(node: ego_tree::NodeRef<Node>) -> String {
    let mut out = String::new();
    for d in node.descendants() {
        if let Node::Text(t) = d.value() {
            out.push_str(t);
        }
    }
    out.trim_matches('\n').to_string()
}

fn walk(node: ego_tree::NodeRef<Node>, style: &Style, ctx: &mut Ctx) {
    match node.value() {
        Node::Text(t) => push_text(ctx, t, style),
        Node::Element(el) => {
            let name = el.name();
            if name == "title" {
                let t = collapse(&raw_text_of(node)).trim().to_string();
                if ctx.title.is_none() && !t.is_empty() {
                    ctx.title = Some(t);
                }
                return;
            }
            if name == "head" {
                // nothing in the head is drawn, but the page's title is read from it
                if ctx.title.is_none()
                    && let Some(t) = node.descendants().find(|d| matches!(d.value(), Node::Element(e) if e.name() == "title"))
                {
                    let text = collapse(&raw_text_of(t)).trim().to_string();
                    if !text.is_empty() {
                        ctx.title = Some(text);
                    }
                }
                return;
            }
            if SKIPPED.contains(&name) || hidden(el) || ctx.depth >= MAX_DEPTH {
                return;
            }
            let class = classes(el);
            if FURNITURE.iter().any(|w| class.split_whitespace().any(|c| c == *w || c.starts_with(w))) {
                return;
            }
            let children = |ctx: &mut Ctx, style: &Style| {
                ctx.depth += 1;
                for child in node.children() {
                    walk(child, style, ctx);
                }
                ctx.depth -= 1;
            };
            match name {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    flush(ctx);
                    let level = name.as_bytes()[1] - b'0';
                    let mut inner =
                        Ctx { runs: Vec::new(), blocks: Vec::new(), lists: Vec::new(), item: None, quote: false, title: None, depth: ctx.depth + 1 };
                    for child in node.children() {
                        walk(child, style, &mut inner);
                    }
                    let mut runs = inner.runs;
                    if let Some(Run::Text(t, _)) = runs.last_mut() {
                        *t = t.trim_end().to_string();
                    }
                    if let Some(Run::Text(t, _)) = runs.first_mut() {
                        *t = t.trim_start().to_string();
                    }
                    runs.retain(|r| !matches!(r, Run::Text(t, _) if t.is_empty()));
                    if !runs.is_empty() {
                        ctx.blocks.push(Block::Heading(level, runs));
                    }
                }
                "ul" | "ol" => {
                    flush(ctx);
                    ctx.lists.push(List { ordered: name == "ol", next: 1 });
                    children(ctx, style);
                    flush(ctx);
                    ctx.lists.pop();
                }
                "li" => {
                    flush(ctx);
                    let depth = ctx.lists.len().saturating_sub(1);
                    let marker = match ctx.lists.last_mut() {
                        Some(l) if l.ordered => {
                            let m = format!("{}.", l.next);
                            l.next += 1;
                            m
                        }
                        _ => "\u{2022}".to_string(),
                    };
                    ctx.item = Some((depth, marker));
                    children(ctx, style);
                    flush(ctx);
                    ctx.item = None;
                }
                "blockquote" => {
                    flush(ctx);
                    let was = ctx.quote;
                    ctx.quote = true;
                    children(ctx, style);
                    flush(ctx);
                    ctx.quote = was;
                }
                "pre" => {
                    flush(ctx);
                    let text = raw_text_of(node);
                    if !text.trim().is_empty() {
                        ctx.blocks.push(Block::Pre(text));
                    }
                }
                "hr" => {
                    flush(ctx);
                    ctx.blocks.push(Block::Rule);
                }
                "br" => {
                    if !matches!(ctx.runs.last(), None | Some(Run::Break)) {
                        ctx.runs.push(Run::Break);
                    }
                }
                "table" => {
                    flush(ctx);
                    let mut rows: Vec<Vec<Vec<Run>>> = Vec::new();
                    for d in node.descendants() {
                        if let Node::Element(e) = d.value()
                            && e.name() == "tr"
                        {
                            // a row of a nested table is read with its own table
                            let owner = d.ancestors().find(|a| matches!(a.value(), Node::Element(t) if t.name() == "table"));
                            if owner.map(|o| o.id()) != Some(node.id()) {
                                continue;
                            }
                            let cells: Vec<Vec<Run>> = d
                                .children()
                                .filter(|c| matches!(c.value(), Node::Element(ce) if ce.name() == "td" || ce.name() == "th"))
                                .map(|c| cell_runs(c, ctx.depth))
                                .filter(|r| !r.is_empty())
                                .collect();
                            if !cells.is_empty() {
                                rows.push(cells);
                            }
                        }
                    }
                    if !rows.is_empty() {
                        ctx.blocks.push(Block::Table(rows));
                    }
                }
                "a" => {
                    let mut s = style.clone();
                    // a link that only points inside the page, or nowhere, is plain text
                    s.link = el.attr("href").map(str::trim).filter(|h| !h.is_empty() && !h.starts_with('#')).map(str::to_string);
                    children(ctx, &s);
                }
                "b" | "strong" => {
                    let mut s = style.clone();
                    s.bold = true;
                    children(ctx, &s);
                }
                "i" | "em" | "cite" | "dfn" | "var" => {
                    let mut s = style.clone();
                    s.italic = true;
                    children(ctx, &s);
                }
                "code" | "kbd" | "samp" | "tt" => {
                    let mut s = style.clone();
                    s.code = true;
                    children(ctx, &s);
                }
                "sup" | "sub" | "small" => {
                    let mut s = style.clone();
                    s.small = true;
                    children(ctx, &s);
                }
                "img" => {
                    // nothing is drawn for a picture, except a formula: Wikipedia's math is an image whose alt text is the TeX, and leaving it out leaves a hole in the sentence
                    let alt = el.attr("alt").unwrap_or("").trim();
                    if !alt.is_empty() && (class.contains("math") || alt.starts_with("{\\displaystyle")) {
                        let tex = alt.strip_prefix("{\\displaystyle").map(|t| t.trim().strip_suffix('}').unwrap_or(t).trim()).unwrap_or(alt);
                        if !tex.is_empty() {
                            let mut s = style.clone();
                            s.code = true;
                            push_text(ctx, &format!(" {tex} "), &s);
                        }
                    }
                }
                n if BLOCKS.contains(&n) => {
                    flush(ctx);
                    children(ctx, style);
                    flush(ctx);
                }
                _ => children(ctx, style),
            }
        }
        _ => {}
    }
}

/// More open elements than this at once is not a page: the parser's time grows with the square of the depth.
pub const MAX_NESTING: usize = 5_000;

/// Elements that are not left open: void ones, and ones a browser closes by itself when the next one starts.
const FLAT: [&str; 36] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr", "p", "li", "dt", "dd", "tr", "td", "th",
    "thead", "tbody", "tfoot", "option", "optgroup", "colgroup", "caption", "head", "body", "html", "rt", "rp", "script", "style", "title",
];

/// True when `html` opens more than `MAX_NESTING` elements without closing them. A cheap scan of the tags,
/// run before the real parse, which cannot be stopped once it has started.
pub fn nested_too_deep(html: &str) -> bool {
    let b = html.as_bytes();
    let (mut i, mut depth) = (0usize, 0usize);
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if b[i + 1..].starts_with(b"!--") {
            i = html[i + 4..].find("-->").map_or(b.len(), |end| i + 4 + end + 3);
            continue;
        }
        let closing = b.get(i + 1) == Some(&b'/');
        let from = i + 1 + usize::from(closing);
        let mut to = from;
        while to < b.len() && b[to].is_ascii_alphanumeric() {
            to += 1;
        }
        i = to.max(i + 1);
        let name = &html[from..to];
        if name.is_empty() || FLAT.iter().any(|f| f.eq_ignore_ascii_case(name)) {
            continue;
        }
        if closing {
            depth = depth.saturating_sub(1);
        } else {
            depth += 1;
            if depth > MAX_NESTING {
                return true;
            }
        }
    }
    false
}

/// Reads an HTML document (or fragment) into blocks.
pub fn parse(html: &str) -> Page {
    let doc = Html::parse_document(html);
    let mut ctx = Ctx { runs: Vec::new(), blocks: Vec::new(), lists: Vec::new(), item: None, quote: false, title: None, depth: 0 };
    for child in doc.tree.root().children() {
        walk(child, &Style::default(), &mut ctx);
    }
    flush(&mut ctx);
    let scripts = doc.tree.nodes().filter(|n| matches!(n.value(), Node::Element(e) if e.name() == "script")).count();
    let chars: usize = ctx.blocks.iter().map(block_chars).sum();
    Page { title: ctx.title, blocks: ctx.blocks, needs_script: scripts > 0 && chars < SHELL_TEXT_CHARS }
}

/// A page with scripts and less visible text than this is taken for a web app's shell.
const SHELL_TEXT_CHARS: usize = 300;

fn runs_chars(runs: &[Run]) -> usize {
    runs.iter().map(|r| if let Run::Text(t, _) = r { t.chars().count() } else { 0 }).sum()
}

fn block_chars(block: &Block) -> usize {
    match block {
        Block::Heading(_, r) | Block::Paragraph(r) | Block::Quote(r) | Block::Item { runs: r, .. } => runs_chars(r),
        Block::Pre(t) => t.chars().count(),
        Block::Table(rows) => rows.iter().flatten().map(|c| runs_chars(c)).sum(),
        Block::Rule => 0,
    }
}

/// Where a link in an article goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// Another entry of the same file, by its path.
    Entry(String),
    /// A web address (or mail, and so on): shown, never opened by the reader.
    External(String),
}

fn has_scheme(href: &str) -> bool {
    let mut chars = href.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
            return false;
        }
    }
    false
}

/// Decodes `%41`-style escapes (and leaves anything malformed as it is).
pub fn percent_decode(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = ((b[i + 1] as char).to_digit(16), (b[i + 2] as char).to_digit(16))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolves `href`, as written in the page at `current` (an entry path such as "A/Albert_Einstein" or "Albert_Einstein"), to a link. Returns `None` for an empty target. `..` never climbs above the
/// root of the file, and a query or fragment is dropped.
pub fn resolve_link(current: &str, href: &str) -> Option<Link> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    if href.starts_with("//") || has_scheme(href) {
        return Some(Link::External(href.to_string()));
    }
    let target = href.split(['#', '?']).next().unwrap_or("");
    if target.is_empty() {
        return None;
    }
    let decoded = percent_decode(target);
    let mut parts: Vec<&str> = Vec::new();
    if !decoded.starts_with('/') {
        let dir = current.rsplit_once('/').map_or("", |(d, _)| d);
        parts.extend(dir.split('/').filter(|p| !p.is_empty()));
    }
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    if parts.is_empty() { None } else { Some(Link::Entry(parts.join("/"))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_page_that_stays_open_past_the_limit_counts_as_nested_too_deep() {
        let limit = MAX_NESTING;
        // never closed: every pair leaves its list open
        assert!(nested_too_deep(&"<ul><li>".repeat(limit + 1)));
        assert!(!nested_too_deep(&"<ul><li>".repeat(limit)));
        assert!(nested_too_deep(&"<DIV>".repeat(limit + 1)), "names in any case, one past the limit");
        assert!(!nested_too_deep(&"<div>".repeat(limit)), "at the limit is fine");
        assert!(nested_too_deep(&"<div/>".repeat(limit + 1)), "a slash does not close a div");
        // what real pages do a lot of: closing, void and self-closing-by-habit elements, comments and plain text
        assert!(!nested_too_deep(&"<div><span>x</span></div>".repeat(100_000)));
        assert!(!nested_too_deep(&"<br><img src=a><hr>".repeat(100_000)));
        assert!(!nested_too_deep(&"<LI>one<P>para<BR><TD>cell".repeat(100_000)), "names a browser closes itself, in capitals");
        assert!(!nested_too_deep(&"<li>one<li>two<p>para<td>cell<tr>".repeat(100_000)), "elements a browser closes itself are not open");
        assert!(!nested_too_deep(&"<!-- <div><div><div> -->".repeat(100_000)), "tags in a comment are not tags");
        assert!(!nested_too_deep("a < b and c <3 d <"), "a bare < is text");
        assert!(!nested_too_deep("<!-- never ended <div><div>"));
        assert!(!nested_too_deep(""));
        // closing tags without openers do not go below zero and then hide a later nest
        let mut s = "</div>".repeat(10_000);
        s.push_str(&"<div>".repeat(limit + 1));
        assert!(nested_too_deep(&s));
        // multibyte text around tags is fine
        assert!(!nested_too_deep("\u{e9}<b>\u{4e2d}</b>\u{1f600}<"));
    }

    fn text(runs: &[Run]) -> String {
        runs.iter()
            .map(|r| match r {
                Run::Text(t, _) => t.clone(),
                Run::Break => "\n".to_string(),
            })
            .collect()
    }

    /// The text of each cell of each row.
    fn cell_strings(rows: &[Vec<Vec<Run>>]) -> Vec<Vec<String>> {
        rows.iter().map(|r| r.iter().map(|c| text(c)).collect()).collect()
    }

    fn paragraphs(page: &Page) -> Vec<String> {
        page.blocks.iter().filter_map(|b| if let Block::Paragraph(r) = b { Some(text(r)) } else { None }).collect()
    }

    #[test]
    fn paragraphs_headings_and_the_title_are_read_in_order() {
        let page = parse(
            "<html><head><title>Albert Einstein</title><style>p{color:red}</style></head><body><h1>Albert  Einstein</h1><p>He was a\n physicist.</p><h2>Early life</h2><p>Born in Ulm.</p></body></html>",
        );
        assert_eq!(page.title.as_deref(), Some("Albert Einstein"));
        assert_eq!(page.blocks.len(), 4);
        assert!(matches!(&page.blocks[0], Block::Heading(1, r) if text(r) == "Albert Einstein"));
        assert!(matches!(&page.blocks[1], Block::Paragraph(r) if text(r) == "He was a physicist."));
        assert!(matches!(&page.blocks[2], Block::Heading(2, r) if text(r) == "Early life"));
    }

    #[test]
    fn whitespace_collapses_and_blank_blocks_are_dropped() {
        let page = parse("<body><p>   </p><p>a   \n\t b</p><div> <p> c </p> </div></body>");
        assert_eq!(paragraphs(&page), vec!["a b", "c"]);
    }

    #[test]
    fn scripts_styles_hidden_parts_and_wiki_furniture_are_not_drawn() {
        let page = parse(
            "<body><p>keep</p><script>alert(1)</script><style>x{}</style><p hidden>no</p><p style=\"display: none\">no</p><table class=\"navbox\"><tr><td>nav</td></tr></table><span class=\"mw-editsection\">[edit]</span><div class=\"noprint\">print</div><p>also keep</p></body>",
        );
        let all: String = page.blocks.iter().map(|b| format!("{b:?}")).collect();
        assert_eq!(paragraphs(&page), vec!["keep", "also keep"]);
        assert!(!all.contains("alert") && !all.contains("nav") && !all.contains("edit") && !all.contains("print"), "{all}");
    }

    #[test]
    fn styles_and_links_are_kept_on_the_runs_they_cover() {
        let page = parse("<p>a <b>bold</b> and <i>it</i> <a href=\"Other\">link <b>both</b></a> <code>c</code><sup>1</sup></p>");
        let Block::Paragraph(runs) = &page.blocks[0] else { panic!("{page:?}") };
        let find = |t: &str| {
            runs.iter()
                .find_map(|r| if let Run::Text(x, s) = r { (x.trim() == t).then(|| s.clone()) } else { None })
                .unwrap_or_else(|| panic!("no run {t:?} in {runs:?}"))
        };
        assert!(find("bold").bold && !find("bold").italic);
        assert!(find("it").italic);
        assert_eq!(find("link").link.as_deref(), Some("Other"));
        let both = find("both");
        assert!(both.bold && both.link.as_deref() == Some("Other"));
        assert!(find("c").code);
        assert!(find("1").small);
    }

    #[test]
    fn a_link_that_points_inside_the_page_or_nowhere_is_plain_text() {
        let page = parse("<p><a href=\"#top\">up</a> <a>none</a> <a href=\"\">empty</a></p>");
        let Block::Paragraph(runs) = &page.blocks[0] else { panic!() };
        assert!(runs.iter().all(|r| matches!(r, Run::Text(_, s) if s.link.is_none())), "{runs:?}");
    }

    #[test]
    fn lists_are_flattened_with_markers_and_depth_and_numbering_restarts() {
        let page = parse("<ul><li>one<ul><li>inner a</li><li>inner b</li></ul></li><li>two</li></ul><ol><li>x</li><li>y</li></ol><ol><li>again</li></ol>");
        let items: Vec<(usize, String, String)> = page
            .blocks
            .iter()
            .filter_map(|b| if let Block::Item { depth, marker, runs } = b { Some((*depth, marker.clone(), text(runs))) } else { None })
            .collect();
        assert_eq!(
            items,
            vec![
                (0, "\u{2022}".to_string(), "one".to_string()),
                (1, "\u{2022}".to_string(), "inner a".to_string()),
                (1, "\u{2022}".to_string(), "inner b".to_string()),
                (0, "\u{2022}".to_string(), "two".to_string()),
                (0, "1.".to_string(), "x".to_string()),
                (0, "2.".to_string(), "y".to_string()),
                (0, "1.".to_string(), "again".to_string()),
            ]
        );
    }

    #[test]
    fn quotes_pre_rules_and_line_breaks() {
        let page = parse("<blockquote>quoted <b>text</b></blockquote><pre>line 1\n  line 2</pre><hr><p>a<br>b<br><br>c</p>");
        assert!(matches!(&page.blocks[0], Block::Quote(r) if text(r) == "quoted text"));
        assert!(matches!(&page.blocks[1], Block::Pre(t) if t == "line 1\n  line 2"));
        assert!(matches!(&page.blocks[2], Block::Rule));
        assert_eq!(paragraphs(&page), vec!["a\nb\nc"], "a run of line breaks is one");
    }

    #[test]
    fn tables_become_rows_of_cell_texts_and_a_nested_table_is_its_own() {
        let page = parse(
            "<table><tr><th>Born</th><td>14 March <b>1879</b></td></tr><tr><td>Died</td><td>1955</td></tr><tr><td></td></tr><tr><td><table><tr><td>inner</td></tr></table></td><td>x</td></tr></table>",
        );
        let tables: Vec<Vec<Vec<String>>> = page.blocks.iter().filter_map(|b| if let Block::Table(r) = b { Some(cell_strings(r)) } else { None }).collect();
        assert_eq!(tables[0][0], vec!["Born", "14 March 1879"]);
        assert_eq!(tables[0][1], vec!["Died", "1955"]);
        assert!(tables[0].iter().all(|r| !r.is_empty()), "an empty row is dropped");
        // the nested table's row is read once, inside the cell that holds it, and its text is not read a second time as a table of its own
        assert_eq!(tables[0][2], vec!["inner", "x"]);
        assert_eq!(tables[0].len(), 3);
        assert_eq!(tables.len(), 1);
    }

    #[test]
    fn broken_html_still_reads_and_images_are_left_out() {
        let page = parse("<p>one<p>two <img src=\"a.png\" alt=\"pic\"> three <b>unclosed");
        assert_eq!(paragraphs(&page), vec!["one", "two three unclosed"]);
        assert!(parse("").blocks.is_empty());
        assert!(parse("   ").blocks.is_empty());
        assert_eq!(paragraphs(&parse("plain text, no tags")), vec!["plain text, no tags"]);
    }

    #[test]
    fn table_cells_separate_their_items_and_leave_out_hidden_dates() {
        let page = parse(
            "<table><tr><th>Known for</th><td><ul><li>Relativity</li><li>Photoelectric effect</li></ul></td></tr><tr><th>Born</th><td><span class=\"bday\">1879-03-14</span>14 March 1879<br>Ulm</td></tr><tr><th>Notes</th><td><p>one</p><div>two</div><dl><dd>three</dd></dl></td></tr></table>",
        );
        let Block::Table(rows) = &page.blocks[0] else { panic!("{page:?}") };
        let cells = cell_strings(rows);
        assert_eq!(cells[0], vec!["Known for", "Relativity; Photoelectric effect"]);
        assert_eq!(cells[1], vec!["Born", "14 March 1879; Ulm"]);
        assert_eq!(cells[2], vec!["Notes", "one; two; three"]);
    }

    #[test]
    fn a_link_inside_a_table_stays_a_link() {
        let page = parse("<table><tr><td><a href=\"Physics\">Physics</a> and <b><a href=\"https://example.org\">web</a></b></td></tr></table>");
        let Block::Table(rows) = &page.blocks[0] else { panic!("{page:?}") };
        let links: Vec<Option<String>> = rows[0][0].iter().filter_map(|r| if let Run::Text(_, s) = r { Some(s.link.clone()) } else { None }).collect();
        assert_eq!(links, vec![Some("Physics".to_string()), None, Some("https://example.org".to_string())]);
    }

    #[test]
    fn a_formula_image_is_read_as_its_tex_and_other_pictures_are_left_out() {
        let page = parse(
            "<p>His most famous equation is <span class=\"mwe-math-element\"><span class=\"mwe-math-mathml-inline\" style=\"display: none;\"><math><mi>E</mi></math></span><img src=\"m.svg\" class=\"mwe-math-fallback-image-inline\" alt=\"{\\displaystyle E=mc^{2}}\"></span>, in which <img src=\"photo.jpg\" alt=\"a photo\"> E is for energy.</p>",
        );
        let all = paragraphs(&page).join("");
        assert!(all.contains("E=mc^{2}") && !all.contains("displaystyle"), "{all}");
        assert!(!all.contains("a photo"), "an ordinary picture's alt text is not read: {all}");
        assert!(all.contains("equation is") && all.contains("in which"), "{all}");
        let Block::Paragraph(runs) = &page.blocks[0] else { panic!() };
        assert!(
            runs.iter().any(|r| matches!(r, Run::Text(t, s) if t.trim() == "E=mc^{2}" && s.code)),
            "the formula is drawn as code, exactly as its TeX without the wrapper: {runs:?}"
        );
    }

    #[test]
    fn a_formula_is_recognised_by_its_class_alone_and_by_its_tex_alone() {
        let by_class = parse("<p>area <img class=\"mwe-math-fallback-image-inline\" alt=\"a^2+b^2\"> done</p>");
        assert!(paragraphs(&by_class).join("").contains("a^2+b^2"), "{by_class:?}");
        let by_alt = parse("<p>area <img class=\"other\" alt=\"{\\displaystyle x^{2}}\"> done</p>");
        assert!(paragraphs(&by_alt).join("").contains("x^{2}"), "{by_alt:?}");
        let neither = parse("<p>area <img class=\"photo\" alt=\"a mountain\"> done</p>");
        assert!(!paragraphs(&neither).join("").contains("mountain"));
    }

    #[test]
    fn a_script_shell_is_told_apart_from_an_article_with_scripts() {
        let shell = parse(
            "<html><head><script src=\"app.js\"></script></head><body><div id=\"app\">Search<br>Loading...<br>No result for this search request.</div><script>boot()</script></body></html>",
        );
        assert!(shell.needs_script, "{shell:?}");
        let article = format!("<html><body><script>track()</script><p>{}</p></body></html>", "a real sentence of text. ".repeat(30));
        assert!(!parse(&article).needs_script, "an article with a script in it is still an article");
        assert!(!parse("<p>short, but no script at all</p>").needs_script);
        assert!(!parse("").needs_script);
    }

    #[test]
    fn page_furniture_is_matched_by_class_prefix_and_the_first_title_wins() {
        let page = parse(
            "<html><head><title>First</title><title>Second</title></head><body><div class=\"navbox-subgroup\">nav</div><div class=\"mw-editsection-bracket\">edit</div><p>kept</p></body></html>",
        );
        assert_eq!(page.title.as_deref(), Some("First"));
        assert_eq!(paragraphs(&page), vec!["kept"]);
    }

    #[test]
    fn superscripts_and_subscripts_are_drawn_small() {
        let page = parse("<p>Water (H<sub>2</sub>O) and x<sup>2</sup></p>");
        let Block::Paragraph(runs) = &page.blocks[0] else { panic!() };
        let small: Vec<String> = runs.iter().filter_map(|r| if let Run::Text(t, s) = r { s.small.then(|| t.clone()) } else { None }).collect();
        assert_eq!(small, vec!["2", "2"]);
    }

    #[test]
    fn an_absurdly_deep_document_is_cut_off_instead_of_overflowing_the_stack() {
        let html = format!("{}x{}", "<div>".repeat(3_000), "</div>".repeat(3_000));
        let page = parse(&html);
        assert!(page.blocks.len() <= 1);
        let cell = format!("<table><tr><td>{}deep{}</td></tr></table>", "<div>".repeat(2_000), "</div>".repeat(2_000));
        let _ = parse(&cell);
    }

    #[test]
    fn a_very_deep_document_does_not_overflow_the_stack() {
        let html = format!("{}x{}", "<div>".repeat(240), "</div>".repeat(240));
        let page = parse(&html);
        assert_eq!(paragraphs(&page), vec!["x"]);
    }

    #[test]
    fn relative_links_resolve_against_the_page_and_never_climb_above_the_root() {
        let entry = |p: &str| Some(Link::Entry(p.to_string()));
        assert_eq!(resolve_link("Albert_Einstein", "Physics"), entry("Physics"));
        assert_eq!(resolve_link("Albert_Einstein", "./Physics"), entry("Physics"));
        assert_eq!(resolve_link("A/Albert_Einstein", "Physics"), entry("A/Physics"));
        assert_eq!(resolve_link("A/Albert_Einstein", "../I/pic.png"), entry("I/pic.png"));
        assert_eq!(resolve_link("A/b", "../../../x"), entry("x"), "too many .. stop at the root");
        assert_eq!(resolve_link("A/b", "/C/Root"), entry("C/Root"));
        assert_eq!(resolve_link("a", "Caf%C3%A9_au_lait#history"), entry("Café_au_lait"));
        assert_eq!(resolve_link("a", "Physics?x=1"), entry("Physics"));
        assert_eq!(resolve_link("a", "bad%zzescape"), entry("bad%zzescape"));
    }

    #[test]
    fn web_addresses_are_external_and_empty_targets_go_nowhere() {
        for href in ["https://example.org/x", "http://a", "mailto:a@b.c", "//cdn.example/x", "ftp://x", "javascript:alert(1)", "data:text/html,x"] {
            assert!(matches!(resolve_link("a", href), Some(Link::External(_))), "{href}");
        }
        for href in ["", "   ", "#top", "?x=1", "#"] {
            assert_eq!(resolve_link("a", href), None, "{href:?}");
        }
        assert_eq!(
            resolve_link("a", "C:/windows"),
            Some(Link::External("C:/windows".to_string())),
            "a drive letter reads as a scheme: refused as external, never opened as a path"
        );
        assert_eq!(
            resolve_link("a", "file name with spaces"),
            Some(Link::Entry("file name with spaces".to_string())),
            "a colon-free name with spaces is an entry"
        );
    }

    #[test]
    fn percent_decoding_handles_utf8_and_leaves_malformed_alone() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("%E6%97%A5"), "\u{65e5}");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%4"), "%4");
        assert_eq!(percent_decode("%"), "%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
