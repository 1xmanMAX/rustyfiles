//! The PDF object reader under [`super::pdf`]: just enough of the file syntax to reach the pages
//! and their content streams. Ported from PinDesk's own reader (`pindesk-pdf/src/union.rs`, same
//! author), minus everything that writes or joins PDFs.
//!
//! Why not pdfium or lopdf: Windows.Data.Pdf only draws (it cannot tell what text is on a page),
//! and a PDF library is megabytes of binary for a search box. This reads both kinds of index (the
//! classic `xref` table and the PDF 1.5 index stream), object streams and Flate with the PNG
//! predictor, and nothing more. A file whose index is broken is still read: the objects are found
//! by walking the file, the way every PDF reader treats a patched file.
//!
//! Everything works on bytes, never on text: binary streams sit between the objects. Every loop
//! and every allocation that a file controls has a cap, because this runs on whatever PDF lies in
//! a folder and must never panic or run away on a broken one.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::rc::Rc;

/// Cap on the items of one array or dictionary: more is a broken file.
const MAX_ITEMS: usize = 200_000;

/// Cap on the pages walked in the page tree, in case a broken PDF points at itself forever.
const MAX_PAGES: usize = 200_000;

/// Cap on what one stream may inflate to: a 200 MB file of zlib bombs must not take the memory.
pub(super) const MAX_DECODED: u64 = 256 << 20;

/// A value of the PDF syntax. Numbers, strings and names are kept as written in the file.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Null,
    Bool(bool),
    Number(Vec<u8>),
    /// Without the slash.
    Name(Vec<u8>),
    /// With its delimiters, `(...)` or `<...>`.
    Str(Vec<u8>),
    Array(Vec<Value>),
    Dict(Dict),
    Ref(u32, u16),
    /// The dictionary and the raw (still compressed) data.
    Stream(Dict, Vec<u8>),
}

pub(super) type Dict = Vec<(Vec<u8>, Value)>;

pub(super) fn get<'a>(d: &'a Dict, key: &[u8]) -> Option<&'a Value> {
    d.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub(super) fn integer(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Number(t)) => std::str::from_utf8(t).ok()?.split('.').next()?.parse().ok(),
        _ => None,
    }
}

pub(super) fn number(v: &Value) -> Option<f32> {
    match v {
        Value::Number(t) => std::str::from_utf8(t).ok()?.parse().ok(),
        _ => None,
    }
}

pub(super) fn name(v: Option<&Value>) -> Option<&[u8]> {
    match v {
        Some(Value::Name(n)) => Some(n),
        _ => None,
    }
}

pub(super) fn is_white(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

pub(super) fn is_delimiter(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= b.len() {
        return None;
    }
    b[from..].windows(needle.len()).position(|w| w == needle).map(|i| from + i)
}

fn parse_num<T: std::str::FromStr>(t: &[u8]) -> Option<T> {
    std::str::from_utf8(t).ok()?.parse().ok()
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn skip_white(&mut self) {
        while self.pos < self.b.len() {
            let c = self.b[self.pos];
            if is_white(c) {
                self.pos += 1;
            } else if c == b'%' {
                // a comment runs to the end of the line
                while self.pos < self.b.len() && !matches!(self.b[self.pos], b'\n' | b'\r') {
                    self.pos += 1;
                }
            } else {
                return;
            }
        }
    }

    fn rest(&self) -> &'a [u8] {
        &self.b[self.pos.min(self.b.len())..]
    }

    fn keyword(&mut self, k: &[u8]) -> bool {
        self.skip_white();
        if !self.rest().starts_with(k) {
            return false;
        }
        let after = self.pos + k.len();
        // "R" must not be the start of "Rotate"
        if after < self.b.len() && !is_white(self.b[after]) && !is_delimiter(self.b[after]) {
            return false;
        }
        self.pos = after;
        true
    }

    /// A number as written, and whether it had a decimal point.
    fn raw_number(&mut self) -> Option<(&'a [u8], bool)> {
        self.skip_white();
        let start = self.pos;
        if self.pos < self.b.len() && matches!(self.b[self.pos], b'+' | b'-') {
            self.pos += 1;
        }
        let mut digits = 0;
        let mut point = false;
        while self.pos < self.b.len() {
            match self.b[self.pos] {
                b'0'..=b'9' => digits += 1,
                b'.' if !point => point = true,
                _ => break,
            }
            self.pos += 1;
        }
        if digits == 0 {
            self.pos = start;
            return None;
        }
        Some((&self.b[start..self.pos], point))
    }

    /// One whole value. `file` is only needed for a stream whose length is a reference.
    fn value(&mut self, file: Option<&PdfFile>, depth: u32) -> Option<Value> {
        if depth > 256 {
            return None;
        }
        self.skip_white();
        let c = *self.b.get(self.pos)?;
        match c {
            b'<' if self.b.get(self.pos + 1) == Some(&b'<') => self.dict_or_stream(file, depth),
            b'<' => {
                let end = find(self.b, self.pos, b">")? + 1;
                let v = Value::Str(self.b[self.pos..end].to_vec());
                self.pos = end;
                Some(v)
            }
            b'(' => {
                let start = self.pos;
                self.pos += 1;
                let mut level = 1;
                while self.pos < self.b.len() && level > 0 {
                    match self.b[self.pos] {
                        b'\\' => self.pos += 1,
                        b'(' => level += 1,
                        b')' => level -= 1,
                        _ => {}
                    }
                    self.pos += 1;
                }
                Some(Value::Str(self.b[start..self.pos.min(self.b.len())].to_vec()))
            }
            b'[' => {
                self.pos += 1;
                let mut v = Vec::new();
                loop {
                    self.skip_white();
                    match self.b.get(self.pos) {
                        None => break,
                        Some(b']') => {
                            self.pos += 1;
                            break;
                        }
                        _ => {}
                    }
                    v.push(self.value(file, depth + 1)?);
                    if v.len() > MAX_ITEMS {
                        return None;
                    }
                }
                Some(Value::Array(v))
            }
            b'/' => {
                self.pos += 1;
                let start = self.pos;
                while self.pos < self.b.len() && !is_white(self.b[self.pos]) && !is_delimiter(self.b[self.pos]) {
                    self.pos += 1;
                }
                Some(Value::Name(self.b[start..self.pos].to_vec()))
            }
            b']' | b'>' | b')' | b'}' => None,
            _ => {
                if self.keyword(b"true") {
                    return Some(Value::Bool(true));
                }
                if self.keyword(b"false") {
                    return Some(Value::Bool(false));
                }
                if self.keyword(b"null") {
                    return Some(Value::Null);
                }
                let (text, point) = self.raw_number()?;
                if !point {
                    // `12 0 R` is a reference; `12 0` alone, two numbers
                    let saved = self.pos;
                    if let Some((generation, false)) = self.raw_number()
                        && self.keyword(b"R")
                        && let (Some(n), Some(g)) = (parse_num(text), parse_num(generation))
                    {
                        return Some(Value::Ref(n, g));
                    }
                    self.pos = saved;
                }
                Some(Value::Number(text.to_vec()))
            }
        }
    }

    fn dict_or_stream(&mut self, file: Option<&PdfFile>, depth: u32) -> Option<Value> {
        self.pos += 2;
        let mut d: Dict = Vec::new();
        loop {
            self.skip_white();
            if self.rest().starts_with(b">>") {
                self.pos += 2;
                break;
            }
            let Value::Name(k) = self.value(file, depth + 1)? else {
                return None;
            };
            let v = self.value(file, depth + 1)?;
            d.push((k, v));
            if d.len() > MAX_ITEMS {
                return None;
            }
        }
        let saved = self.pos;
        if !self.keyword(b"stream") {
            self.pos = saved;
            return Some(Value::Dict(d));
        }
        // after `stream` comes a line feed (or CR LF), then the data
        if self.b.get(self.pos) == Some(&b'\r') {
            self.pos += 1;
        }
        if self.b.get(self.pos) == Some(&b'\n') {
            self.pos += 1;
        }
        let start = self.pos;
        let declared = match get(&d, b"Length") {
            Some(Value::Ref(n, _)) => file.and_then(|a| integer(a.object(*n).as_ref())),
            v => integer(v),
        };
        // The declared length is not trusted blindly: patched files lie about it. It counts only
        // when `endstream` really follows.
        let declared_end = declared.and_then(|l| usize::try_from(l).ok()).and_then(|l| start.checked_add(l)).filter(|&end| {
            if end > self.b.len() {
                return false;
            }
            let mut i = end;
            while i < self.b.len() && is_white(self.b[i]) && i < end + 4 {
                i += 1;
            }
            self.b[i..].starts_with(b"endstream")
        });
        let end = match declared_end {
            Some(end) => end,
            None => {
                let f = find(self.b, start, b"endstream")?;
                // without the line break before `endstream`
                let mut f2 = f;
                if f2 > start && self.b[f2 - 1] == b'\n' {
                    f2 -= 1;
                }
                if f2 > start && self.b[f2 - 1] == b'\r' {
                    f2 -= 1;
                }
                f2
            }
        };
        let data = self.b[start..end].to_vec();
        self.pos = end;
        self.keyword(b"endstream");
        Some(Value::Stream(d, data))
    }
}

/// Where an object is.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// At this offset of the file; 0 means a free (deleted) object.
    Direct(usize),
    /// Inside object stream `n`, at index `i`.
    InStream(u32, u32),
}

/// An object stream already inflated: its data, where the first object starts, and the table of
/// (number, offset).
type ObjectStream = Rc<(Vec<u8>, usize, Vec<(u32, usize)>)>;

/// The hash of object numbers. The default (SipHash) is for keys an attacker picks against a
/// server; here they are object numbers, and PinDesk measured half of the time of reading the
/// index of a 358 000-object PDF going into hashing. This is splitmix64's finalizer.
#[derive(Default, Clone, Copy)]
struct NumberHash(u64);

impl std::hash::Hasher for NumberHash {
    fn finish(&self) -> u64 {
        let mut z = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 << 8) | u64::from(b);
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = u64::from(n);
    }
}

type ByNumber<V> = HashMap<u32, V, std::hash::BuildHasherDefault<NumberHash>>;

/// A PDF read just enough to fetch its objects.
pub(super) struct PdfFile<'a> {
    b: &'a [u8],
    places: ByNumber<Place>,
    /// The newest trailer (or the dictionary of the newest index stream).
    trailer: Dict,
    streams: RefCell<ByNumber<ObjectStream>>,
}

impl<'a> PdfFile<'a> {
    pub(super) fn read(b: &'a [u8]) -> Option<PdfFile<'a>> {
        // the header may sit after a little junk, but not far in
        find(&b[..b.len().min(1029)], 0, b"%PDF-")?;
        let mut a = PdfFile { b, places: ByNumber::default(), trailer: Vec::new(), streams: Default::default() };
        let indexed = a.read_indexes().is_some();
        // an encrypted file says so in its trailer; its catalog may sit in an encrypted object
        // stream that cannot be read, and that must still come out as encrypted, not broken
        if indexed && a.encrypted() {
            return Some(a);
        }
        if !indexed || a.root().is_none() {
            // A broken index is not the end: the objects are still written there and can be found
            // by walking the file.
            a.rebuild()?;
        }
        Some(a)
    }

    fn read_indexes(&mut self) -> Option<()> {
        let sx = self.b.windows(9).rposition(|w| w == b"startxref")?;
        let mut l = Reader { b: self.b, pos: sx + 9 };
        let (t, _) = l.raw_number()?;
        let start: usize = parse_num(t)?;
        let mut queue = vec![start];
        let mut seen = HashSet::new();
        let mut first = true;
        while let Some(off) = queue.pop() {
            if off >= self.b.len() || !seen.insert(off) || seen.len() > 512 {
                continue;
            }
            let mut l = Reader { b: self.b, pos: off };
            l.skip_white();
            let trailer = if l.rest().starts_with(b"xref") {
                l.pos += 4;
                self.classic_table(&mut l)?;
                if !l.keyword(b"trailer") {
                    return None;
                }
                let Value::Dict(d) = l.value(None, 0)? else {
                    return None;
                };
                d
            } else {
                let (_, Value::Stream(d, data)) = self.object_at(off, None)? else {
                    return None;
                };
                self.index_stream(&d, &data)?;
                d
            };
            if first {
                self.trailer = trailer.clone();
                first = false;
            }
            // the older ones afterwards: what is already set (newer) wins
            if let Some(p) = integer(get(&trailer, b"Prev")).and_then(|p| usize::try_from(p).ok()) {
                queue.push(p);
            }
            if let Some(p) = integer(get(&trailer, b"XRefStm")).and_then(|p| usize::try_from(p).ok()) {
                queue.push(p);
            }
        }
        Some(())
    }

    fn classic_table(&mut self, l: &mut Reader) -> Option<()> {
        loop {
            let saved = l.pos;
            let (Some((from, false)), Some((count, false))) = (l.raw_number(), l.raw_number()) else {
                l.pos = saved;
                return Some(());
            };
            let from: u32 = parse_num(from)?;
            let count: u32 = parse_num(count)?;
            for i in 0..count {
                let (off, _) = l.raw_number()?;
                let (_gen, _) = l.raw_number()?;
                l.skip_white();
                let mark = *self.b.get(l.pos)?;
                l.pos += 1;
                let n = from.wrapping_add(i);
                if mark == b'n' && !self.places.contains_key(&n) {
                    let off: usize = parse_num(off)?;
                    if off > 0 {
                        self.places.insert(n, Place::Direct(off));
                    }
                } else if mark == b'f' {
                    // free in this revision: an older one does not bring it back
                    self.places.entry(n).or_insert(Place::Direct(0));
                }
            }
        }
    }

    fn index_stream(&mut self, d: &Dict, data: &[u8]) -> Option<()> {
        let data = decode(d, data)?;
        let w: Vec<usize> = match get(d, b"W") {
            Some(Value::Array(l)) => l.iter().map(|v| integer(Some(v)).unwrap_or(0).clamp(0, 8) as usize).collect(),
            _ => return None,
        };
        if w.len() < 3 {
            return None;
        }
        let size = integer(get(d, b"Size")).unwrap_or(0);
        // room for all at once (capped: `/Size` is written by whoever made the PDF)
        self.places.reserve((size.clamp(0, 4_000_000) as usize).saturating_sub(self.places.len()));
        let ranges: Vec<(i64, i64)> = match get(d, b"Index") {
            Some(Value::Array(l)) => l.chunks(2).filter_map(|p| Some((integer(p.first())?, integer(p.get(1))?))).collect(),
            _ => vec![(0, size)],
        };
        let step = w[0] + w[1] + w[2];
        if step == 0 {
            return None;
        }
        let field = |row: &[u8], from: usize, width: usize| -> u64 { row[from..from + width].iter().fold(0u64, |acc, &b| (acc << 8) | b as u64) };
        let mut rows = data.chunks_exact(step);
        for (from, count) in ranges {
            for i in 0..count.max(0) {
                let Some(r) = rows.next() else {
                    return Some(());
                };
                let kind = if w[0] == 0 { 1 } else { field(r, 0, w[0]) };
                let b = field(r, w[0], w[1]);
                let c = field(r, w[0] + w[1], w[2]);
                let n = from.wrapping_add(i) as u32;
                let place = match kind {
                    0 => Place::Direct(0),
                    1 => Place::Direct(b as usize),
                    2 => Place::InStream(b as u32, c as u32),
                    _ => continue,
                };
                // what a newer index already set wins
                self.places.entry(n).or_insert(place);
            }
        }
        Some(())
    }

    /// Walks the file looking for `N G obj` when the index is no use.
    fn rebuild(&mut self) -> Option<()> {
        self.places.clear();
        let mut i = 0;
        while let Some(j) = find(self.b, i, b"obj") {
            i = j + 3;
            // backwards: "number white generation white obj"
            let mut k = j;
            while k > 0 && is_white(self.b[k - 1]) {
                k -= 1;
            }
            let end_gen = k;
            while k > 0 && self.b[k - 1].is_ascii_digit() {
                k -= 1;
            }
            if k == end_gen {
                continue;
            }
            while k > 0 && is_white(self.b[k - 1]) {
                k -= 1;
            }
            let end_num = k;
            while k > 0 && self.b[k - 1].is_ascii_digit() {
                k -= 1;
            }
            if k == end_num {
                continue;
            }
            if let Some(n) = parse_num::<u32>(&self.b[k..end_num]) {
                self.places.insert(n, Place::Direct(k));
            }
        }
        // the trailer: the last one there is, or the catalog if there is none
        if let Some(t) = self.b.windows(7).rposition(|w| w == b"trailer") {
            let mut l = Reader { b: self.b, pos: t + 7 };
            if let Some(Value::Dict(d)) = l.value(None, 0) {
                self.trailer = d;
            }
        }
        if self.root().is_none() {
            let catalog = self.places.keys().copied().find(
                |n| matches!(self.object(*n), Some(Value::Dict(d)) if get(&d, b"Type") == Some(&Value::Name(b"Catalog".to_vec()))),
            )?;
            self.trailer.retain(|(k, _)| k != b"Root");
            self.trailer.push((b"Root".to_vec(), Value::Ref(catalog, 0)));
        }
        Some(())
    }

    /// Reads `N G obj <value>` at `off`.
    fn object_at(&self, off: usize, file: Option<&PdfFile>) -> Option<(u32, Value)> {
        let mut l = Reader { b: self.b, pos: off };
        let (n, _) = l.raw_number()?;
        let (_g, _) = l.raw_number()?;
        if !l.keyword(b"obj") {
            return None;
        }
        let v = l.value(file, 0)?;
        Some((parse_num(n)?, v))
    }

    pub(super) fn object(&self, n: u32) -> Option<Value> {
        match *self.places.get(&n)? {
            Place::Direct(0) => None,
            Place::Direct(off) => self.object_at(off, Some(self)).map(|(_, v)| v),
            Place::InStream(s, i) => {
                let stream = self.object_stream(s)?;
                let (data, first, table) = &*stream;
                let (_, rel) = *table.get(i as usize)?;
                let mut l = Reader { b: data, pos: first.saturating_add(rel) };
                l.value(None, 0)
            }
        }
    }

    fn object_stream(&self, s: u32) -> Option<ObjectStream> {
        if let Some(f) = self.streams.borrow().get(&s) {
            return Some(f.clone());
        }
        let Place::Direct(off) = *self.places.get(&s)? else {
            return None;
        };
        let (_, Value::Stream(d, raw)) = self.object_at(off, Some(self))? else {
            return None;
        };
        let data = decode(&d, &raw)?;
        let count = usize::try_from(integer(get(&d, b"N"))?).ok()?;
        let first = usize::try_from(integer(get(&d, b"First"))?).ok()?;
        let mut l = Reader { b: &data, pos: 0 };
        let mut table = Vec::with_capacity(count.min(MAX_ITEMS));
        for _ in 0..count.min(MAX_ITEMS) {
            let (n, _) = l.raw_number()?;
            let (o, _) = l.raw_number()?;
            table.push((parse_num(n)?, parse_num(o)?));
        }
        let f = Rc::new((data, first, table));
        self.streams.borrow_mut().insert(s, f.clone());
        Some(f)
    }

    pub(super) fn resolve(&self, v: Option<&Value>) -> Option<Value> {
        match v? {
            Value::Ref(n, _) => self.object(*n),
            other => Some(other.clone()),
        }
    }

    pub(super) fn dict_of(&self, v: Option<&Value>) -> Option<Dict> {
        match self.resolve(v)? {
            Value::Dict(d) | Value::Stream(d, _) => Some(d),
            _ => None,
        }
    }

    fn root(&self) -> Option<Dict> {
        self.dict_of(get(&self.trailer, b"Root"))
    }

    pub(super) fn encrypted(&self) -> bool {
        get(&self.trailer, b"Encrypt").is_some()
    }

    /// The object numbers of the pages, in order.
    pub(super) fn pages(&self) -> Vec<u32> {
        let mut out = Vec::new();
        let Some(root) = self.root() else {
            return out;
        };
        let Some(Value::Ref(n, _)) = get(&root, b"Pages") else {
            return out;
        };
        let mut stack = vec![*n];
        let mut seen = HashSet::new();
        while let Some(n) = stack.pop() {
            if !seen.insert(n) || seen.len() > MAX_PAGES {
                continue;
            }
            let Some(d) = self.dict_of(Some(&Value::Ref(n, 0))) else {
                continue;
            };
            match self.resolve(get(&d, b"Kids")) {
                Some(Value::Array(kids)) => {
                    // reversed onto the stack, to come out in order
                    for k in kids.iter().rev() {
                        if let Value::Ref(k, _) = k {
                            stack.push(*k);
                        }
                    }
                }
                _ => out.push(n),
            }
        }
        out
    }
}

/// The data of a stream without its filters: Flate (with or without the PNG predictor), and the
/// two text encodings that sit in front of it in files from ReportLab and PostScript converters
/// (ASCII85, ASCIIHex). That is what indexes, object streams and nearly every content stream
/// carry; any other filter (pictures: DCT, JBIG2...) gives None, and that stream is skipped.
pub(super) fn decode(d: &Dict, data: &[u8]) -> Option<Vec<u8>> {
    let filters: Vec<&[u8]> = match get(d, b"Filter") {
        None => Vec::new(),
        Some(Value::Name(n)) => vec![n],
        Some(Value::Array(l)) => l.iter().filter_map(|v| name(Some(v))).collect(),
        _ => return None,
    };
    let mut out = data.to_vec();
    for f in filters {
        match f {
            b"ASCII85Decode" | b"A85" => {
                out = ascii85(&out);
                continue;
            }
            b"ASCIIHexDecode" | b"AHx" => {
                out = ascii_hex(&out);
                continue;
            }
            b"FlateDecode" | b"Fl" => {}
            _ => return None,
        }
        let mut z = flate2::read::ZlibDecoder::new(&out[..]).take(MAX_DECODED);
        let mut inflated = Vec::new();
        // a stream cut short at the end still gives what it held: accepted if something came out
        if z.read_to_end(&mut inflated).is_err() && inflated.is_empty() {
            return None;
        }
        out = inflated;
    }
    let params = match get(d, b"DecodeParms") {
        Some(Value::Dict(p)) => Some(p),
        Some(Value::Array(l)) => l.iter().find_map(|v| match v {
            Value::Dict(p) => Some(p),
            _ => None,
        }),
        _ => None,
    };
    if let Some(p) = params {
        let predictor = integer(get(p, b"Predictor")).unwrap_or(1);
        if predictor >= 10 {
            let columns = integer(get(p, b"Columns")).unwrap_or(1).clamp(1, 1 << 20) as usize;
            out = undo_png(&out, columns)?;
        } else if predictor != 1 {
            return None;
        }
    }
    Some(out)
}

/// ASCII85 (`<~ ... ~>`): five characters for four bytes, `z` for four zeros; a short last group
/// gives one byte less than its characters. Anything outside the alphabet is skipped.
fn ascii85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 4 / 5);
    let data = data.strip_prefix(b"<~").unwrap_or(data);
    let mut group = [0u8; 5];
    let mut n = 0;
    for &c in data {
        match c {
            b'~' => break,
            b'z' if n == 0 => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                group[n] = c - b'!';
                n += 1;
                if n == 5 {
                    let v = group.iter().fold(0u64, |a, &g| a * 85 + g as u64) as u32;
                    out.extend_from_slice(&v.to_be_bytes());
                    n = 0;
                }
            }
            _ => {}
        }
    }
    if n > 1 {
        for g in group.iter_mut().skip(n) {
            *g = 84;
        }
        let v = group.iter().fold(0u64, |a, &g| a * 85 + g as u64) as u32;
        out.extend_from_slice(&v.to_be_bytes()[..n - 1]);
    }
    out
}

/// ASCIIHex: two hex digits a byte up to `>`, whitespace ignored, an odd last digit padded with 0.
fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = data.iter().take_while(|&&c| c != b'>').filter_map(|&c| (c as char).to_digit(16).map(|d| d as u8)).collect();
    digits.chunks(2).map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0)).collect()
}

/// The PNG predictor of index streams: each row starts with its type. Undone in place on the
/// output (the row above is the previous row of the output), without copying each row.
pub(super) fn undo_png(data: &[u8], columns: usize) -> Option<Vec<u8>> {
    let row = columns + 1;
    let rows = data.len() / row;
    let mut out = Vec::with_capacity(rows * columns);
    for (k, f) in data.chunks_exact(row).enumerate() {
        let kind = f[0];
        let start = k * columns;
        out.extend_from_slice(&f[1..]);
        let (above_all, this) = out.split_at_mut(start);
        match kind {
            0 => continue,
            1 => {
                for i in 1..columns {
                    this[i] = this[i].wrapping_add(this[i - 1]);
                }
                continue;
            }
            2 => {
                if k > 0 {
                    let above = &above_all[start - columns..];
                    for (x, s) in this.iter_mut().zip(above) {
                        *x = x.wrapping_add(*s);
                    }
                }
                continue;
            }
            _ => {}
        }
        for i in 0..columns {
            let left = if i > 0 { out[start + i - 1] } else { 0 };
            let up = if k > 0 { out[start - columns + i] } else { 0 };
            let up_left = if k > 0 && i > 0 { out[start - columns + i - 1] } else { 0 };
            let cur = out[start + i];
            out[start + i] = match kind {
                3 => cur.wrapping_add(((left as u16 + up as u16) / 2) as u8),
                4 => {
                    let p = left as i16 + up as i16 - up_left as i16;
                    let (pa, pb, pc) = ((p - left as i16).abs(), (p - up as i16).abs(), (p - up_left as i16).abs());
                    let pred = if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up
                    } else {
                        up_left
                    };
                    cur.wrapping_add(pred)
                }
                _ => return None,
            };
        }
    }
    Some(out)
}
