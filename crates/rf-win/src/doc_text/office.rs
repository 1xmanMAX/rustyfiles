//! The text of Office (docx, pptx, xlsx) and OpenDocument (odt, odp, ods) files, by page, slide
//! or sheet. Both are ZIP files of XML; only the parts with the document's own text are read.

use std::collections::HashMap;
use std::io::{Cursor, Read};

use roxmltree::Node;

use super::{NoText, Part, Place};

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

/// Cap on one XML part. roxmltree keeps the whole tree in memory, several times the size of the
/// text; a bigger part (a giant sheet) is left out rather than taking the machine's memory.
const MAX_XML: u64 = 128 << 20;

fn open(bytes: &[u8]) -> Result<Zip<'_>, NoText> {
    // a password-protected Office file is not a ZIP but a compound file holding the encrypted package
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        return Err(NoText::Encrypted);
    }
    zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| NoText::Unreadable)
}

/// A part of the ZIP as text, or None if it is missing, too big or not text.
fn entry(zip: &mut Zip, name: &str) -> Option<String> {
    let name = name.trim_start_matches('/');
    let f = zip.by_name(name).ok()?;
    if f.size() > MAX_XML {
        return None;
    }
    let mut s = String::new();
    f.take(MAX_XML).read_to_string(&mut s).ok()?;
    Some(s)
}

fn parse(xml: &str) -> Option<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(xml, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).ok()
}

fn is(n: &Node, local: &str) -> bool {
    n.is_element() && n.tag_name().name() == local
}

/// An attribute by local name, whatever its namespace (`r:id`, `table:name`...).
fn attr<'a>(n: &Node<'a, '_>, local: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == local).map(|a| a.value())
}

/// The `r:id` of an element: by namespace, because a `p:sldId` also has a plain `id`.
fn rel_id<'a>(n: &Node<'a, '_>) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == "id" && a.namespace().is_some()).map(|a| a.value())
}

/// Resolves a relationship target against the folder of the part that points at it
/// (`slides/slide1.xml` from `ppt/presentation.xml` is `ppt/slides/slide1.xml`).
fn join(base_dir: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = base_dir.split('/').filter(|p| !p.is_empty()).collect();
    for p in target.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// The relationships of a part: id → (type, target already resolved).
fn rels(zip: &mut Zip, rels_path: &str, base_dir: &str) -> HashMap<String, (String, String)> {
    let mut out = HashMap::new();
    let Some(xml) = entry(zip, rels_path) else {
        return out;
    };
    let Some(doc) = parse(&xml) else {
        return out;
    };
    for r in doc.descendants().filter(|n| is(n, "Relationship")) {
        if let (Some(id), Some(target)) = (attr(&r, "Id"), attr(&r, "Target")) {
            if attr(&r, "TargetMode") == Some("External") {
                continue;
            }
            out.insert(id.to_string(), (attr(&r, "Type").unwrap_or("").to_string(), join(base_dir, target)));
        }
    }
    out
}

/// The text under `root` in document order. `on` decides for each element: skip its subtree,
/// write something before its children, or just go in. Written with an explicit stack: an XML
/// file can nest deeper than the thread's stack.
enum Step {
    Skip,
    Into,
    /// Text put before the element's children (a paragraph's line break, a tab).
    Put(&'static str),
}

fn walk(root: Node, out: &mut String, mut on: impl FnMut(&Node, &mut String) -> Step) {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.is_text() {
            // only the text of elements that hold text (`w:t`, `a:t`, `text:p`...) is wanted;
            // the caller says which by `Into` on them, the rest is formatting whitespace
            continue;
        }
        // the document node itself is not an element but holds the root element
        if n.is_root() {
            stack.extend(n.children());
            continue;
        }
        if !n.is_element() {
            continue;
        }
        match on(&n, out) {
            Step::Skip => continue,
            Step::Into => {}
            Step::Put(s) => out.push_str(s),
        }
        let kids: Vec<Node> = n.children().collect();
        stack.extend(kids.into_iter().rev());
    }
}

fn newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

// ---------------------------------------------------------------------------
// Word

/// The pages of a Word document. A .docx has no pages, only text: Word writes
/// `w:lastRenderedPageBreak` where a page ended the last time it laid the document out, and hard
/// page breaks are `<w:br w:type="page"/>`. Counting both gives the page numbers Word showed when
/// the file was saved — approximate (a file saved by another program may have no rendered breaks
/// at all, and then everything is page 1), but close enough to open the document near the hit.
pub(super) fn docx(bytes: &[u8]) -> Result<Vec<Part>, NoText> {
    let mut zip = open(bytes)?;
    let xml = entry(&mut zip, "word/document.xml").ok_or(NoText::Unreadable)?;
    let doc = parse(&xml).ok_or(NoText::Unreadable)?;
    let body = doc.descendants().find(|n| is(n, "body")).ok_or(NoText::Unreadable)?;
    let mut parts = Vec::new();
    let mut page = 1u32;
    let mut text = String::new();
    // Word writes a rendered break right after a hard one too: the pair is one page, not two
    let mut just_broke = false;
    let mut stack = vec![body];
    let next_page = |text: &mut String, page: &mut u32, parts: &mut Vec<Part>| {
        if text.chars().any(|c| !c.is_whitespace()) {
            parts.push(Part { place: Place::Page(*page), text: std::mem::take(text) });
        }
        text.clear();
        *page += 1;
    };
    while let Some(n) = stack.pop() {
        if !n.is_element() {
            continue;
        }
        match n.tag_name().name() {
            // the Fallback of an mc:AlternateContent repeats its Choice (text boxes): read once
            "Fallback" | "delText" | "instrText" | "pPr" | "rPr" | "sectPr" | "drawing" if !is_textbox_drawing(&n) => continue,
            "p" => {
                let break_before = n
                    .children()
                    .find(|c| is(c, "pPr"))
                    .and_then(|p| p.children().find(|c| is(c, "pageBreakBefore")))
                    .is_some_and(|b| !matches!(attr(&b, "val"), Some("0" | "false" | "off")));
                if break_before && !text.trim().is_empty() && !just_broke {
                    next_page(&mut text, &mut page, &mut parts);
                    just_broke = true;
                }
                newline(&mut text);
            }
            "t" => {
                let s: String = n.children().filter_map(|c| c.text()).collect();
                if !s.is_empty() {
                    text.push_str(&s);
                    just_broke = false;
                }
                continue;
            }
            "tab" => text.push('\t'),
            "cr" => text.push('\n'),
            "br" => {
                if attr(&n, "type") == Some("page") {
                    if !just_broke {
                        next_page(&mut text, &mut page, &mut parts);
                    }
                    just_broke = true;
                } else {
                    text.push('\n');
                }
            }
            "lastRenderedPageBreak" => {
                if !just_broke {
                    next_page(&mut text, &mut page, &mut parts);
                }
                just_broke = true;
            }
            _ => {}
        }
        let kids: Vec<Node> = n.children().collect();
        stack.extend(kids.into_iter().rev());
    }
    next_page(&mut text, &mut page, &mut parts);
    Ok(parts)
}

/// A drawing is skipped unless it holds a text box (`w:txbxContent`), whose text is the reader's.
fn is_textbox_drawing(n: &Node) -> bool {
    n.tag_name().name() == "drawing" && n.descendants().any(|d| is(&d, "txbxContent"))
}

// ---------------------------------------------------------------------------
// PowerPoint

/// The slides of a presentation in the order the user sees them (the `sldIdLst` of
/// presentation.xml, not the file names: a moved slide keeps its file), each with its notes.
pub(super) fn pptx(bytes: &[u8]) -> Result<Vec<Part>, NoText> {
    let mut zip = open(bytes)?;
    let mut slides: Vec<String> = Vec::new();
    if let Some(xml) = entry(&mut zip, "ppt/presentation.xml")
        && let Some(doc) = parse(&xml)
    {
        let r = rels(&mut zip, "ppt/_rels/presentation.xml.rels", "ppt");
        for s in doc.descendants().filter(|n| is(n, "sldId")) {
            if let Some((_, target)) = rel_id(&s).and_then(|id| r.get(id)) {
                slides.push(target.clone());
            }
        }
    }
    if slides.is_empty() {
        // no list (a broken or hand-made file): the slide files by their number
        let mut found: Vec<(u32, String)> = zip
            .file_names()
            .filter_map(|n| {
                let n = n.ok()?;
                let num = n.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?.parse().ok()?;
                Some((num, n.to_string()))
            })
            .collect();
        found.sort();
        slides = found.into_iter().map(|(_, n)| n).collect();
    }
    if slides.is_empty() {
        return Err(NoText::Unreadable);
    }
    let mut parts = Vec::new();
    for (i, path) in slides.iter().enumerate() {
        let mut text = String::new();
        if let Some(xml) = entry(&mut zip, path)
            && let Some(doc) = parse(&xml)
        {
            drawing_text(doc.root(), &mut text);
        }
        // the speaker notes are part of what a user remembers writing on a slide
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
        let notes = rels(&mut zip, &format!("{dir}/_rels/{file}.rels"), dir);
        if let Some((_, target)) = notes.values().find(|(kind, _)| kind.ends_with("/notesSlide"))
            && let Some(xml) = entry(&mut zip, target)
            && let Some(doc) = parse(&xml)
        {
            newline(&mut text);
            drawing_text(doc.root(), &mut text);
        }
        if text.chars().any(|c| !c.is_whitespace()) {
            parts.push(Part { place: Place::Slide(i as u32 + 1), text });
        }
    }
    Ok(parts)
}

/// The `a:t` texts of DrawingML (slides, notes), a paragraph per line. Fields (`a:fld`: the slide
/// number, the date) are left out: they are not what the user wrote.
fn drawing_text(root: Node, out: &mut String) {
    walk(root, out, |n, out| match n.tag_name().name() {
        "Fallback" | "fld" => Step::Skip,
        "p" => {
            newline(out);
            Step::Into
        }
        "br" => Step::Put("\n"),
        "t" => {
            out.extend(n.children().filter_map(|c| c.text()));
            Step::Skip
        }
        _ => Step::Into,
    });
}

// ---------------------------------------------------------------------------
// Excel

/// Each sheet's cells, in the workbook's order: the cells of a row joined by spaces, rows by
/// newlines. Shared strings, inline strings and the values as stored (a date is its serial
/// number, a number is not formatted: the file does not hold what the cell shows).
pub(super) fn xlsx(bytes: &[u8]) -> Result<Vec<Part>, NoText> {
    let mut zip = open(bytes)?;
    let shared: Vec<String> = match entry(&mut zip, "xl/sharedStrings.xml") {
        Some(xml) => match parse(&xml) {
            Some(doc) => doc
                .root_element()
                .children()
                .filter(|n| is(n, "si"))
                .map(|si| {
                    let mut s = String::new();
                    // `rPh` is the phonetic guide of Japanese text, not the cell's text
                    walk(si, &mut s, |n, out| match n.tag_name().name() {
                        "rPh" => Step::Skip,
                        "t" => {
                            out.extend(n.children().filter_map(|c| c.text()));
                            Step::Skip
                        }
                        _ => Step::Into,
                    });
                    s
                })
                .collect(),
            None => Vec::new(),
        },
        None => Vec::new(),
    };
    let wb = entry(&mut zip, "xl/workbook.xml").ok_or(NoText::Unreadable)?;
    let wb = parse(&wb).ok_or(NoText::Unreadable)?;
    let r = rels(&mut zip, "xl/_rels/workbook.xml.rels", "xl");
    let sheets: Vec<(String, String)> = wb
        .descendants()
        .filter(|n| is(n, "sheet"))
        .filter_map(|s| Some((attr(&s, "name")?.to_string(), r.get(rel_id(&s)?)?.1.clone())))
        .collect();
    if sheets.is_empty() {
        return Err(NoText::Unreadable);
    }
    let mut parts = Vec::new();
    for (name, path) in sheets {
        let Some(xml) = entry(&mut zip, &path) else { continue };
        let Some(doc) = parse(&xml) else { continue };
        let mut text = String::new();
        for row in doc.descendants().filter(|n| is(n, "row")) {
            let mut first = true;
            for c in row.children().filter(|n| is(n, "c")) {
                let v = c.children().find(|n| is(n, "v")).and_then(|v| v.text()).unwrap_or("");
                let cell: String = match attr(&c, "t") {
                    Some("s") => v.trim().parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default(),
                    Some("inlineStr") => c.descendants().filter(|n| is(n, "t")).flat_map(|t| t.children().filter_map(|x| x.text())).collect(),
                    _ => v.to_string(),
                };
                if cell.trim().is_empty() {
                    continue;
                }
                if !first {
                    text.push(' ');
                }
                text.push_str(&cell);
                first = false;
            }
            if !first {
                text.push('\n');
            }
        }
        if text.chars().any(|c| !c.is_whitespace()) {
            parts.push(Part { place: Place::Sheet(name), text });
        }
    }
    Ok(parts)
}

// ---------------------------------------------------------------------------
// OpenDocument

/// content.xml of an OpenDocument file. A text document has no pages in the file (they are made
/// when it is laid out), so all of it is page 1; a presentation gives one part per `draw:page`
/// (its notes included), a spreadsheet one per `table:table`.
pub(super) fn odf(bytes: &[u8], ext: &str) -> Result<Vec<Part>, NoText> {
    let mut zip = open(bytes)?;
    // an encrypted package lists how each part is encrypted in its manifest; content.xml is then
    // not XML at all
    if entry(&mut zip, "META-INF/manifest.xml").is_some_and(|m| m.contains("encryption-data")) {
        return Err(NoText::Encrypted);
    }
    let xml = entry(&mut zip, "content.xml").ok_or(NoText::Unreadable)?;
    let doc = parse(&xml).ok_or(NoText::Unreadable)?;
    let mime = entry(&mut zip, "mimetype").unwrap_or_default();
    let body = doc.descendants().find(|n| is(n, "body")).ok_or(NoText::Unreadable)?;
    let kind = if ext.starts_with("odp") || ext == "otp" || mime.contains("presentation") {
        'p'
    } else if ext.starts_with("ods") || ext == "ots" || mime.contains("spreadsheet") {
        's'
    } else {
        't'
    };
    let mut parts = Vec::new();
    match kind {
        'p' => {
            for (i, page) in body.descendants().filter(|n| is(n, "page") && n.tag_name().namespace().is_some_and(|ns| ns.contains("drawing"))).enumerate() {
                let mut text = String::new();
                odf_text(page, &mut text);
                if text.chars().any(|c| !c.is_whitespace()) {
                    parts.push(Part { place: Place::Slide(i as u32 + 1), text });
                }
            }
        }
        's' => {
            for table in body.descendants().filter(|n| is(n, "table") && n.tag_name().namespace().is_some_and(|ns| ns.contains("table"))) {
                let name = attr(&table, "name").unwrap_or("").to_string();
                let mut text = String::new();
                for row in table.descendants().filter(|n| is(n, "table-row")) {
                    let mut first = true;
                    for cell in row.children().filter(|n| is(n, "table-cell")) {
                        // a cell repeated N times (`number-columns-repeated`) is written once:
                        // its text once is enough to find it, and N may be a million empty cells
                        let mut s = String::new();
                        odf_text(cell, &mut s);
                        let s = s.trim();
                        if s.is_empty() {
                            continue;
                        }
                        if !first {
                            text.push(' ');
                        }
                        text.push_str(s);
                        first = false;
                    }
                    if !first {
                        text.push('\n');
                    }
                }
                if text.chars().any(|c| !c.is_whitespace()) {
                    parts.push(Part { place: Place::Sheet(name), text });
                }
            }
        }
        _ => {
            let mut text = String::new();
            odf_text(body, &mut text);
            if text.chars().any(|c| !c.is_whitespace()) {
                parts.push(Part { place: Place::Page(1), text });
            }
        }
    }
    Ok(parts)
}

/// The text of an OpenDocument subtree: paragraphs and headings by line, `text:s` as spaces,
/// `text:tab` and `text:line-break` as themselves. Text sits directly in the paragraph elements
/// (mixed with `text:span`s), so text nodes are taken wherever they are under a paragraph.
fn odf_text(root: Node, out: &mut String) {
    let mut stack = vec![(root, false)];
    while let Some((n, in_para)) = stack.pop() {
        if n.is_text() {
            if in_para && let Some(t) = n.text() {
                out.push_str(t);
            }
            continue;
        }
        if !n.is_element() {
            continue;
        }
        let mut para = in_para;
        match n.tag_name().name() {
            "p" | "h" => {
                newline(out);
                para = true;
            }
            "s" => {
                let count = attr(&n, "c").and_then(|c| c.parse::<usize>().ok()).unwrap_or(1).clamp(1, 16);
                out.extend(std::iter::repeat_n(' ', count));
            }
            "tab" => out.push('\t'),
            "line-break" => out.push('\n'),
            // annotations (comments) and change-tracking records are not the document's text
            "annotation" | "tracked-changes" => continue,
            _ => {}
        }
        let kids: Vec<(Node, bool)> = n.children().map(|c| (c, para)).collect();
        stack.extend(kids.into_iter().rev());
    }
}
