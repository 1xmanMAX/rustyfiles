use std::io::Write;

use super::*;

fn part(place: Place, text: &str) -> Part {
    Part { place, text: text.to_string() }
}

fn hits(text: &str, q: &str) -> Vec<Hit> {
    find_in(&[part(Place::Page(1), text)], q, 50)
}

/// The three pieces of a hit as the popup shows them.
fn row(h: &Hit) -> String {
    format!("{}[{}]{}", h.before, h.matched, h.after)
}

#[test]
fn case_and_accents_are_ignored_both_ways() {
    let h = hits("Lo firmó José en la Página 3.", "jose");
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].matched, "José", "the document's own spelling comes back");
    assert_eq!(hits("Lo firmó José en la Página 3.", "PAGINA")[0].matched, "Página");
    assert_eq!(hits("Lo firmó Jose", "José")[0].matched, "Jose");
    // Turkish dotless and dotted i, German ß, a ligature from a PDF, decomposed accents
    assert_eq!(hits("IŞIK ve İstanbul", "isik")[0].matched, "IŞIK");
    assert_eq!(hits("IŞIK ve İstanbul", "istanbul")[0].matched, "İstanbul");
    assert_eq!(hits("Die Straße", "strasse")[0].matched, "Straße");
    assert_eq!(hits("de\u{FB01}ned", "defined")[0].matched, "de\u{FB01}ned");
    assert_eq!(hits("Jose\u{301} vino", "josé")[0].matched, "Jose\u{301}");
    // inside words too
    assert_eq!(hits("Maximiliano", "xim")[0].matched, "xim");
    // negative: a different letter is not an accent
    assert!(hits("Jase", "jose").is_empty());
}

#[test]
fn an_empty_query_finds_nothing_and_the_query_is_trimmed() {
    assert!(hits("algo", "").is_empty());
    assert!(hits("algo", "   \n").is_empty());
    assert_eq!(hits("un algo más", "  algo ").len(), 1);
    assert!(find_in(&[part(Place::Page(1), "algo")], "algo", 0).is_empty());
}

#[test]
fn context_is_four_words_each_side_with_an_ellipsis_where_text_goes_on() {
    let t = "Ayer el informe lo firmó Max Antony el martes por la tarde.";
    let h = &hits(t, "max")[0];
    assert_eq!(h.before, "…el informe lo firmó ");
    assert_eq!(h.matched, "Max");
    assert_eq!(h.after, " Antony el martes por…");
    // the page really starts and ends there: no ellipsis
    let h = &hits("firmó Max Antony", "max")[0];
    assert_eq!(row(h), "firmó [Max] Antony");
    let h = &hits("Max", "max")[0];
    assert_eq!(row(h), "[Max]");
    // a match inside a word: no space between the word's start and the match
    let h = &hits("el maximiliano vino", "xim")[0];
    assert_eq!(row(h), "el ma[xim]iliano vino");
}

#[test]
fn context_is_capped_at_forty_characters_cut_at_a_word() {
    let t = "palabrasuperlarga otrapalabralarga masymaspalabras justo antes FIN despues";
    let h = &hits(t, "fin")[0];
    assert!(h.before.chars().count() <= 41 + 1, "{h:?}");
    assert_eq!(h.before, "…masymaspalabras justo antes ");
    // one very long word keeps its end next to the match
    let url = format!("{}FIN", "x".repeat(100));
    let h = &hits(&url, "fin")[0];
    assert_eq!(h.before, format!("…{}", "x".repeat(40)));
    assert_eq!(h.after, "");
}

#[test]
fn whitespace_is_collapsed_and_a_phrase_matches_across_a_line_break() {
    let t = "primera línea con Max\n\tAntony   en la\n\nsegunda";
    let h = hits(t, "max antony");
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].matched, "Max Antony");
    assert_eq!(h[0].before, "primera línea con ");
    assert_eq!(h[0].after, " en la segunda");
    // any run of whitespace in the query too
    assert_eq!(hits(t, "max \t  antony").len(), 1);
    // negative: the words must be next to each other
    assert!(hits("Max y Antony", "max antony").is_empty());
}

#[test]
fn hits_come_in_order_each_its_own_and_at_most_max() {
    let parts = vec![part(Place::Page(1), "max uno max dos"), part(Place::Page(2), "nada"), part(Place::Page(3), "MAX tres")];
    let h = find_in(&parts, "max", 10);
    assert_eq!(h.iter().map(|h| h.place.clone()).collect::<Vec<_>>(), vec![Place::Page(1), Place::Page(1), Place::Page(3)]);
    assert_eq!(h[1].before, "max uno ");
    assert_eq!(find_in(&parts, "max", 2).len(), 2);
    // overlapping matches count once each, not twice
    assert_eq!(hits("aaaa", "aa").len(), 2);
}

#[test]
fn text_files_give_line_numbers_and_context_from_that_line_only() {
    let parts = text::parts(b"primera\r\n\nla segunda con Max\nMax otra vez\n").unwrap();
    assert_eq!(parts.len(), 3, "blank lines give no part");
    let h = find_in(&parts, "max", 10);
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].place, Place::Line(3));
    assert_eq!(row(&h[0]), "la segunda con [Max]");
    assert_eq!(h[1].place, Place::Line(4));
    assert_eq!(row(&h[1]), "[Max] otra vez");
}

#[test]
fn text_encodings_and_binary_files() {
    // UTF-16 with BOM is text even though it is full of NULs
    let mut b = vec![0xFF, 0xFE];
    for u in "Hola José".encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(find_in(&text::parts(&b).unwrap(), "jose", 5)[0].matched, "José");
    // Windows-1252
    let p = text::parts(b"Jos\xe9 \x80 50").unwrap();
    assert_eq!(p[0].text, "José € 50");
    // UTF-8 with BOM
    assert_eq!(text::parts("\u{FEFF}año".as_bytes()).unwrap()[0].text, "año");
    // a NUL in the head: binary
    assert_eq!(text::parts(b"MZ\0\0\x90text"), Err(NoText::Unsupported));
}

#[test]
fn rtf_is_stripped_to_its_text() {
    let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\colortbl;\red0\green0\blue0;}{\*\generator Riched20;}\f0\fs22 Hola Jos\'e9,\par el informe lo firm\u243? \b Max\b0  Antony.\par}";
    let parts = text::rtf_parts(rtf).unwrap();
    assert_eq!(parts.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), vec!["Hola José,", "el informe lo firmó Max Antony."]);
    let h = find_in(&parts, "max antony", 5);
    assert_eq!((h[0].place.clone(), h[0].matched.as_str()), (Place::Line(2), "Max Antony"));
    assert!(!parts.iter().any(|p| p.text.contains("Arial") || p.text.contains("Riched")));
}

#[test]
fn kinds_by_extension() {
    assert_eq!(kind_of(Path::new("a.PDF")), Some(Kind::Pdf));
    assert_eq!(kind_of(Path::new("a.docx")), Some(Kind::Word));
    assert_eq!(kind_of(Path::new("a.pptx")), Some(Kind::Slides));
    assert_eq!(kind_of(Path::new("a.xlsm")), Some(Kind::Sheet));
    assert_eq!(kind_of(Path::new("a.ods")), Some(Kind::OpenDoc));
    assert_eq!(kind_of(Path::new("notes.txt")), Some(Kind::Text));
    assert_eq!(kind_of(Path::new("Makefile")), Some(Kind::Text));
    assert_eq!(kind_of(Path::new("a.jpg")), None);
    assert_eq!(kind_of(Path::new("old.doc")), None);
}

#[test]
fn search_reads_a_file_and_refuses_what_it_cannot() {
    let dir = std::env::temp_dir().join(format!("rf-doc-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("nota.txt");
    std::fs::write(&f, "uno\ndos con Max\n").unwrap();
    let h = search(&f, "max", 5).unwrap();
    assert_eq!((h[0].place.clone(), row(&h[0])), (Place::Line(2), "dos con [Max]".to_string()));
    assert_eq!(search(&f, " ", 5), Ok(vec![]));
    assert_eq!(search(&dir.join("a.png"), "x", 5), Err(NoText::Unsupported));
    assert_eq!(search(&dir.join("missing.txt"), "x", 5), Err(NoText::Unreadable));
    let bin = dir.join("data.bin2");
    std::fs::write(&bin, b"\0\x01\x02abc").unwrap();
    assert_eq!(search(&bin, "abc", 5), Err(NoText::Unsupported));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Office files, built here with the zip crate

fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;

#[test]
fn docx_pages_come_from_rendered_and_hard_breaks() {
    let doc = format!(
        r#"<?xml version="1.0"?><w:document {W}><w:body>
<w:p><w:r><w:t>Primera página con Max</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">y un </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>Antony</w:t></w:r><w:r><w:tab/><w:t>tab</w:t></w:r></w:p>
<w:p><w:r><w:br w:type="page"/></w:r><w:r><w:lastRenderedPageBreak/><w:t>Segunda: Max</w:t></w:r></w:p>
<w:p><w:r><w:lastRenderedPageBreak/><w:t>Tercera</w:t><w:delText>Max borrado</w:delText></w:r></w:p>
<w:p><w:r><mc:AlternateContent><mc:Choice><w:t>caja Max</w:t></mc:Choice><mc:Fallback><w:t>caja Max</w:t></mc:Fallback></mc:AlternateContent></w:r></w:p>
<w:sectPr/></w:body></w:document>"#
    );
    let b = zip_of(&[("[Content_Types].xml", "<Types/>"), ("word/document.xml", &doc)]);
    let parts = office::docx(&b).unwrap();
    assert_eq!(parts.iter().map(|p| p.place.clone()).collect::<Vec<_>>(), vec![Place::Page(1), Place::Page(2), Place::Page(3)]);
    let h = find_in(&parts, "max", 10);
    assert_eq!(h.iter().map(|h| h.place.clone()).collect::<Vec<_>>(), vec![Place::Page(1), Place::Page(2), Place::Page(3)], "{h:?}");
    // paragraphs are lines: a phrase across them still matches
    let h = find_in(&parts, "max y un antony", 10);
    assert_eq!(h[0].matched, "Max y un Antony");
    assert_eq!(h[0].after, " tab");
}

#[test]
fn pptx_slides_follow_the_presentation_order_and_include_notes() {
    let p = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    let pres = format!(r#"<p:presentation {p}><p:sldIdLst><p:sldId id="256" r:id="rId7"/><p:sldId id="257" r:id="rId3"/></p:sldIdLst></p:presentation>"#);
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/><Relationship Id="rId7" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/></Relationships>"#;
    let slide = |t: &str| format!(r#"<p:sld {p}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{t}</a:t></a:r><a:fld type="slidenum"><a:t>9</a:t></a:fld></a:p><a:p><a:r><a:t>segunda línea</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#);
    let s1 = slide("Shown second, file one");
    let s2 = slide("Shown first with Max");
    let s1_rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#;
    let notes = format!(r#"<p:notes {p}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>notas del orador: Max</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#);
    let b = zip_of(&[
        ("ppt/presentation.xml", &pres),
        ("ppt/_rels/presentation.xml.rels", rels),
        ("ppt/slides/slide1.xml", &s1),
        ("ppt/slides/slide2.xml", &s2),
        ("ppt/slides/_rels/slide1.xml.rels", s1_rels),
        ("ppt/notesSlides/notesSlide1.xml", &notes),
    ]);
    let parts = office::pptx(&b).unwrap();
    assert_eq!(parts[0].place, Place::Slide(1));
    assert!(parts[0].text.starts_with("Shown first"), "{parts:?}");
    assert!(!parts[0].text.contains('9'), "the slide number field is not text");
    let h = find_in(&parts, "max", 10);
    assert_eq!(h.iter().map(|h| (h.place.clone(), row(h))).collect::<Vec<_>>(), vec![
        (Place::Slide(1), "Shown first with [Max] segunda línea".to_string()),
        (Place::Slide(2), "…línea notas del orador: [Max]".to_string()),
    ]);
}

#[test]
fn xlsx_sheets_by_name_with_shared_inline_and_numbers() {
    let wb = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Ventas" sheetId="1" r:id="rId1"/><sheet name="Gastos" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="x/worksheet" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#;
    let sst = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>Cliente</t></si><si><r><t>Max </t></r><r><t>Antony</t></r><rPh><t>ふりがな</t></rPh></si></sst>"#;
    let s1 = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>Importe</t></is></c></row><row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2"><v>1234.5</v></c></row></sheetData></worksheet>"#;
    let s2 = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="str"><f>A1</f><v>Max total</v></c></row></sheetData></worksheet>"#;
    let b = zip_of(&[
        ("xl/workbook.xml", wb),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/sharedStrings.xml", sst),
        ("xl/worksheets/sheet1.xml", s1),
        ("xl/worksheets/sheet2.xml", s2),
    ]);
    let parts = office::xlsx(&b).unwrap();
    assert_eq!(parts[0], part(Place::Sheet("Ventas".into()), "Cliente Importe\nMax Antony 1234.5\n"));
    let h = find_in(&parts, "max", 10);
    assert_eq!(h.iter().map(|h| h.place.clone()).collect::<Vec<_>>(), vec![Place::Sheet("Ventas".into()), Place::Sheet("Gastos".into())]);
    assert_eq!(find_in(&parts, "1234", 10)[0].place, Place::Sheet("Ventas".into()));
    assert!(find_in(&parts, "ふりがな", 10).is_empty(), "the phonetic guide is not the cell's text");
}

const ODF_NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0""#;

#[test]
fn ods_sheets_and_odp_slides_and_odt_text() {
    let ods = format!(
        r#"<office:document-content {ODF_NS}><office:body><office:spreadsheet>
<table:table table:name="Hoja1"><table:table-row><table:table-cell><text:p>José</text:p></table:table-cell><table:table-cell table:number-columns-repeated="1000"/><table:table-cell><text:p>Max<text:s text:c="2"/>Antony</text:p></table:table-cell></table:table-row></table:table>
<table:table table:name="Resumen"><table:table-row><table:table-cell><text:p>Total Max</text:p></table:table-cell></table:table-row></table:table>
</office:spreadsheet></office:body></office:document-content>"#
    );
    let b = zip_of(&[("mimetype", "application/vnd.oasis.opendocument.spreadsheet"), ("content.xml", &ods)]);
    let parts = office::odf(&b, "ods").unwrap();
    assert_eq!(parts[0], part(Place::Sheet("Hoja1".into()), "José Max  Antony\n"));
    let h = find_in(&parts, "max", 10);
    assert_eq!(h.iter().map(|h| h.place.clone()).collect::<Vec<_>>(), vec![Place::Sheet("Hoja1".into()), Place::Sheet("Resumen".into())]);
    assert_eq!(find_in(&parts, "max antony", 10)[0].matched, "Max Antony");

    let odp = format!(
        r#"<office:document-content {ODF_NS}><office:body><office:presentation>
<draw:page draw:name="a"><draw:frame><draw:text-box><text:p>Portada</text:p></draw:text-box></draw:frame></draw:page>
<draw:page draw:name="b"><draw:frame><draw:text-box><text:p>Con <text:span>Max</text:span></text:p></draw:text-box></draw:frame><presentation:notes><draw:frame><draw:text-box><text:p>nota</text:p></draw:text-box></draw:frame></presentation:notes></draw:page>
</office:presentation></office:body></office:document-content>"#
    );
    let b = zip_of(&[("mimetype", "application/vnd.oasis.opendocument.presentation"), ("content.xml", &odp)]);
    let h = find_in(&office::odf(&b, "odp").unwrap(), "max", 10);
    assert_eq!((h[0].place.clone(), row(&h[0])), (Place::Slide(2), "Con [Max] nota".to_string()));

    let odt = format!(r#"<office:document-content {ODF_NS}><office:body><office:text><text:h>Título</text:h><text:p>Hola<text:tab/>Max<office:annotation><text:p>comentario Max</text:p></office:annotation></text:p></office:text></office:body></office:document-content>"#);
    let b = zip_of(&[("content.xml", &odt)]);
    let h = find_in(&office::odf(&b, "odt").unwrap(), "max", 10);
    assert_eq!(h.len(), 1, "the comment is not the text");
    assert_eq!((h[0].place.clone(), row(&h[0])), (Place::Page(1), "Título Hola [Max]".to_string()));
}

#[test]
fn broken_and_encrypted_office_files() {
    assert_eq!(office::docx(b"not a zip"), Err(NoText::Unreadable));
    let mut cfb = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    cfb.resize(512, 0);
    assert_eq!(office::xlsx(&cfb), Err(NoText::Encrypted));
    assert_eq!(office::docx(&zip_of(&[("word/document.xml", "<w:document")])), Err(NoText::Unreadable));
    let manifest = r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="content.xml"><manifest:encryption-data/></manifest:file-entry></manifest:manifest>"#;
    assert_eq!(office::odf(&zip_of(&[("META-INF/manifest.xml", manifest), ("content.xml", "\u{1}\u{2}")]), "odt"), Err(NoText::Encrypted));
}

// ---------------------------------------------------------------------------
// PDFs written by hand

/// A PDF with no index (the reader rebuilds it by walking the objects, as with any patched PDF).
fn pdf(objects: &[String]) -> Vec<u8> {
    let mut s = String::from("%PDF-1.4\n");
    for (i, o) in objects.iter().enumerate() {
        s.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    s.push_str("trailer\n<< /Root 1 0 R >>\n%%EOF\n");
    s.into_bytes()
}

/// The same with a correct classic `xref` table, to exercise that path.
fn pdf_with_xref(objects: &[String]) -> Vec<u8> {
    let mut s = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(s.len());
        s.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let xref = s.len();
    s.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
    for o in offsets {
        s.push_str(&format!("{o:010} 00000 n \n"));
    }
    s.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1));
    s.into_bytes()
}

fn stream(content: &str) -> String {
    format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len())
}

const HELVETICA: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /Widths [250 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 500 500 500 500 500 500 500 500 500 500 0 0 0 0 0 0 0 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 0 0 0 0 0 0 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500 500] >>";

/// A page of 200×100 points with Helvetica as F1 and what is asked for written on it.
fn one_page(content: &str) -> Vec<u8> {
    pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".into(),
        stream(content),
        HELVETICA.into(),
    ])
}

fn page_texts(b: &[u8]) -> Vec<String> {
    pdf::parts(b).unwrap().into_iter().map(|p| p.text).collect()
}

#[test]
fn a_two_page_pdf_gives_hits_with_their_page() {
    let objects: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 100] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 7 0 R >> >> /Contents 5 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 7 0 R >> >> /Contents 6 0 R >>".into(),
        stream("BT /F1 12 Tf 20 50 Td (Hola Max) Tj ET"),
        stream("BT /F1 12 Tf 20 50 Td (Adios Max) Tj ET"),
        HELVETICA.into(),
    ];
    for b in [pdf(&objects), pdf_with_xref(&objects)] {
        let parts = pdf::parts(&b).unwrap();
        let h = find_in(&parts, "max", 10);
        assert_eq!(h.iter().map(|h| (h.place.clone(), row(h))).collect::<Vec<_>>(), vec![
            (Place::Page(1), "Hola [Max]".to_string()),
            (Place::Page(2), "Adios [Max]".to_string()),
        ]);
        assert_eq!(find_in(&parts, "max", 1).len(), 1);
    }
}

#[test]
fn a_flate_compressed_content_stream_is_read() {
    let content = b"BT /F1 12 Tf 20 50 Td (Comprimido con Max) Tj ET";
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(content).unwrap();
    let packed = z.finish().unwrap();
    let mut b = b"%PDF-1.5\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>\nendobj\n".to_vec();
    b.extend_from_slice(format!("4 0 obj\n<< /Length {} /Filter /FlateDecode >>\nstream\n", packed.len()).as_bytes());
    b.extend_from_slice(&packed);
    b.extend_from_slice(b"\nendstream\nendobj\n5 0 obj\n");
    b.extend_from_slice(HELVETICA.as_bytes());
    b.extend_from_slice(b"\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n");
    assert_eq!(page_texts(&b), vec!["Comprimido con Max"]);
}

#[test]
fn ascii85_and_ascii_hex_in_front_of_flate_are_undone() {
    // "HolaMax" in ASCII85 is "88i<Q9jr8" (a full group and a short one), and zeros are "z"
    assert_eq!(pdf_parse::decode(&vec![(b"Filter".to_vec(), pdf_parse::Value::Name(b"A85".to_vec()))], b"<~88i<Q\n9jr8~>").unwrap(), b"HolaMax");
    assert_eq!(pdf_parse::decode(&vec![(b"Filter".to_vec(), pdf_parse::Value::Name(b"ASCII85Decode".to_vec()))], b"z~>").unwrap(), [0; 4]);
    assert_eq!(pdf_parse::decode(&vec![(b"Filter".to_vec(), pdf_parse::Value::Name(b"AHx".to_vec()))], b"48 6f6c6\n1 4>").unwrap(), b"Hola@");
}

/// PDF 1.5 with an index stream (with the PNG predictor) and the pages inside a compressed
/// object stream: how Word and modern scanners write PDFs today.
#[test]
fn an_index_stream_and_an_object_stream_are_read() {
    let mut s = b"%PDF-1.5\n".to_vec();
    let mut at = Vec::new();
    let content = "BT /F1 10 Tf 20 50 Td (En flujo de objetos) Tj ET";
    for (n, body) in [
        (1u32, "<</Type/Catalog/Pages 2 0 R>>".to_string()),
        (2, "<</Type/Pages/Kids[5 0 R]/Count 1/MediaBox[0 0 200 100]>>".to_string()),
        (3, stream(content)),
    ] {
        at.push((n, s.len()));
        s.extend_from_slice(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    // object stream 4 holds the page (5) and the font (6)
    let objs = ["<</Type/Page/Parent 2 0 R/Resources<</Font<</F1 6 0 R>>>>/Contents 3 0 R>>", "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"];
    let header = format!("5 0 6 {} ", objs[0].len() + 1);
    let raw = format!("{header}{} {}", objs[0], objs[1]);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(raw.as_bytes()).unwrap();
    let packed = z.finish().unwrap();
    at.push((4, s.len()));
    s.extend_from_slice(format!("4 0 obj\n<</Type/ObjStm/N 2/First {}/Filter/FlateDecode/Length {}>>stream\n", header.len(), packed.len()).as_bytes());
    s.extend_from_slice(&packed);
    s.extend_from_slice(b"\nendstream\nendobj\n");
    // the index: rows of [type, offset(3), gen(1)], PNG "up" predictor on 5 columns
    let start = s.len();
    let mut rows: Vec<[u8; 5]> = vec![[0, 0, 0, 0, 0xFF]];
    for n in 1..=4u32 {
        let off = at.iter().find(|x| x.0 == n).unwrap().1 as u32;
        let o = off.to_be_bytes();
        rows.push([1, o[1], o[2], o[3], 0]);
    }
    rows.push([2, 0, 0, 4, 0]);
    rows.push([2, 0, 0, 4, 1]);
    let o = (start as u32).to_be_bytes();
    rows.push([1, o[1], o[2], o[3], 0]);
    let mut predicted = Vec::new();
    let mut prev = [0u8; 5];
    for r in &rows {
        predicted.push(2u8);
        for k in 0..5 {
            predicted.push(r[k].wrapping_sub(prev[k]));
        }
        prev = *r;
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&predicted).unwrap();
    let packed = z.finish().unwrap();
    s.extend_from_slice(
        format!("7 0 obj\n<</Type/XRef/Size 8/W[1 3 1]/Root 1 0 R/Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 5>>/Length {}>>stream\n", packed.len()).as_bytes(),
    );
    s.extend_from_slice(&packed);
    s.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes());
    assert_eq!(page_texts(&s), vec!["En flujo de objetos"]);
}

#[test]
fn a_two_byte_font_is_read_through_its_to_unicode() {
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n2 beginbfchar <0003> <004D> <0004> <00E1> endbfchar\n1 beginbfrange <0010> <0012> <0078> endbfrange\nendcmap end end";
    let b = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /Font << /F2 5 0 R >> >> /Contents 4 0 R >>".into(),
        stream("BT /F2 12 Tf 10 10 Td <0003000400100011 0012> Tj ET"),
        "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".into(),
        "<< /Type /Font /Subtype /CIDFontType2 /DW 600 /W [3 [700 800]] >>".into(),
        stream(cmap),
    ]);
    let parts = pdf::parts(&b).unwrap();
    assert_eq!(parts[0].text, "Máxyz");
    assert_eq!(find_in(&parts, "MAXY", 5)[0].matched, "Máxy");
    // negative: without ToUnicode a two-byte font gives no letters, and a PDF with no letters is a scan
    let b = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /Font << /F2 5 0 R >> >> /Contents 4 0 R >>".into(),
        stream("BT /F2 12 Tf 10 10 Td <00030004> Tj ET"),
        "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H >>".into(),
    ]);
    assert_eq!(pdf::parts(&b), Err(NoText::Scanned));
}

#[test]
fn words_separated_by_a_gap_or_a_line_get_a_space() {
    // TJ with a big gap between words (what Word writes) and a second line with T*
    assert_eq!(page_texts(&one_page("BT /F1 10 Tf 12 TL 20 80 Td [(uno) -600 (dos)] TJ T* (tres) Tj ET")), vec!["uno dos\ntres"]);
    // the small kerning inside a word does not split it
    assert_eq!(page_texts(&one_page("BT /F1 10 Tf 20 80 Td [(pa) -20 (labra)] TJ ET")), vec!["palabra"]);
    // a phrase across those lines is found, shown on one line
    let h = find_in(&pdf::parts(&one_page("BT /F1 10 Tf 12 TL 20 80 Td [(uno) -600 (dos)] TJ T* (tres) Tj ET")).unwrap(), "dos tres", 5);
    assert_eq!(row(&h[0]), "uno [dos tres]");
}

#[test]
fn pdf_strings_escapes_winansi_macroman_and_differences() {
    assert_eq!(page_texts(&one_page(r"BT /F1 10 Tf 20 50 Td (a\(b\) a\361o \200) Tj ET")), vec!["a(b) año €"]);
    let with_encoding = |content: &str, encoding: &str| {
        pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>".into(),
            "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".into(),
            stream(content),
            format!("<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman /Encoding {encoding} >>"),
        ])
    };
    // MacRoman: the "fi" ligature (0xDE) is "fi", not "Þ", so "defined" is found
    let b = with_encoding(r"BT /F1 10 Tf 20 50 Td (de\336ned \216t\216) Tj ET", "/MacRomanEncoding");
    assert_eq!(page_texts(&b), vec!["defined été"]);
    let b = with_encoding(r"BT /F1 10 Tf 20 50 Td (\001\002) Tj ET", "<< /Differences [1 /Scedilla /idieresis] >>");
    assert_eq!(page_texts(&b), vec!["Şï"]);
}

#[test]
fn text_inside_a_form_is_read_and_an_inline_image_does_not_get_in_the_way() {
    let b = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject << /X1 5 0 R >> >> /Contents 4 0 R >>".into(),
        stream("q BI /W 2 /H 1 /BPC 8 /CS /G ID \u{1}(Tj EI Q q 1 0 0 1 10 10 cm /X1 Do Q"),
        format!("<< /Type /XObject /Subtype /Form /BBox [0 0 50 50] /Resources << /Font << /F1 6 0 R >> >> /Length 27 >>\nstream\n{}\nendstream", "BT /F1 8 Tf (dentro) Tj ET"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
    ]);
    assert_eq!(page_texts(&b), vec!["dentro"]);
}

#[test]
fn encrypted_scanned_and_non_pdfs_say_so() {
    assert_eq!(pdf::parts(b"hola, no soy un pdf"), Err(NoText::Unreadable));
    let b = String::from_utf8(one_page("BT /F1 10 Tf (x) Tj ET")).unwrap().replace("<< /Root 1 0 R >>", "<< /Root 1 0 R /Encrypt << /Filter /Standard >> >>");
    assert_eq!(pdf::parts(b.as_bytes()), Err(NoText::Encrypted));
    // a page with only a picture (here a filled square) is what a scan looks like
    assert_eq!(pdf::parts(&one_page("0 0 1 rg 10 10 50 50 re f")), Err(NoText::Scanned));
}

#[test]
fn the_png_predictor_is_undone_like_row_by_row() {
    // all five row types, against a plain row-by-row version
    fn by_hand(data: &[u8], columns: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut up = vec![0u8; columns];
        for f in data.chunks_exact(columns + 1) {
            let mut cur = f[1..].to_vec();
            for i in 0..columns {
                let left = if i > 0 { cur[i - 1] } else { 0 };
                let ul = if i > 0 { up[i - 1] } else { 0 };
                cur[i] = match f[0] {
                    0 => cur[i],
                    1 => cur[i].wrapping_add(left),
                    2 => cur[i].wrapping_add(up[i]),
                    3 => cur[i].wrapping_add(((left as u16 + up[i] as u16) / 2) as u8),
                    _ => {
                        let p = left as i16 + up[i] as i16 - ul as i16;
                        let (pa, pb, pc) = ((p - left as i16).abs(), (p - up[i] as i16).abs(), (p - ul as i16).abs());
                        cur[i].wrapping_add(if pa <= pb && pa <= pc { left } else if pb <= pc { up[i] } else { ul })
                    }
                };
            }
            out.extend_from_slice(&cur);
            up = cur;
        }
        out
    }
    let mut seed = 7u32;
    let mut data = Vec::new();
    for row in 0..40 {
        data.push((row % 5) as u8);
        for _ in 0..6 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            data.push((seed >> 16) as u8);
        }
    }
    assert_eq!(pdf_parse::undo_png(&data, 6).unwrap(), by_hand(&data, 6));
}

// ---------------------------------------------------------------------------
// Broken input must give an error or nothing, never a panic

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[test]
fn random_bytes_do_not_panic_any_reader() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let kinds = [(Kind::Pdf, "pdf"), (Kind::Word, "docx"), (Kind::Slides, "pptx"), (Kind::Sheet, "xlsx"), (Kind::OpenDoc, "ods"), (Kind::Text, "txt"), (Kind::Text, "rtf")];
    for round in 0..400 {
        let len = rng.below(4096);
        let mut b: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        // give some rounds the right magic so the readers get past their first check
        match round % 4 {
            0 => b.splice(0..0, b"%PDF-1.7\n".iter().copied()).for_each(drop),
            1 => b.splice(0..0, b"{\\rtf1 ".iter().copied()).for_each(drop),
            _ => {}
        }
        for (kind, ext) in kinds {
            if let Ok(parts) = parts_of(kind, ext, &b) {
                let _ = find_in(&parts, "a", 5);
            }
        }
    }
}

/// PDF-shaped garbage: real tokens in random order, so the object parser, the index readers and
/// the content stream interpreter all get exercised on nonsense.
#[test]
fn pdf_shaped_garbage_does_not_panic() {
    let vocab: [&str; 40] = [
        "1 0 obj", "2 0 obj", "3 0 obj", "endobj", "<<", ">>", "[", "]", "/Type", "/Catalog", "/Pages", "/Page", "/Kids", "/Contents", "/Font", "/Resources",
        "/Length", "stream\n", "\nendstream", "1 0 R", "2 0 R", "3 0 R", "/FlateDecode", "/Filter", "BT", "ET", "Tj", "TJ", "(Max)", "<00410042>", "Tf",
        "/F1 12", "xref\n0 3\n", "trailer", "startxref\n9\n", "/Type0", "/ToUnicode", "beginbfrange <00> <FFFF> <0041> endbfrange", "4294967295 65535 R", "-99999999999 Td",
    ];
    let mut rng = Rng(12345);
    for _ in 0..1500 {
        let mut s = String::from("%PDF-1.4\n");
        for _ in 0..rng.below(120) {
            s.push_str(vocab[rng.below(vocab.len())]);
            s.push(' ');
        }
        let mut b = s.into_bytes();
        // and a few flipped bytes
        for _ in 0..rng.below(4) {
            if !b.is_empty() {
                let i = rng.below(b.len());
                b[i] = rng.next() as u8;
            }
        }
        if let Ok(parts) = pdf::parts(&b) {
            let _ = find_in(&parts, "max", 5);
        }
    }
    // a real one with bytes cut off at every length must not panic either
    let good = one_page("BT /F1 12 Tf 20 50 Td (Hola Max) Tj ET");
    for n in 0..good.len() {
        let _ = pdf::parts(&good[..n]);
    }
}

/// Context and folding on text full of multi-byte letters must never cut inside a character.
#[test]
fn context_never_cuts_inside_a_character() {
    let t = "ñ".repeat(300) + " Max " + &"ü".repeat(300);
    let h = &hits(&t, "max")[0];
    assert_eq!(h.before, format!("…{} ", "ñ".repeat(40)));
    assert_eq!(h.after, format!(" {}…", "ü".repeat(40)));
    let mut rng = Rng(99);
    let alphabet: Vec<char> = "aáAÁ ñ\n\tßﬁ\u{301}\u{AD}İış".chars().collect();
    for _ in 0..300 {
        let s: String = (0..rng.below(200)).map(|_| alphabet[rng.below(alphabet.len())]).collect();
        let q: String = (0..1 + rng.below(4)).map(|_| alphabet[rng.below(alphabet.len())]).collect();
        let _ = find_in(&[part(Place::Line(1), &s)], &q, 50);
    }
}

/// Runs on real PDFs given in `RF_DOC_TEXT_PDFS` (separated by `;`) with the query in
/// `RF_DOC_TEXT_QUERY`, printing the hits: `cargo test real_pdfs -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_pdfs() {
    let query = std::env::var("RF_DOC_TEXT_QUERY").unwrap_or_else(|_| "the".into());
    for p in std::env::var("RF_DOC_TEXT_PDFS").unwrap_or_default().split(';').filter(|p| !p.is_empty()) {
        let t = std::time::Instant::now();
        let r = search(Path::new(p), &query, 5);
        println!("{p} ({:?}):", t.elapsed());
        match r {
            Ok(h) => h.iter().for_each(|h| println!("  {:?} · {}[{}]{}", h.place, h.before, h.matched, h.after)),
            Err(e) => println!("  {e:?}"),
        }
    }
}
