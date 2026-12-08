//! The text of each page of a PDF. Ported from PinDesk's reader (`pindesk-pdf/src/texto.rs`, same
//! author), keeping only the plain text: no character boxes, links or styles.
//!
//! - **Content streams**: the text operators (`BT`, `Tf`, `Td`/`TD`/`Tm`/`T*`, `Tj`/`TJ`/`'`/`"`,
//!   `Tc`/`Tw`/`Tz`/`TL`/`Ts`) are followed with the text matrix and the `cm`/`q`/`Q` one, and
//!   forms (`Do`) are entered up to three levels deep.
//! - **Which letter each code is**: the font's `ToUnicode` when it has one (any PDF from Word or a
//!   browser does); otherwise, in a one-byte font, WinAnsi (or MacRoman) with its `Differences`.
//!   A two-byte font without `ToUnicode` cannot be read and is skipped: better to find nothing
//!   than to find garbage.
//! - **Spaces**: a PDF rarely writes the space between words; it moves the pen instead. The glyph
//!   widths (`Widths`, or `W` in two-byte fonts) tell where each letter ends, and a gap of more
//!   than a fifth of the letter size, or a jump to another baseline, becomes a space (a newline for
//!   the jump), so words do not glue together.
//!
//! What it does NOT do: a scanned PDF has no text (it is a picture), and an encrypted one is not
//! read (every stream would have to be decrypted). The order is the content stream's, which is the
//! reading order in what Word, LibreOffice or a browser writes.

use std::collections::HashMap;
use std::rc::Rc;

use super::pdf_parse::{Dict, PdfFile, Value, decode, get, integer, is_delimiter, name, number};
use super::{NoText, Part, Place};

/// How many levels of forms inside forms are followed.
const FORM_DEPTH: u32 = 3;

/// Cap on the text of one page: past this a page is a broken or hostile file, not a document.
const MAX_PAGE_TEXT: usize = 8 << 20;

/// The text of every page that has any, with its page number (1-based).
pub(super) fn parts(bytes: &[u8]) -> Result<Vec<Part>, NoText> {
    let file = PdfFile::read(bytes).ok_or(NoText::Unreadable)?;
    if file.encrypted() {
        return Err(NoText::Encrypted);
    }
    let pages = file.pages();
    if pages.is_empty() {
        return Err(NoText::Unreadable);
    }
    let mut fonts = Fonts::default();
    let mut out = Vec::new();
    for (i, n) in pages.into_iter().enumerate() {
        let text = page_text(&file, n, &mut fonts);
        if text.chars().any(|c| !c.is_whitespace()) {
            out.push(Part { place: Place::Page(i as u32 + 1), text });
        }
    }
    // pages but no letter on any of them: a scan (or pictures of text), which only OCR could read
    if out.is_empty() { Err(NoText::Scanned) } else { Ok(out) }
}

// ---------------------------------------------------------------------------
// Matrices

#[derive(Debug, Clone, Copy, PartialEq)]
struct M([f32; 6]);

const IDENTITY: M = M([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

impl M {
    /// `self × o`, in the order of the PDF spec (the left one applies first).
    fn times(self, o: M) -> M {
        let [a, b, c, d, e, f] = self.0;
        let [p, q, r, s, t, u] = o.0;
        M([a * p + b * r, a * q + b * s, c * p + d * r, c * q + d * s, e * p + f * r + t, e * q + f * s + u])
    }

    fn point(self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (x * a + y * c + e, x * b + y * d + f)
    }

    fn translate(x: f32, y: f32) -> M {
        M([1.0, 0.0, 0.0, 1.0, x, y])
    }
}

// ---------------------------------------------------------------------------
// Fonts

#[derive(Debug, Clone, Default)]
struct Font {
    /// Two-byte codes (`Type0`).
    two_bytes: bool,
    unicode: HashMap<u32, String>,
    /// Width of each code in thousandths of the font size.
    widths: HashMap<u32, f32>,
    default_width: f32,
    /// Without `ToUnicode` and one byte: read as WinAnsi with these `Differences`.
    differences: HashMap<u32, char>,
    /// What neither `ToUnicode` nor `Differences` say, in MacRoman rather than WinAnsi.
    mac_roman: bool,
}

impl Font {
    fn letters(&self, code: u32) -> Option<String> {
        if let Some(s) = self.unicode.get(&code) {
            return Some(s.clone());
        }
        if self.two_bytes {
            return None;
        }
        if let Some(c) = self.differences.get(&code) {
            return Some(c.to_string());
        }
        if self.mac_roman && code >= 128 {
            return mac_roman(code as u8).map(str::to_string);
        }
        winansi(code as u8).map(|c| c.to_string())
    }

    fn width(&self, code: u32) -> f32 {
        self.widths.get(&code).copied().unwrap_or(self.default_width)
    }
}

/// Fonts already read, by object number: a 300-page document uses the same three fonts on every
/// page, and their ToUnicode maps are the slow part.
#[derive(Default)]
struct Fonts {
    by_object: HashMap<u32, Rc<Font>>,
}

impl Fonts {
    fn of(&mut self, file: &PdfFile, v: &Value) -> Rc<Font> {
        let n = match v {
            Value::Ref(n, _) => Some(*n),
            _ => None,
        };
        if let Some(f) = n.and_then(|n| self.by_object.get(&n)) {
            return f.clone();
        }
        let f = Rc::new(file.dict_of(Some(v)).map(|d| read_font(file, &d)).unwrap_or_default());
        if let Some(n) = n {
            self.by_object.insert(n, f.clone());
        }
        f
    }
}

fn read_font(file: &PdfFile, d: &Dict) -> Font {
    let mut f = Font { default_width: 500.0, ..Default::default() };
    if name(get(d, b"Subtype")) == Some(b"Type0") {
        f.two_bytes = true;
        f.default_width = 1000.0;
        if let Some(Value::Array(kids)) = file.resolve(get(d, b"DescendantFonts"))
            && let Some(kid) = file.dict_of(kids.first())
        {
            if let Some(dw) = file.resolve(get(&kid, b"DW")).as_ref().and_then(number) {
                f.default_width = dw;
            }
            if let Some(Value::Array(w)) = file.resolve(get(&kid, b"W")) {
                cid_widths(file, &w, &mut f.widths);
            }
        }
    } else {
        // Type3 fonts give `/Widths` in their glyph space and `/FontMatrix` takes them to text
        // space (0.001 by default, but pdfTeX and others write their own): brought to thousandths
        // like the others.
        let per_mille = if name(get(d, b"Subtype")) == Some(b"Type3") {
            match file.resolve(get(d, b"FontMatrix")) {
                Some(Value::Array(m)) => m
                    .first()
                    .and_then(|v| file.resolve(Some(v)))
                    .as_ref()
                    .and_then(number)
                    .filter(|a| a.is_finite() && *a != 0.0)
                    .map_or(1.0, |a| a.abs() * 1000.0),
                _ => 1.0,
            }
        } else {
            1.0
        };
        let first = integer(get(d, b"FirstChar")).unwrap_or(0).clamp(0, u32::MAX as i64) as u32;
        if let Some(Value::Array(w)) = file.resolve(get(d, b"Widths")) {
            for (i, v) in w.iter().enumerate().take(65536) {
                if let Some(a) = file.resolve(Some(v)).as_ref().and_then(number) {
                    f.widths.insert(first.saturating_add(i as u32), a * per_mille);
                }
            }
        }
        if per_mille != 1.0 {
            f.default_width *= per_mille;
        }
        if let Some(desc) = file.dict_of(get(d, b"FontDescriptor"))
            && let Some(a) = file.resolve(get(&desc, b"MissingWidth")).as_ref().and_then(number)
            && a > 0.0
        {
            f.default_width = a;
        }
        f.mac_roman = is_mac_roman(file, d);
        if let Some(Value::Dict(enc)) = file.resolve(get(d, b"Encoding"))
            && let Some(Value::Array(diff)) = file.resolve(get(&enc, b"Differences"))
        {
            let mut code = 0u32;
            for v in &diff {
                match v {
                    Value::Number(_) => code = number(v).unwrap_or(0.0).max(0.0) as u32,
                    Value::Name(n) => {
                        if let Some(c) = letter_of_glyph(n) {
                            f.differences.insert(code, c);
                        }
                        code = code.saturating_add(1);
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(Value::Stream(sd, raw)) = file.resolve(get(d, b"ToUnicode"))
        && let Some(data) = decode(&sd, &raw)
    {
        let (unicode, bytes) = read_cmap(&data);
        f.unicode = unicode;
        if let Some(b) = bytes {
            f.two_bytes = b >= 2;
        }
    }
    f
}

/// `W` of a CID font: `c [w1 w2 ...]` or `c1 c2 w`.
fn cid_widths(file: &PdfFile, w: &[Value], widths: &mut HashMap<u32, f32>) {
    let mut i = 0;
    while i < w.len() && widths.len() < 1 << 20 {
        let Some(c) = number(&w[i]) else {
            i += 1;
            continue;
        };
        let c = c.max(0.0) as u32;
        match file.resolve(w.get(i + 1)) {
            Some(Value::Array(l)) => {
                for (k, v) in l.iter().enumerate().take(65536) {
                    if let Some(a) = number(v) {
                        widths.insert(c.saturating_add(k as u32), a);
                    }
                }
                i += 2;
            }
            Some(v2) => {
                let (Some(c2), Some(a)) = (number(&v2), w.get(i + 2).and_then(number)) else {
                    break;
                };
                let c2 = (c2.max(0.0) as u32).min(c.saturating_add(65535));
                for k in c..=c2 {
                    widths.insert(k, a);
                }
                i += 3;
            }
            None => break,
        }
    }
}

/// The commonest glyph names of a `Differences` array: single letters, `uniXXXX`, and the
/// accented letters of the languages the program is used in.
fn letter_of_glyph(n: &[u8]) -> Option<char> {
    let s = std::str::from_utf8(n).ok()?;
    let mut chars = s.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(c);
    }
    if let Some(h) = s.strip_prefix("uni").filter(|h| h.len() == 4) {
        return char::from_u32(u32::from_str_radix(h, 16).ok()?);
    }
    if let Some(h) = s.strip_prefix('u').filter(|h| (4..=6).contains(&h.len())) {
        return char::from_u32(u32::from_str_radix(h, 16).ok()?);
    }
    Some(match s {
        "space" => ' ',
        "period" => '.',
        "comma" => ',',
        "colon" => ':',
        "semicolon" => ';',
        "hyphen" | "minus" => '-',
        "endash" => '–',
        "emdash" => '—',
        "quoteright" => '\u{2019}',
        "quoteleft" => '\u{2018}',
        "quotedblleft" => '“',
        "quotedblright" => '”',
        "quotedbl" => '"',
        "quotesingle" => '\'',
        "parenleft" => '(',
        "parenright" => ')',
        "question" => '?',
        "questiondown" => '¿',
        "exclam" => '!',
        "exclamdown" => '¡',
        "bullet" => '•',
        "fi" => '\u{FB01}',
        "fl" => '\u{FB02}',
        "aacute" => 'á',
        "eacute" => 'é',
        "iacute" => 'í',
        "oacute" => 'ó',
        "uacute" => 'ú',
        "agrave" => 'à',
        "egrave" => 'è',
        "ugrave" => 'ù',
        "acircumflex" => 'â',
        "ecircumflex" => 'ê',
        "icircumflex" => 'î',
        "idieresis" => 'ï',
        "ocircumflex" => 'ô',
        "ucircumflex" => 'û',
        "adieresis" => 'ä',
        "odieresis" => 'ö',
        "udieresis" => 'ü',
        "ccedilla" => 'ç',
        "ntilde" => 'ñ',
        "germandbls" => 'ß',
        "scedilla" => 'ş',
        "gbreve" => 'ğ',
        "dotlessi" => 'ı',
        "Aacute" => 'Á',
        "Eacute" => 'É',
        "Iacute" => 'Í',
        "Oacute" => 'Ó',
        "Uacute" => 'Ú',
        "Ntilde" => 'Ñ',
        "Adieresis" => 'Ä',
        "Odieresis" => 'Ö',
        "Udieresis" => 'Ü',
        "Ccedilla" => 'Ç',
        "Scedilla" => 'Ş',
        "Gbreve" => 'Ğ',
        "Idotaccent" => 'İ',
        "zero" => '0',
        "one" => '1',
        "two" => '2',
        "three" => '3',
        "four" => '4',
        "five" => '5',
        "six" => '6',
        "seven" => '7',
        "eight" => '8',
        "nine" => '9',
        _ => return None,
    })
}

/// `MacRomanEncoding` from 128 to 255.
const MAC_ROMAN: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";

/// One letter from 128 to 255 in MacRoman. From 128 up it is not Latin-1: without this, in papers
/// made on a Mac the "fi" ligature came out as "Þ" and "defined" was not found. Ligatures are given
/// as their two letters, which is what people search for.
fn mac_roman(b: u8) -> Option<&'static str> {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        MAC_ROMAN
            .char_indices()
            .map(|(i, c)| match c {
                'ﬁ' => "fi",
                'ﬂ' => "fl",
                _ => &MAC_ROMAN[i..i + c.len_utf8()],
            })
            .collect()
    });
    b.checked_sub(128).and_then(|i| t.get(i as usize).copied())
}

/// Whether the one-byte font `d` says `MacRomanEncoding`, alone or as the `BaseEncoding` of its
/// encoding dictionary.
fn is_mac_roman(file: &PdfFile, d: &Dict) -> bool {
    let is = |v: Option<&Value>| matches!(v, Some(Value::Name(n)) if n == b"MacRomanEncoding");
    match file.resolve(get(d, b"Encoding")) {
        Some(Value::Dict(enc)) => is(file.resolve(get(&enc, b"BaseEncoding")).as_ref()),
        other => is(other.as_ref()),
    }
}

/// `WinAnsiEncoding` (Windows-1252): what a one-byte font without `ToUnicode` is read as.
fn winansi(b: u8) -> Option<char> {
    match b {
        0x20..=0x7E | 0x80..=0xFF => super::text::cp1252(b),
        _ => None,
    }
}

/// A `ToUnicode` CMap: code to letters, and how many bytes a code has (from its
/// `codespacerange`), if it says.
fn read_cmap(data: &[u8]) -> (HashMap<u32, String>, Option<usize>) {
    // a broken file must not make us fill memory: no real font maps more codes than this
    const MAX_ENTRIES: usize = 1 << 20;
    let mut map = HashMap::new();
    let mut bytes = None;
    let toks = tokenize(data);
    let mut i = 0;
    let hex = |t: &Tok| match t {
        Tok::Str(b, true) => Some(b.clone()),
        _ => None,
    };
    let code = |b: &[u8]| b.iter().fold(0u32, |a, x| (a << 8) | *x as u32);
    while i < toks.len() && map.len() < MAX_ENTRIES {
        match &toks[i] {
            Tok::Op(o) if o == b"begincodespacerange" => {
                if let Some(b) = toks.get(i + 1).and_then(hex) {
                    bytes = Some(b.len());
                }
                i += 1;
            }
            Tok::Op(o) if o == b"beginbfchar" => {
                i += 1;
                while i + 1 < toks.len() && !matches!(&toks[i], Tok::Op(_)) {
                    if let (Some(a), Some(b)) = (hex(&toks[i]), hex(&toks[i + 1])) {
                        map.insert(code(&a), utf16be(&b));
                    }
                    i += 2;
                }
            }
            Tok::Op(o) if o == b"beginbfrange" => {
                i += 1;
                while i + 2 < toks.len() && !matches!(&toks[i], Tok::Op(_)) && map.len() < MAX_ENTRIES {
                    let (Some(a), Some(b)) = (hex(&toks[i]), hex(&toks[i + 1])) else {
                        i += 3;
                        continue;
                    };
                    let (lo, hi) = (code(&a), code(&b));
                    // an absurd range is a broken file: not a million entries for it
                    let hi = hi.min(lo.saturating_add(65535));
                    match &toks[i + 2] {
                        Tok::Str(d, true) => {
                            let mut units: Vec<u16> = d.chunks(2).map(|c| ((c[0] as u16) << 8) | *c.get(1).unwrap_or(&0) as u16).collect();
                            for k in lo..=hi {
                                map.insert(k, String::from_utf16_lossy(&units));
                                if let Some(u) = units.last_mut() {
                                    *u = u.wrapping_add(1);
                                }
                            }
                        }
                        Tok::Array(l) => {
                            for (k, t) in (lo..=hi).zip(l.iter()) {
                                if let Some(d) = hex(t) {
                                    map.insert(k, utf16be(&d));
                                }
                            }
                        }
                        _ => {}
                    }
                    i += 3;
                }
            }
            _ => i += 1,
        }
    }
    (map, bytes)
}

fn utf16be(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks(2).map(|c| ((c[0] as u16) << 8) | *c.get(1).unwrap_or(&0) as u16).collect();
    String::from_utf16_lossy(&units)
}

// ---------------------------------------------------------------------------
// The content stream, in tokens

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f32),
    Name(Vec<u8>),
    /// The bytes already unescaped, and whether it was written in hex.
    Str(Vec<u8>, bool),
    Array(Vec<Tok>),
    Op(Vec<u8>),
}

fn is_blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\0')
}

/// Splits a content stream (or a CMap) into tokens. Inline dictionaries (the `<< >>` of a `BDC`)
/// are skipped: they hold no visible text. An inline image (`BI ... ID ... EI`) is skipped whole:
/// its bytes are not tokens.
fn tokenize(b: &[u8]) -> Vec<Tok> {
    let mut stack: Vec<Vec<Tok>> = vec![Vec::new()];
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if is_blank(c) {
            i += 1;
            continue;
        }
        let tok = match c {
            b'%' => {
                while i < b.len() && !matches!(b[i], b'\n' | b'\r') {
                    i += 1;
                }
                continue;
            }
            b'[' => {
                // nesting is capped so a stream of "[[[[" cannot build a deep tree
                if stack.len() < 64 {
                    stack.push(Vec::new());
                }
                i += 1;
                continue;
            }
            b']' => {
                i += 1;
                if stack.len() > 1 {
                    Tok::Array(stack.pop().unwrap_or_default())
                } else {
                    continue;
                }
            }
            b'<' if b.get(i + 1) == Some(&b'<') => {
                // an inline dictionary: skipped to its end
                let mut level = 0;
                while i < b.len() {
                    if b[i..].starts_with(b"<<") {
                        level += 1;
                        i += 2;
                    } else if b[i..].starts_with(b">>") {
                        level -= 1;
                        i += 2;
                        if level == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            b'<' => {
                i += 1;
                let mut digits = Vec::new();
                while i < b.len() && b[i] != b'>' {
                    if b[i].is_ascii_hexdigit() {
                        digits.push(b[i]);
                    }
                    i += 1;
                }
                i += 1;
                if digits.len() % 2 == 1 {
                    digits.push(b'0');
                }
                let hexval = |d: u8| (d as char).to_digit(16).unwrap_or(0) as u8;
                Tok::Str(digits.chunks(2).map(|p| hexval(p[0]) << 4 | hexval(p[1])).collect(), true)
            }
            b'(' => {
                let (bytes, end) = literal_string(b, i + 1);
                i = end;
                Tok::Str(bytes, false)
            }
            b'/' => {
                i += 1;
                let start = i;
                while i < b.len() && !is_blank(b[i]) && !is_delimiter(b[i]) {
                    i += 1;
                }
                Tok::Name(b[start..i].to_vec())
            }
            b'>' | b')' | b'{' | b'}' => {
                i += 1;
                continue;
            }
            _ => {
                let start = i;
                while i < b.len() && !is_blank(b[i]) && !is_delimiter(b[i]) {
                    i += 1;
                }
                let word = &b[start..i];
                if word.is_empty() {
                    i += 1;
                    continue;
                }
                let numeric = word.iter().all(|c| matches!(c, b'0'..=b'9' | b'.' | b'+' | b'-'));
                if let Some(n) = numeric.then(|| std::str::from_utf8(word).ok()?.parse::<f32>().ok()).flatten() {
                    Tok::Num(n)
                } else if numeric {
                    // "--5" or "1.2.3": a broken number, taken as zero like other readers do
                    Tok::Num(0.0)
                } else if word == b"ID" {
                    // the data of an inline image, up to a lone `EI`
                    i += 1;
                    while i + 2 <= b.len() {
                        if &b[i..i + 2] == b"EI" && is_blank(b[i - 1]) && b.get(i + 2).is_none_or(|c| is_blank(*c)) {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                } else {
                    Tok::Op(word.to_vec())
                }
            }
        };
        if let Some(top) = stack.last_mut() {
            top.push(tok);
        }
    }
    // an array left open closes itself
    while stack.len() > 1 {
        let l = stack.pop().unwrap_or_default();
        if let Some(top) = stack.last_mut() {
            top.push(Tok::Array(l));
        }
    }
    stack.pop().unwrap_or_default()
}

/// `( ... )` with its escapes and nested parentheses. Gives the bytes and where to go on.
fn literal_string(b: &[u8], mut i: usize) -> (Vec<u8>, usize) {
    let mut s = Vec::new();
    let mut level = 1;
    while i < b.len() {
        let c = b[i];
        i += 1;
        match c {
            b'\\' => {
                let Some(&e) = b.get(i) else { break };
                i += 1;
                match e {
                    b'n' => s.push(b'\n'),
                    b'r' => s.push(b'\r'),
                    b't' => s.push(b'\t'),
                    b'b' => s.push(8),
                    b'f' => s.push(12),
                    b'0'..=b'7' => {
                        let mut v = (e - b'0') as u32;
                        for _ in 0..2 {
                            match b.get(i) {
                                Some(&d @ b'0'..=b'7') => {
                                    v = v * 8 + (d - b'0') as u32;
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        s.push(v as u8);
                    }
                    b'\r' => {
                        if b.get(i) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    b'\n' => {}
                    other => s.push(other),
                }
            }
            b'(' => {
                level += 1;
                s.push(c);
            }
            b')' => {
                level -= 1;
                if level == 0 {
                    break;
                }
                s.push(c);
            }
            _ => s.push(c),
        }
    }
    (s, i)
}

// ---------------------------------------------------------------------------
// The page

/// What a page inherits from its tree: looked up through `/Parent`.
fn inherited(file: &PdfFile, page: &Dict, key: &[u8]) -> Option<Value> {
    let mut d = page.clone();
    for _ in 0..32 {
        if let Some(v) = get(&d, key) {
            return file.resolve(Some(v));
        }
        d = file.dict_of(get(&d, b"Parent"))?;
    }
    None
}

struct Reading<'a> {
    file: &'a PdfFile<'a>,
    fonts: &'a mut Fonts,
    text: String,
    /// The end of the last letter put: `(x, baseline y, size)` in page space, to decide whether a
    /// space is needed before the next one.
    last: Option<(f32, f32, f32)>,
}

#[derive(Clone)]
struct TextState {
    ctm: M,
    font: Option<Rc<Font>>,
    size: f32,
    tc: f32,
    tw: f32,
    th: f32,
    tl: f32,
    rise: f32,
}

fn page_text(file: &PdfFile, n: u32, fonts: &mut Fonts) -> String {
    let Some(d) = file.dict_of(Some(&Value::Ref(n, 0))) else {
        return String::new();
    };
    let resources = match inherited(file, &d, b"Resources") {
        Some(Value::Dict(d)) => d,
        _ => Dict::new(),
    };
    let mut data = Vec::new();
    match file.resolve(get(&d, b"Contents")) {
        Some(Value::Stream(sd, raw)) => {
            if let Some(x) = decode(&sd, &raw) {
                data = x;
            }
        }
        Some(Value::Array(l)) => {
            for v in &l {
                if let Some(Value::Stream(sd, raw)) = file.resolve(Some(v))
                    && let Some(x) = decode(&sd, &raw)
                {
                    data.extend_from_slice(&x);
                    // the pieces are read as one; a blank between them keeps the last operator of
                    // one from gluing to the first of the next
                    data.push(b'\n');
                }
            }
        }
        _ => {}
    }
    let mut r = Reading { file, fonts, text: String::new(), last: None };
    r.stream(&data, &resources, IDENTITY, 0);
    r.text
}

impl Reading<'_> {
    fn stream(&mut self, data: &[u8], resources: &Dict, ctm: M, depth: u32) {
        let page_fonts = self.file.dict_of(get(resources, b"Font")).unwrap_or_default();
        let xobjects = self.file.dict_of(get(resources, b"XObject")).unwrap_or_default();
        let mut g = TextState { ctm, font: None, size: 0.0, tc: 0.0, tw: 0.0, th: 1.0, tl: 0.0, rise: 0.0 };
        let mut saved: Vec<TextState> = Vec::new();
        let (mut tm, mut tlm) = (IDENTITY, IDENTITY);
        let mut args: Vec<Tok> = Vec::new();
        let num = |args: &[Tok], i: usize| match args.get(i) {
            Some(Tok::Num(n)) => *n,
            _ => 0.0,
        };
        let six = |args: &[Tok], n: usize| M([num(args, n - 6), num(args, n - 5), num(args, n - 4), num(args, n - 3), num(args, n - 2), num(args, n - 1)]);
        for t in tokenize(data) {
            if self.text.len() > MAX_PAGE_TEXT {
                return;
            }
            let Tok::Op(op) = t else {
                // operands of a broken stream that never meets its operator must not pile up
                if args.len() < 4096 {
                    args.push(t);
                }
                continue;
            };
            let n = args.len();
            match op.as_slice() {
                b"q" if saved.len() < 1024 => saved.push(g.clone()),
                b"Q" => {
                    if let Some(x) = saved.pop() {
                        g = x;
                    }
                }
                b"cm" if n >= 6 => g.ctm = six(&args, n).times(g.ctm),
                b"BT" => {
                    tm = IDENTITY;
                    tlm = IDENTITY;
                }
                b"Tf" if n >= 2 => {
                    g.size = num(&args, n - 1);
                    if let Some(Tok::Name(font)) = args.get(n - 2) {
                        g.font = get(&page_fonts, font).map(|v| self.fonts.of(self.file, v));
                    }
                }
                b"Tc" if n >= 1 => g.tc = num(&args, n - 1),
                b"Tw" if n >= 1 => g.tw = num(&args, n - 1),
                b"Tz" if n >= 1 => g.th = num(&args, n - 1) / 100.0,
                b"TL" if n >= 1 => g.tl = num(&args, n - 1),
                b"Ts" if n >= 1 => g.rise = num(&args, n - 1),
                b"Td" | b"TD" if n >= 2 => {
                    let (x, y) = (num(&args, n - 2), num(&args, n - 1));
                    if op == b"TD" {
                        g.tl = -y;
                    }
                    tlm = M::translate(x, y).times(tlm);
                    tm = tlm;
                }
                b"Tm" if n >= 6 => {
                    tlm = six(&args, n);
                    tm = tlm;
                }
                b"T*" => {
                    tlm = M::translate(0.0, -g.tl).times(tlm);
                    tm = tlm;
                }
                b"Tj" | b"'" | b"\"" => {
                    if op == b"\"" && n >= 3 {
                        g.tw = num(&args, n - 3);
                        g.tc = num(&args, n - 2);
                    }
                    if op != b"Tj" {
                        tlm = M::translate(0.0, -g.tl).times(tlm);
                        tm = tlm;
                    }
                    if let Some(Tok::Str(b, _)) = args.last() {
                        let b = b.clone();
                        self.show(&b, &g, &mut tm);
                    }
                }
                b"TJ" => {
                    if let Some(Tok::Array(l)) = args.pop() {
                        for piece in &l {
                            match piece {
                                Tok::Str(b, _) => self.show(b, &g, &mut tm),
                                Tok::Num(k) => {
                                    let tx = -k / 1000.0 * g.size * g.th;
                                    tm = M::translate(tx, 0.0).times(tm);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                b"Do" if depth < FORM_DEPTH => {
                    if let Some(Tok::Name(form)) = args.last()
                        && let Some(Value::Stream(sd, raw)) = self.file.resolve(get(&xobjects, form))
                        && name(get(&sd, b"Subtype")) == Some(b"Form")
                        && let Some(x) = decode(&sd, &raw)
                    {
                        let matrix = match self.file.resolve(get(&sd, b"Matrix")) {
                            Some(Value::Array(l)) if l.len() == 6 => {
                                let v: Vec<f32> = l.iter().map(|v| number(v).unwrap_or(0.0)).collect();
                                M([v[0], v[1], v[2], v[3], v[4], v[5]])
                            }
                            _ => IDENTITY,
                        };
                        let own = self.file.dict_of(get(&sd, b"Resources")).unwrap_or_else(|| resources.clone());
                        self.stream(&x, &own, matrix.times(g.ctm), depth + 1);
                    }
                }
                _ => {}
            }
            args.clear();
        }
    }

    /// Puts the letters of a string and moves the text matrix on.
    fn show(&mut self, bytes: &[u8], g: &TextState, tm: &mut M) {
        let Some(font) = g.font.clone() else {
            return;
        };
        let step = if font.two_bytes { 2 } else { 1 };
        for chunk in bytes.chunks(step) {
            let code = chunk.iter().fold(0u32, |a, x| (a << 8) | *x as u32);
            let w0 = font.width(code) / 1000.0;
            let word_space = if step == 1 && code == 32 { g.tw } else { 0.0 };
            let trm = M([g.size * g.th, 0.0, 0.0, g.size, 0.0, g.rise]).times(*tm).times(g.ctm);
            if let Some(letters) = font.letters(code) {
                // the glyph's box: its width, and from a little below the baseline to well above
                // it, which is where letters fall
                let corners = [trm.point(0.0, -0.22), trm.point(w0, -0.22), trm.point(0.0, 0.85), trm.point(w0, 0.85)];
                let x0 = corners.iter().map(|p| p.0).fold(f32::MAX, f32::min);
                let x1 = corners.iter().map(|p| p.0).fold(f32::MIN, f32::max);
                let y0 = corners.iter().map(|p| p.1).fold(f32::MAX, f32::min);
                let y1 = corners.iter().map(|p| p.1).fold(f32::MIN, f32::max);
                let base = trm.point(0.0, 0.0).1;
                let size = (y1 - y0).abs().max(0.1);
                self.put(&letters, x0, x1, base, size);
            }
            let tx = (w0 * g.size + g.tc + word_space) * g.th;
            *tm = M::translate(tx, 0.0).times(*tm);
        }
    }

    fn put(&mut self, letters: &str, x0: f32, x1: f32, base: f32, size: f32) {
        if let Some((x_end, y_base, s)) = self.last {
            let other_line = (base - y_base).abs() > 0.5 * s.min(size);
            let gap = x0 - x_end > 0.2 * size;
            let already = self.text.ends_with(char::is_whitespace);
            let starts = letters.starts_with(char::is_whitespace);
            if (other_line || gap) && !already && !starts {
                self.text.push(if other_line { '\n' } else { ' ' });
            }
        }
        self.text.extend(letters.chars().filter(|c| *c != '\0'));
        self.last = Some((x1, base, size));
    }
}
