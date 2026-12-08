//! Plain text and RTF: one part per line, so a hit says which line it is on.

use super::{NoText, Part, Place};

/// How far into a file a NUL byte is looked for: a NUL there means a binary file (a picture, a
/// program), not text, and searching it would only find noise.
const SNIFF: usize = 64 * 1024;

/// One byte in Windows-1252, the code page that old text files from Windows are mostly in. The
/// five unused bytes (0x81, 0x8D, 0x8F, 0x90, 0x9D) give None.
pub(super) fn cp1252(b: u8) -> Option<char> {
    const HIGH: [u16; 32] = [
        0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C,
        0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
    ];
    match b {
        0x80..=0x9F => char::from_u32(HIGH[(b - 0x80) as usize] as u32).filter(|c| *c != '\0'),
        _ => Some(b as char),
    }
}

/// The text of a file: UTF-8 (with or without BOM), UTF-16 with a BOM, otherwise Windows-1252.
/// None for a binary file.
pub(super) fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    // the BOMs first: UTF-16 text is full of NUL bytes and is still text
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return Some(utf16(rest, true));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return Some(utf16(rest, false));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if bytes[..bytes.len().min(SNIFF)].contains(&0) {
        return None;
    }
    Some(match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        // Not UTF-8: an old ANSI file. Windows-1252 rather than the user's code page because this
        // module is pure Rust; for the letters of a search (a-z, accents of Western languages) it
        // reads the same.
        Err(_) => bytes.iter().map(|&b| cp1252(b).unwrap_or('\u{FFFD}')).collect(),
    })
}

/// One part per line that has something on it; blank lines give none, so a big file with many
/// empty lines does not cost a string for each.
pub(super) fn line_parts(text: &str) -> Vec<Part> {
    text.split('\n')
        .enumerate()
        .filter(|(_, l)| l.chars().any(|c| !c.is_whitespace()))
        .map(|(i, l)| Part { place: Place::Line(i as u32 + 1), text: l.strip_suffix('\r').unwrap_or(l).to_string() })
        .collect()
}

pub(super) fn parts(bytes: &[u8]) -> Result<Vec<Part>, NoText> {
    let text = decode(bytes).ok_or(NoText::Unsupported)?;
    Ok(line_parts(&text))
}

/// RTF with its control words stripped, crudely: what is left is the text with `\par` as line
/// breaks. Groups that hold no text the reader sees (font and colour tables, pictures, `{\*...}`
/// destinations) are dropped whole. Line numbers are then those of the paragraphs, not of the
/// RTF source (whose lines mean nothing to the user).
pub(super) fn rtf_parts(bytes: &[u8]) -> Result<Vec<Part>, NoText> {
    if !bytes.starts_with(b"{\\rtf") {
        return Err(NoText::Unreadable);
    }
    Ok(line_parts(&strip_rtf(bytes)))
}

fn strip_rtf(b: &[u8]) -> String {
    const SKIPPED: [&[u8]; 9] = [b"fonttbl", b"colortbl", b"stylesheet", b"info", b"pict", b"listtable", b"listoverridetable", b"themedata", b"datastore"];
    let mut out = String::new();
    // per open group: whether its text is skipped
    let mut groups: Vec<bool> = Vec::new();
    let mut skip = false;
    // after \uN, how many replacement characters to drop (\ucN, 1 by default)
    let mut uc = 1usize;
    let mut drop_next = 0usize;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'{' => {
                if groups.len() < 4096 {
                    groups.push(skip);
                }
                // `{\*\destination ...}` is something a reader that does not know it skips
                if b[i + 1..].starts_with(b"\\*") {
                    skip = true;
                }
                i += 1;
            }
            b'}' => {
                skip = groups.pop().unwrap_or(false);
                i += 1;
            }
            b'\\' => {
                i += 1;
                let Some(&n) = b.get(i) else { break };
                if n.is_ascii_alphabetic() {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = &b[start..i];
                    let pstart = i;
                    if i < b.len() && b[i] == b'-' {
                        i += 1;
                    }
                    while i < b.len() && b[i].is_ascii_digit() && i - pstart < 10 {
                        i += 1;
                    }
                    let param: Option<i32> = std::str::from_utf8(&b[pstart..i]).ok().and_then(|s| s.parse().ok());
                    // the one space after a control word belongs to it
                    if b.get(i) == Some(&b' ') {
                        i += 1;
                    }
                    if SKIPPED.contains(&word) {
                        skip = true;
                        continue;
                    }
                    if skip {
                        continue;
                    }
                    match word {
                        b"par" | b"line" | b"row" | b"sect" | b"page" => out.push('\n'),
                        b"tab" | b"cell" => out.push('\t'),
                        b"uc" => uc = param.unwrap_or(1).clamp(0, 8) as usize,
                        b"u" => {
                            if let Some(p) = param {
                                // negative for code points above 32767, written as signed 16 bits
                                let cp = if p < 0 { (p + 65536) as u32 } else { p as u32 };
                                out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                drop_next = uc;
                            }
                        }
                        _ => {}
                    }
                } else if n == b'\'' {
                    let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                    i += 3;
                    if !skip {
                        if drop_next > 0 {
                            drop_next -= 1;
                        } else if let Some(h) = hex {
                            out.push(cp1252(h).unwrap_or('\u{FFFD}'));
                        }
                    }
                } else {
                    // `\\`, `\{`, `\}` are the characters; `\~` a no-break space; others ignored
                    i += 1;
                    if !skip {
                        match n {
                            b'\\' | b'{' | b'}' => out.push(n as char),
                            b'~' => out.push(' '),
                            b'\n' | b'\r' => out.push('\n'),
                            _ => {}
                        }
                    }
                }
            }
            b'\r' | b'\n' => i += 1,
            _ => {
                i += 1;
                if skip {
                    continue;
                }
                if drop_next > 0 {
                    drop_next -= 1;
                    continue;
                }
                out.push(if c < 0x80 { c as char } else { cp1252(c).unwrap_or('\u{FFFD}') });
            }
        }
    }
    out
}
