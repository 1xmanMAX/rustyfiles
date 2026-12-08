//! Search for a word or phrase inside one document, with where it is (page, slide, sheet, line)
//! and a little text around it: what the quick-search popup shows as "Page 3 · …el informe lo
//! firmó Max Antony el martes…" and opens at that page on Enter.
//!
//! Pure Rust, no Windows calls: PDF (see [`pdf`], ported from PinDesk's reader), Word, PowerPoint
//! and Excel files, OpenDocument, RTF and any plain text file. It runs on a background thread, so
//! it reads with blocking IO; every reader has caps so a broken or hostile file gives an error or
//! no hits, never a panic or a runaway.
//!
//! The popup searches again on every keystroke, so the work is split: [`text_of`] extracts a
//! file's text once (the caller caches it) and [`find_in`] searches that text, fast and without
//! touching the disk. [`search`] is the two together.

mod office;
mod pdf;
mod pdf_parse;
mod text;
#[cfg(test)]
mod tests;

use std::path::Path;

/// Where in the document a hit is. Numbers are 1-based.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Page(u32),
    Slide(u32),
    Sheet(String),
    Line(u32),
}

/// One hit: the matched text as written in the document, with a few words of context on either
/// side, each on one line (whitespace collapsed). `before` ends with a space when one stood before
/// the match, `after` starts with one likewise, so the three concatenated read right; "…" marks a
/// side where the text went on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub place: Place,
    pub before: String,
    pub matched: String,
    pub after: String,
}

/// Why a file has no text to search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoText {
    /// Not a kind this module reads (a picture, a program, an old binary .doc).
    Unsupported,
    /// It should be readable but is not: missing, locked, or broken.
    Unreadable,
    /// A PDF with pages but no text layer: a scan, which only OCR could read.
    Scanned,
    /// Password-protected.
    Encrypted,
    /// Over [`MAX_FILE`]: reading it would take too long for a search popup.
    TooBig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Word,
    Slides,
    Sheet,
    OpenDoc,
    Text,
}

/// A piece of a document's text with its place: a page, a slide, a sheet or a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub place: Place,
    pub text: String,
}

/// Bigger files are refused: the search runs while the user types.
pub const MAX_FILE: u64 = 200 << 20;

/// About this many words of context on each side of a match...
const CONTEXT_WORDS: usize = 4;
/// ...but no more than this many characters, so a row of the popup stays one line.
const CONTEXT_CHARS: usize = 40;

/// Whether [`search`] can look inside a file of this name, by its extension. Document kinds are
/// read by their format; files known to be binary (pictures, media, programs, archives, the old
/// binary Office formats) give None; any other name is `Text`, which [`search`] tries as text and
/// refuses with [`NoText::Unsupported`] if it finds NUL bytes in the first 64 KB.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    Some(match ext.as_str() {
        "pdf" => Kind::Pdf,
        "docx" | "docm" | "dotx" | "dotm" => Kind::Word,
        "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm" => Kind::Slides,
        "xlsx" | "xlsm" | "xltx" | "xltm" => Kind::Sheet,
        "odt" | "ott" | "odp" | "otp" | "ods" | "ots" => Kind::OpenDoc,
        "doc" | "xls" | "ppt" | "xlsb" | "exe" | "dll" | "sys" | "msi" | "obj" | "lib" | "pdb" | "bin" | "iso" | "img" | "vhd" | "vhdx" | "zip"
        | "7z" | "rar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "cab" | "jar" | "apk" | "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif"
        | "tiff" | "ico" | "heic" | "avif" | "psd" | "raw" | "cr2" | "nef" | "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "wma" | "mp4"
        | "mkv" | "avi" | "mov" | "wmv" | "webm" | "ttf" | "otf" | "woff" | "woff2" | "db" | "sqlite" | "mdb" | "accdb" | "dmp" | "pf" | "lnk"
        | "epub" => return None,
        _ => Kind::Text,
    })
}

/// The whole text of a file, once, in document order: one part per page, slide or sheet that has
/// text (one per non-blank line for text files). Meant to be cached and searched with [`find_in`].
pub fn text_of(path: &Path) -> Result<Vec<Part>, NoText> {
    let kind = kind_of(path).ok_or(NoText::Unsupported)?;
    let meta = std::fs::metadata(path).map_err(|_| NoText::Unreadable)?;
    if !meta.is_file() {
        return Err(NoText::Unreadable);
    }
    if meta.len() > MAX_FILE {
        return Err(NoText::TooBig);
    }
    let bytes = std::fs::read(path).map_err(|_| NoText::Unreadable)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    parts_of(kind, &ext, &bytes)
}

/// [`text_of`] on bytes already read; `ext` is the lowercase extension (it tells RTF from text and
/// the three OpenDocument kinds apart).
fn parts_of(kind: Kind, ext: &str, bytes: &[u8]) -> Result<Vec<Part>, NoText> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(NoText::TooBig);
    }
    match kind {
        Kind::Pdf => pdf::parts(bytes),
        Kind::Word => office::docx(bytes),
        Kind::Slides => office::pptx(bytes),
        Kind::Sheet => office::xlsx(bytes),
        Kind::OpenDoc => office::odf(bytes, ext),
        Kind::Text if bytes.starts_with(b"{\\rtf") => text::rtf_parts(bytes),
        Kind::Text => text::parts(bytes),
    }
}

/// Searches extracted text: case and accents are ignored ("jose" finds "José"), matches may sit
/// inside words, and the words of a phrase may be separated by any whitespace, line breaks
/// included. Hits come in document order, at most `max`.
pub fn find_in(parts: &[Part], query: &str, max: usize) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut q = Folded::default();
    q.push(query);
    // the query is trimmed: folding collapsed the whitespace at its ends to one space each
    let mut needle = &q.chars[..];
    while let [' ', rest @ ..] = needle {
        needle = rest;
    }
    while let [rest @ .., ' '] = needle {
        needle = rest;
    }
    if needle.is_empty() || max == 0 {
        return hits;
    }
    // The popup calls this on every keystroke over the cached text, so the common case is kept
    // cheap: an ASCII query without spaces against an ASCII part needs no folding at all (folding
    // ASCII is only lowercasing, and only spaces and non-ASCII letters fold differently).
    let ascii_needle: Option<Vec<u8>> = needle.iter().all(|c| c.is_ascii() && *c != ' ').then(|| needle.iter().map(|&c| c as u8).collect());
    let mut hay = Folded::default();
    let push = |text: &str, place: &Place, start: usize, end: usize, hits: &mut Vec<Hit>| {
        let (before, after) = context(text, start, end);
        hits.push(Hit { place: place.clone(), before, matched: collapse(&text[start..end]), after });
        hits.len() >= max
    };
    for part in parts {
        if let Some(n) = &ascii_needle
            && part.text.is_ascii()
        {
            let b = part.text.as_bytes();
            let mut from = 0;
            while let Some(i) = find_ascii(b, n, from) {
                if push(&part.text, &part.place, i, i + n.len(), &mut hits) {
                    return hits;
                }
                from = i + n.len();
            }
            continue;
        }
        hay.clear();
        hay.push(&part.text);
        let mut from = 0;
        while let Some(i) = find(&hay.chars, needle, from) {
            let start = hay.spans[i].0;
            let end = hay.spans[i + needle.len() - 1].1;
            if push(&part.text, &part.place, start, end, &mut hits) {
                return hits;
            }
            from = i + needle.len();
        }
    }
    hits
}

/// [`find`] for ASCII text and an already lowercase ASCII needle.
fn find_ascii(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let last_start = hay.len().checked_sub(needle.len())?;
    (from..=last_start).find(|&i| hay[i..i + needle.len()].iter().zip(needle).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

/// Searches inside one file: [`text_of`] then [`find_in`]. An empty query gives no hits without
/// reading the file.
pub fn search(path: &Path, query: &str, max: usize) -> Result<Vec<Hit>, NoText> {
    if query.trim().is_empty() || max == 0 {
        return Ok(Vec::new());
    }
    Ok(find_in(&text_of(path)?, query, max))
}

// ---------------------------------------------------------------------------
// Matching without case or accents

/// Text folded for matching: lowercase, accents taken off, every run of whitespace one space.
/// `spans[i]` is the byte range in the original text that `chars[i]` came from, so a match can be
/// given back as the document wrote it.
#[derive(Default)]
struct Folded {
    chars: Vec<char>,
    spans: Vec<(usize, usize)>,
}

impl Folded {
    fn clear(&mut self) {
        self.chars.clear();
        self.spans.clear();
    }

    fn push(&mut self, text: &str) {
        let mut in_space = false;
        for (i, c) in text.char_indices() {
            let end = i + c.len_utf8();
            if c.is_whitespace() {
                if in_space {
                    if let Some(s) = self.spans.last_mut() {
                        s.1 = end;
                    }
                } else {
                    self.chars.push(' ');
                    self.spans.push((i, end));
                    in_space = true;
                }
                continue;
            }
            if c.is_ascii() {
                self.chars.push(c.to_ascii_lowercase());
                self.spans.push((i, end));
                in_space = false;
                continue;
            }
            let before = self.chars.len();
            for l in c.to_lowercase() {
                if ignorable(l) {
                    continue;
                }
                match base_of(l) {
                    Some(s) => self.chars.extend(s.chars()),
                    None => self.chars.push(l),
                }
            }
            let added = self.chars.len() - before;
            if added == 0 {
                // a combining accent, a soft hyphen: it joins the letter before it, so a match
                // ending on that letter takes the accent with it
                if let Some(s) = self.spans.last_mut() {
                    s.1 = end;
                }
            } else {
                self.spans.extend(std::iter::repeat_n((i, end), added));
                in_space = false;
            }
        }
    }
}

/// Characters that are not there for matching: combining accents (of text written decomposed,
/// as macOS names and some PDFs do), soft hyphens and zero-width marks.
fn ignorable(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F | 0x00AD | 0x200B..=0x200D | 0x2060 | 0xFEFF)
}

/// The plain letters of a lowercase accented letter (and of ligatures and typographic quotes,
/// which PDFs are full of), or None when it is already plain. Latin-1, Latin Extended-A, the
/// commonest of Extended-B, and Greek with tonos; other scripts are matched as they are.
fn base_of(c: char) -> Option<&'static str> {
    Some(match c as u32 {
        0xE0..=0xE5 | 0x101 | 0x103 | 0x105 | 0x1CE | 0x1FB => "a",
        0xE6 | 0x1FD => "ae",
        0xE7 | 0x107 | 0x109 | 0x10B | 0x10D => "c",
        0xF0 | 0x10F | 0x111 => "d",
        0xE8..=0xEB | 0x113 | 0x115 | 0x117 | 0x119 | 0x11B => "e",
        0x11D | 0x11F | 0x121 | 0x123 => "g",
        0x125 | 0x127 => "h",
        0xEC..=0xEF | 0x129 | 0x12B | 0x12D | 0x12F | 0x131 | 0x1D0 => "i",
        0x133 => "ij",
        0x135 => "j",
        0x137 | 0x138 => "k",
        0x13A | 0x13C | 0x13E | 0x140 | 0x142 => "l",
        0xF1 | 0x144 | 0x146 | 0x148 | 0x149 | 0x14B => "n",
        0xF2..=0xF6 | 0xF8 | 0x14D | 0x14F | 0x151 | 0x1A1 | 0x1D2 | 0x1FF => "o",
        0x153 => "oe",
        0x155 | 0x157 | 0x159 => "r",
        0xDF => "ss",
        0x15B | 0x15D | 0x15F | 0x161 | 0x17F | 0x219 => "s",
        0x163 | 0x165 | 0x167 | 0x21B => "t",
        0xF9..=0xFC | 0x169 | 0x16B | 0x16D | 0x16F | 0x171 | 0x173 | 0x1B0 | 0x1D4 | 0x1D6 | 0x1D8 | 0x1DA | 0x1DC => "u",
        0x175 => "w",
        0xFD | 0xFF | 0x177 => "y",
        0x17A | 0x17C | 0x17E => "z",
        0x192 => "f",
        0x3AC => "α",
        0x3AD => "ε",
        0x3AE => "η",
        0x3AF | 0x3CA | 0x390 => "ι",
        0x3CC => "ο",
        0x3CD | 0x3CB | 0x3B0 => "υ",
        0x3CE => "ω",
        0xFB00 => "ff",
        0xFB01 => "fi",
        0xFB02 => "fl",
        0xFB03 => "ffi",
        0xFB04 => "ffl",
        0x2018 | 0x2019 | 0x201B | 0x2032 => "'",
        0x201C | 0x201D | 0x201E => "\"",
        0x2010..=0x2013 => "-",
        _ => return None,
    })
}

/// The first place at or after `from` where `needle` (not empty) sits in `hay`.
fn find(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
    let first = needle[0];
    let last_start = hay.len().checked_sub(needle.len())?;
    let mut i = from;
    while i <= last_start {
        let j = hay[i..=last_start].iter().position(|&c| c == first)? + i;
        if hay[j..j + needle.len()] == *needle {
            return Some(j);
        }
        i = j + 1;
    }
    None
}

// ---------------------------------------------------------------------------
// Context

/// Whitespace runs as single spaces: a match across a line break shows on one line.
fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    if space && !out.is_empty() {
        out.push(' ');
    }
    out
}

/// How far from a match the context is looked for, in bytes: four words never need more, and a
/// part may be a whole page.
const WINDOW: usize = 400;

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// A few words before and after `text[start..end]`, from the same part.
fn context(text: &str, start: usize, end: usize) -> (String, String) {
    let lo = floor_boundary(text, start.saturating_sub(WINDOW));
    let hi = ceil_boundary(text, end.saturating_add(WINDOW).min(text.len()));
    let before_src = &text[lo..start];
    let after_src = &text[end..hi];

    // before: the words nearest the match, read from the match backwards
    let words: Vec<&str> = before_src.split_whitespace().collect();
    let mut taken: Vec<String> = Vec::new();
    let mut chars = 0;
    let mut cut = !text[..lo].trim_end().is_empty();
    for (k, w) in words.iter().rev().enumerate() {
        let n = w.chars().count();
        if k >= CONTEXT_WORDS || (k > 0 && chars + 1 + n > CONTEXT_CHARS) {
            cut = true;
            break;
        }
        if n > CONTEXT_CHARS {
            // one long word (a URL): its end, next to the match
            taken.push(w.chars().skip(n - CONTEXT_CHARS).collect());
            cut = true;
            break;
        }
        taken.push(w.to_string());
        chars += n + usize::from(k > 0);
    }
    taken.reverse();
    let mut before = String::new();
    if cut && !taken.is_empty() {
        before.push('…');
    }
    before.push_str(&taken.join(" "));
    if !taken.is_empty() && before_src.ends_with(char::is_whitespace) {
        before.push(' ');
    }

    // after: the same forwards
    let words: Vec<&str> = after_src.split_whitespace().collect();
    let mut taken: Vec<String> = Vec::new();
    let mut chars = 0;
    let mut cut = !text[hi..].trim_start().is_empty();
    for (k, w) in words.iter().enumerate() {
        let n = w.chars().count();
        if k >= CONTEXT_WORDS || (k > 0 && chars + 1 + n > CONTEXT_CHARS) {
            cut = true;
            break;
        }
        if n > CONTEXT_CHARS {
            taken.push(w.chars().take(CONTEXT_CHARS).collect());
            cut = true;
            break;
        }
        taken.push(w.to_string());
        chars += n + usize::from(k > 0);
    }
    let mut after = String::new();
    if !taken.is_empty() && after_src.starts_with(char::is_whitespace) {
        after.push(' ');
    }
    after.push_str(&taken.join(" "));
    if cut && !taken.is_empty() {
        after.push('…');
    }
    (before, after)
}
