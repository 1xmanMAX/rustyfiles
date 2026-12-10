//! More of HyperSearch's sources, beside apps, settings, files and the web (`quick_search.rs`):
//!
//! - **Commands of the system**: lock, sleep, hibernate, sign out, restart, shut down, empty the Recycle Bin. Found by their names in
//!   Turkish, English and Spanish; restart, shut down and sign out ask for a second Enter (`QuickSearch::confirm`).
//! - **PinDesk**: `p ` and what follows goes to PinDesk's launcher, the program behind its Flow Launcher plugin
//!   (`PIXPIN_PRO_PLUGIN_FLOWLAUNCHER`, `pindesk-lanzador`), asked the way Flow asks it (one process per query, the request as a JSON
//!   argument, Flow's result list on stdout). So everything `p` does in Flow (chats, tasks, notes, lessons, the gallery, `p t` a new
//!   task, `p s` the devices, `p = 2x+3=7`) works here with the same words, icons and actions, and stays PinDesk's to change.
//! - **Inside a file**: each place the words are in a PDF, Word, PowerPoint, Excel, OpenDocument or text file, with its page
//!   (slide, sheet, line) and the words around it (`rf_win::doc_text`); Enter opens PinDesk's reader at that page.
//!
//! - **Scopes typed first**: `g ` and Google's suggestions as you type, `y ` YouTube's, `f ` files only, `folder ` folders only, `.pdf ` one kind of
//!   file only (the words in Settings).
//!
//! Everything that reads the disk or starts a process here blocks: it runs on the search's background task.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::quick_search::{Item, Section, Target, fold, score_with};
use crate::t;

// ---------------------------------------------------------------------------------------------
// Commands

/// A command: its id (`Target::Command`), its name as shown, and the words it is found by (folded, any language).
struct Command {
    id: &'static str,
    name: &'static str,
    words: &'static [&'static str],
}

fn commands() -> [Command; 7] {
    [
        Command { id: "lock", name: t!("Bilgisayarı kilitle"), words: &["lock", "bloquear", "kilitle", "bloquear pantalla"] },
        Command { id: "sleep", name: t!("Uyku"), words: &["sleep", "suspender", "dormir", "uyku"] },
        Command { id: "hibernate", name: t!("Hazırda beklet"), words: &["hibernate", "hibernar", "hazirda beklet"] },
        Command { id: "signout", name: t!("Oturumu kapat"), words: &["sign out", "log off", "logout", "cerrar sesion", "oturumu kapat"] },
        Command { id: "restart", name: t!("Yeniden başlat"), words: &["restart", "reboot", "reiniciar", "yeniden baslat"] },
        Command { id: "shutdown", name: t!("Bilgisayarı kapat"), words: &["shut down", "shutdown", "power off", "apagar", "kapat"] },
        Command { id: "recycle", name: t!("Geri Dönüşüm Kutusu'nu boşalt"), words: &["empty recycle bin", "vaciar papelera", "papelera", "recycle bin", "geri donusum"] },
    ]
}

/// Whether choosing the command closes programs or the session: a second Enter is asked first.
pub fn needs_confirmation(id: &str) -> bool {
    matches!(id, "restart" | "shutdown" | "signout")
}

/// The commands whose name or words match `query` (two letters at least: "a" must not offer to shut the PC down).
pub fn find_commands(query: &str) -> Vec<Item> {
    let q = fold(query.trim());
    if q.chars().count() < 2 {
        return Vec::new();
    }
    let mut found: Vec<Item> = commands()
        .into_iter()
        .filter(|c| c.id != "hibernate" || hibernate_offered())
        .filter_map(|c| {
            let s = std::iter::once(c.name).chain(c.words.iter().copied()).filter_map(|w| score_with(w, &q, false)).max()?;
            Some(Item { title: c.name.to_string(), detail: t!("Sistem komutu").to_string(), target: Target::Command { id: c.id.to_string() }, section: Section::Commands, score: s })
        })
        .collect();
    found.sort_by_key(|i| std::cmp::Reverse(i.score));
    found.truncate(3);
    found
}

/// Whether this PC offers Hibernate, read once (it reads the registry: not on every keystroke).
fn hibernate_offered() -> bool {
    static OFFERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFFERED.get_or_init(rf_win::dock::power::hibernate_offered)
}

/// Runs a command (on a worker: the calls wait for Windows).
pub fn run_command(id: &str) {
    use rf_win::dock::power::{Action, perform};
    let action = match id {
        "lock" => Action::Lock,
        "sleep" => Action::Sleep,
        "hibernate" => Action::Hibernate,
        "signout" => Action::SignOut,
        "restart" => Action::Restart,
        "shutdown" => Action::Shutdown,
        "recycle" => {
            // (Windows asks itself, with the number of items, as from the desktop)
            if let Err(e) = rf_win::recycle::empty(true) {
                log::warn!("quick search: empty the Recycle Bin: {e:#}");
            }
            return;
        }
        _ => return,
    };
    if let Err(e) = perform(action) {
        log::warn!("quick search: {id}: {e:#}");
    }
}

// ---------------------------------------------------------------------------------------------
// PinDesk's launcher

/// The word that sends the rest of the query to PinDesk, as in Flow Launcher.
pub const PINDESK_KEYWORD: &str = "p";

/// What follows the keyword (`"p t milk"` gives `"t milk"`; `"p"` alone gives `""`), or `None` when the query is not for PinDesk.
pub fn pindesk_query(query: &str) -> Option<&str> {
    let q = query.trim_start();
    let rest = q.strip_prefix(PINDESK_KEYWORD).or_else(|| q.strip_prefix("P"))?;
    if rest.is_empty() {
        return Some("");
    }
    rest.starts_with(' ').then(|| rest.trim_start())
}

/// Runs the launcher with one Flow request and gives back what it wrote (`None`: no launcher, or it failed or took too long).
fn ask_launcher(request: &serde_json::Value) -> Option<serde_json::Value> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = rf_core::pindesk::launcher_exe()?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg(request.to_string()).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    // (read on a thread of its own: a launcher that hangs must not hold the search)
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(cmd.output());
    });
    let out = match rx.recv_timeout(Duration::from_secs(4)) {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => {
            log::warn!("pindesk launcher {}: {e}", exe.display());
            return None;
        }
        Err(_) => {
            log::warn!("pindesk launcher: no answer in 4 s");
            return None;
        }
    };
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(text.trim()).ok()
}

/// PinDesk's results for `text` (what follows `p `), as Flow shows them.
pub fn pindesk_results(text: &str) -> Vec<Item> {
    let Some(answer) = ask_launcher(&serde_json::json!({ "method": "query", "parameters": [text] })) else { return Vec::new() };
    let list = answer.get("result").and_then(|r| r.as_array()).cloned().unwrap_or_default();
    list.iter().enumerate().filter_map(|(i, r)| flow_result(r, i)).collect()
}

/// One of Flow's results as a row.
fn flow_result(r: &serde_json::Value, i: usize) -> Option<Item> {
    let title = r.get("title")?.as_str()?.to_string();
    let detail = r.get("subTitle").and_then(|s| s.as_str()).unwrap_or_default().to_string();
    let action = r.get("jsonRPCAction").cloned().unwrap_or_default();
    let keep = action.get("dontHideAfterAction").and_then(|k| k.as_bool()).unwrap_or(false);
    // (Flow draws the glyph when the result has one, else the picture)
    let glyph = r.get("glyph").and_then(|g| g.get("glyph")).and_then(|g| g.as_str()).map(|g| format!("glyph:{g}"));
    let icon = glyph.or_else(|| r.get("icoPath").and_then(|p| p.as_str()).map(str::to_string)).unwrap_or_default();
    Some(Item {
        title,
        detail,
        target: Target::PinDesk { action: serde_json::json!({ "method": action.get("method"), "parameters": action.get("parameters") }).to_string(), icon, keep },
        section: Section::PinDesk,
        // Flow's own order
        score: 10_000 - i as i32,
    })
}

/// What PinDesk's launcher asked for after an action.
pub enum After {
    /// Nothing more: the search closes (unless the result said to stay).
    Done,
    /// Type this in the search box (a step of `p t`, `p s`...).
    Query(String),
    /// Put this on the clipboard.
    Copy(String),
    /// Show this folder.
    Folder(PathBuf),
}

/// Runs a result's action (`Target::PinDesk::action`) through the launcher (blocks: on a worker).
pub fn pindesk_action(action: &str) -> After {
    let Ok(request) = serde_json::from_str::<serde_json::Value>(action) else { return After::Done };
    let Some(answer) = ask_launcher(&request) else { return After::Done };
    let params = answer.get("parameters").and_then(|p| p.as_array()).cloned().unwrap_or_default();
    let first = params.first().and_then(|p| p.as_str()).map(str::to_string);
    match (answer.get("method").and_then(|m| m.as_str()), first) {
        (Some("Flow.Launcher.ChangeQuery"), Some(q)) => After::Query(q),
        (Some("Flow.Launcher.CopyToClipboard"), Some(t)) => After::Copy(t),
        (Some("Flow.Launcher.OpenDirectory"), Some(d)) => After::Folder(PathBuf::from(d)),
        _ => After::Done,
    }
}

// ---------------------------------------------------------------------------------------------
// Inside a file

/// PDF, Word and PowerPoint: PinDesk's reader opens them at a page with the words marked (`abrir` with `pagina` and `buscar`).
fn reader_opens_at_page(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "pdf" | "docx" | "docm" | "doc" | "pptx" | "pptm" | "ppt")
}

/// The most places listed from one file.
const MAX_HITS: usize = 60;

/// The text of the file searched last, kept while the words are typed (a PDF is read once, not at every letter), with the time
/// the file was changed: a file saved meanwhile is read again.
type Read = std::sync::Arc<Result<Vec<rf_win::doc_text::Part>, rf_win::doc_text::NoText>>;
static READ: std::sync::Mutex<Option<(PathBuf, Option<std::time::SystemTime>, Read)>> = std::sync::Mutex::new(None);

fn text_of(path: &Path) -> Read {
    let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if let Some((p, c, r)) = READ.lock().ok().and_then(|g| g.clone())
        && p == path
        && c == changed
    {
        return r;
    }
    let r: Read = std::sync::Arc::new(rf_win::doc_text::text_of(path));
    if let Ok(mut g) = READ.lock() {
        *g = Some((path.to_path_buf(), changed, r.clone()));
    }
    r
}

/// How a place in a file is said on its row: "Sayfa 3", "Slayt 2", "Sayfa: Ventas", "Satır 12".
fn place_label(place: &rf_win::doc_text::Place) -> String {
    use rf_win::doc_text::Place;
    match place {
        Place::Page(n) => format!("{} {n}", t!("Belge sayfası")),
        Place::Slide(n) => format!("{} {n}", t!("Slayt")),
        Place::Sheet(name) => format!("{}: {name}", t!("Çalışma sayfası")),
        Place::Line(n) => format!("{} {n}", t!("Satır")),
    }
}

/// What `text` finds inside `path` (the user: "Max, and right there the results: on page such, with a few words before and after,
/// on one line"): one row per place, with its page (slide, sheet, line) and the words around it; Enter opens the document there.
/// PDF, Word, PowerPoint, Excel, OpenDocument, RTF and any text file (`rf_win::doc_text`).
pub fn inside(path: &Path, text: &str) -> Vec<Item> {
    use rf_win::doc_text::{NoText, Place};
    let query = text.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let name = crate::quick_search::file_name(path);
    let pindesk = crate::pindesk::installed_cached();
    let row = |title: String, detail: String, page: Option<u32>, line: Option<u32>| Item {
        title,
        detail,
        target: Target::Inside { path: path.to_path_buf(), page, line, query: query.to_string() },
        section: Section::Inside,
        score: 0,
    };
    let read = text_of(path);
    let parts = match &*read {
        Ok(parts) => parts,
        Err(why) => {
            let said = match why {
                NoText::Scanned => t!("Bu PDF taranmış bir resim: içinde aranacak metin yok"),
                NoText::Encrypted => t!("Dosya parolayla korunuyor: içi okunamıyor"),
                NoText::TooBig => t!("Dosya içinde aramak için çok büyük"),
                NoText::Unsupported | NoText::Unreadable => t!("Bu dosyanın içi okunamıyor"),
            };
            // PinDesk may still read it (its reader decrypts, and reads pictures' text): one row that opens it searching
            let detail = if pindesk && reader_opens_at_page(path) { t!("PinDesk'te bu sözcükler aranmış olarak açılır").to_string() } else { name.clone() };
            return vec![row(said.to_string(), detail, None, None)];
        }
    };
    let hits = rf_win::doc_text::find_in(parts, query, MAX_HITS);
    if hits.is_empty() {
        return vec![row(format!("\u{201c}{query}\u{201d} {}", t!("bulunamadı")), name, None, None)];
    }
    hits.into_iter()
        .map(|h| {
            let (page, line) = match &h.place {
                Place::Page(n) | Place::Slide(n) => (Some(*n), None),
                Place::Line(n) => (None, Some(*n)),
                Place::Sheet(_) => (None, None),
            };
            row(format!("{}{}{}", h.before, h.matched, h.after), format!("{} · {name}", place_label(&h.place)), page, line)
        })
        .collect()
}

/// Where `query` stands in `text`, as a byte range of `text`, matched as the search matches (case and accents folded, any run of
/// spaces between its words): for the row to show the words found in bold. The first word alone when the whole is not there.
pub fn match_range(text: &str, query: &str) -> Option<std::ops::Range<usize>> {
    // the folded text, and for each of its bytes the original character's start and end
    let mut folded = String::new();
    let mut origin: Vec<(usize, usize)> = Vec::new();
    let mut last_space = false;
    for (at, ch) in text.char_indices() {
        let f = if ch.is_whitespace() { " ".to_string() } else { fold(&ch.to_string()) };
        if f == " " && last_space {
            // runs of spaces are one, in the text as in the query
            if let Some(o) = origin.last_mut() {
                o.1 = at + ch.len_utf8();
            }
            continue;
        }
        last_space = f == " ";
        for _ in 0..f.len() {
            origin.push((at, at + ch.len_utf8()));
        }
        folded.push_str(&f);
    }
    let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
    let find = |q: &str| folded.find(q).filter(|_| !q.is_empty()).map(|i| origin[i].0..origin[i + q.len() - 1].1);
    find(&words.join(" ")).or_else(|| find(words.first()?))
}

// ---------------------------------------------------------------------------------------------
// What nobody looks for

/// Settings → HyperSearch → "Hide system and cache files" (on): see [`noise_name`] and [`noise_path`].
static HIDE_NOISE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_hide_noise(on: bool) {
    HIDE_NOISE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Kinds of files a person does not look for by name (the user: ".ico and the others nobody uses or needs to see"): icons and
/// cursors, the parts of programs and of Windows, build output, temporary and cache files, crash dumps.
const NOISE_EXT: &[&str] = &[
    "ico", "cur", "ani", "dll", "sys", "mui", "cat", "nls", "tlb", "ocx", "drv", "efi", "mum", "manifest", "winmd", "pdb", "obj", "o",
    "lib", "a", "pyc", "pyo", "class", "tmp", "temp", "cache", "etl", "pf", "dmp", "mdmp", "dat", "db-journal", "db-wal", "db-shm",
    "ldb", "idx", "pack", "map", "chk", "lock",
];

/// Whether a file named `name` is left out of the results for `query` (folded): one of [`NOISE_EXT`], a Thumbs.db or desktop.ini,
/// or an Office lock file (`~$Report.docx`). A query that names the extension (`.ico`, `logo.ico`, `*.dll`) still finds them.
pub fn noise_name(name: &str, query: &str) -> bool {
    let (noise, common) = (HIDE_NOISE.load(std::sync::atomic::Ordering::Relaxed), COMMON_ONLY.load(std::sync::atomic::Ordering::Relaxed));
    if !(noise || common) {
        return false;
    }
    let lower = name.to_lowercase();
    if noise && (lower == "thumbs.db" || lower == "desktop.ini" || lower.starts_with("~$")) {
        return true;
    }
    let Some(ext) = extension(&lower) else { return false };
    // a query that names the extension ("informe.h", ".tgz") wants exactly those
    if query.contains(&format!(".{ext}")) {
        return false;
    }
    (noise && NOISE_EXT.contains(&ext)) || (common && !is_common_ext(ext))
}

/// What reads as a file's extension: after the last dot, one to six characters with a letter among them and nothing but letters
/// and digits. "Python3.12" or "v1.0" (folders, versions) have none, so the common-types filter never hides them.
fn extension(lower: &str) -> Option<&str> {
    let (stem, ext) = lower.rsplit_once('.')?;
    (!stem.is_empty() && (1..=6).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) && ext.bytes().any(|b| b.is_ascii_alphabetic()))
        .then_some(ext)
}

/// Settings → HyperSearch → "Only common file types" (on): files whose extension is not one people open themselves (.h, .pod,
/// .tgz, .json...) are left out of the results, as the user asked ("I don't know what those formats are"). Naming the extension
/// in the query still finds them.
static COMMON_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_common_only(on: bool) {
    COMMON_ONLY.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Documents: their own section in the results, and Enter opens them in PinDesk's reader when it is installed.
const DOC_EXT: &[&str] = &[
    "pdf", "doc", "docx", "docm", "dot", "dotx", "odt", "rtf", "txt", "md", "xls", "xlsx", "xlsm", "xlsb", "csv", "ods", "ppt", "pptx",
    "pptm", "pps", "ppsx", "odp", "epub", "xps", "oxps", "one", "pages", "numbers", "key", "dwg", "dxf",
];

/// The other kinds of file people look for by name: pictures, sound, video, archives, programs and shortcuts, web pages and
/// design files.
const COMMON_EXT: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "heic", "heif", "avif", "tif", "tiff", "svg", "raw", "cr2", "cr3", "nef", "arw", "dng",
    "psd", "ai", "eps", "xd", "fig", "sketch", "cdr", "indd", "afdesign", "afphoto", "kra", "blend", "skp", "rvt", "ifc", "mp3", "wav",
    "flac", "m4a", "aac", "ogg", "opus", "wma", "mid", "mp4", "mkv", "avi", "mov", "wmv", "webm", "m4v", "flv", "3gp", "zip", "rar",
    "7z", "iso", "exe", "msi", "lnk", "url", "appref", "html", "htm", "mht", "mhtml", "eml", "msg", "vcf", "ics", "ttf", "otf",
    "srt", "apk", "torrent", "leccion",
];

fn is_common_ext(ext: &str) -> bool {
    DOC_EXT.contains(&ext) || COMMON_EXT.contains(&ext)
}

/// Whether a file of this name is a document (see [`DOC_EXT`]).
pub fn is_document_name(name: &str) -> bool {
    extension(&name.to_lowercase()).is_some_and(|e| DOC_EXT.contains(&e))
}

/// Folders whose contents nobody looks for by name: Windows' own stores, caches, version control and package folders, the
/// Recycle Bin, temporary files.
const NOISE_DIRS: &[&str] = &[
    "\\node_modules\\", "\\.git\\", "\\__pycache__\\", "\\$recycle.bin\\", "\\system volume information\\", "\\windows\\winsxs\\",
    "\\windows\\installer\\", "\\windows\\servicing\\", "\\windows\\assembly\\", "\\windows\\softwaredistribution\\",
    "\\appdata\\local\\temp\\", "\\appdata\\local\\packages\\", "\\inetcache\\", "\\cache\\", "\\code cache\\", "\\gpucache\\",
    "\\cachestorage\\", "\\crashdumps\\", "\\target\\debug\\", "\\target\\release\\",
];

/// Whether `path` lies in one of [`NOISE_DIRS`] (unless the query is a path itself).
pub fn noise_path(path: &Path, query: &str) -> bool {
    if !HIDE_NOISE.load(std::sync::atomic::Ordering::Relaxed) || query.contains('\\') {
        return false;
    }
    let p = format!("{}\\", path.to_string_lossy().to_lowercase());
    NOISE_DIRS.iter().any(|d| p.contains(d))
}

// ---------------------------------------------------------------------------------------------
// One folder

/// Files and folders under `folder` whose names match `query`, from the name index of its drive when that is ready, else by walking
/// the folder (bounded: at most `WALK_MOST` entries and `WALK_TIME`). Best first.
pub fn search_under(folder: &Path, query: &str, include_hidden: bool) -> Vec<Item> {
    let q = fold(query.trim());
    if q.is_empty() {
        return Vec::new();
    }
    let glob = query.contains(['*', '?']);
    let rank = |name: &str| {
        if noise_name(name, &q) {
            return None;
        }
        if glob { Some(500) } else { crate::quick_search::score(name, &q) }
    };
    let mut found = rf_win::indexer::search_ranked(query.trim(), folder, include_hidden, MAX_UNDER * 2, &rank).unwrap_or_else(|| walk(folder, &q, include_hidden));
    found.retain(|(_, p)| !noise_path(p, &q));
    let base = folder.components().count() as i32;
    let mut items: Vec<Item> = found
        .into_iter()
        .map(|(s, p)| {
            // nearer the folder is likelier what is meant
            let depth = p.components().count() as i32 - base;
            let dir = p.is_dir();
            let rel = p.parent().and_then(|d| d.strip_prefix(folder).ok()).map(|r| r.display().to_string()).unwrap_or_default();
            Item {
                title: crate::quick_search::file_name(&p),
                detail: if rel.is_empty() { folder.display().to_string() } else { format!("{} › {rel}", crate::quick_search::file_name(folder)) },
                target: Target::Path { path: p, dir },
                section: Section::Files,
                score: s - depth * 4,
            }
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.score));
    crate::quick_search::newest_first(items)
}

const MAX_UNDER: usize = 150;
const WALK_MOST: usize = 200_000;
const WALK_TIME: Duration = Duration::from_millis(1500);

/// The names under a folder (`walk`), kept for the next keystrokes: without the index (a network folder, a drive still being
/// indexed) the folder is read once, not at every letter.
type Listing = std::sync::Arc<Vec<(String, PathBuf)>>;
static WALKED: std::sync::Mutex<Option<(PathBuf, bool, std::time::Instant, Listing)>> = std::sync::Mutex::new(None);
/// A listing older than this is read again (files come and go).
const WALK_FRESH: Duration = Duration::from_secs(20);

fn walk(folder: &Path, q: &str, include_hidden: bool) -> Vec<(i32, PathBuf)> {
    let listing = {
        let held = WALKED.lock().ok().and_then(|w| w.clone());
        match held {
            Some((f, h, at, l)) if f == folder && h == include_hidden && at.elapsed() < WALK_FRESH => l,
            _ => {
                let l: Listing = std::sync::Arc::new(list_under(folder, include_hidden));
                if let Ok(mut w) = WALKED.lock() {
                    *w = Some((folder.to_path_buf(), include_hidden, std::time::Instant::now(), l.clone()));
                }
                l
            }
        }
    };
    listing.iter().filter(|(name, _)| !noise_name(name, q)).filter_map(|(name, p)| crate::quick_search::score(name, q).map(|s| (s, p.clone()))).collect()
}

/// Every name under `folder`, nearest first (at most `WALK_MOST` entries and `WALK_TIME`).
fn list_under(folder: &Path, include_hidden: bool) -> Vec<(String, PathBuf)> {
    let start = std::time::Instant::now();
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([folder.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if out.len() >= WALK_MOST || start.elapsed() > WALK_TIME {
                return out;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if !include_hidden && name.starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && !ft.is_symlink() {
                queue.push_back(e.path());
            }
            out.push((name, e.path()));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Walking folders in the search

/// The most entries of one folder listed while walking folders in HyperSearch.
const MAX_LISTED: usize = 400;

/// What is in `dir`, for walking folders inside HyperSearch (→ on a folder goes in, ← comes back out: the user's "navigate in
/// the search itself"): its folders first, then its files, by name; `query` keeps the names that hold it. Hidden items only when
/// they are shown; files nobody opens follow the same filters as the search.
pub fn list_folder(dir: &Path, query: &str, include_hidden: bool) -> Vec<Item> {
    let q = fold(query.trim());
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<(bool, String, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(meta) = e.metadata() else { continue };
        #[cfg(windows)]
        let hidden = {
            use std::os::windows::fs::MetadataExt;
            // FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM
            meta.file_attributes() & 0x6 != 0
        };
        #[cfg(not(windows))]
        let hidden = false;
        if !include_hidden && (hidden || name.starts_with('.')) {
            continue;
        }
        let is_dir = meta.is_dir();
        if !is_dir && noise_name(&name, &q) {
            continue;
        }
        if !q.is_empty() && !fold(&name).contains(&q) {
            continue;
        }
        found.push((is_dir, name, e.path()));
        if found.len() >= MAX_LISTED * 4 {
            break;
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    found.truncate(MAX_LISTED);
    found
        .into_iter()
        .map(|(is_dir, name, path)| Item {
            title: name,
            detail: String::new(),
            target: Target::Path { path, dir: is_dir },
            section: if is_dir { Section::Folders } else { Section::Files },
            score: 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_lists_its_folders_first_then_its_files() {
        let d = std::env::temp_dir().join(format!("rf-qs-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Zeta")).unwrap();
        std::fs::create_dir_all(d.join("alfa")).unwrap();
        for f in ["b.pdf", "A.docx", "cache.tmp"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let names = |q: &str| list_folder(&d, q, false).into_iter().map(|i| i.title).collect::<Vec<_>>();
        assert_eq!(names(""), ["alfa", "Zeta", "A.docx", "b.pdf"], "folders first, by name; no cache file");
        assert_eq!(names("ALF"), ["alfa"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_keyword_takes_what_follows_it() {
        assert_eq!(pindesk_query("p t comprar leche"), Some("t comprar leche"));
        assert_eq!(pindesk_query("p"), Some(""));
        assert_eq!(pindesk_query("  P  geometria"), Some("geometria"));
        assert_eq!(pindesk_query("pdf"), None);
        assert_eq!(pindesk_query("presupuesto"), None);
    }

    #[test]
    fn noise_is_left_out_unless_asked_for() {
        let t = "…el informe lo firmó  José Pérez el martes…";
        assert_eq!(&t[match_range(t, "jose perez").unwrap()], "José Pérez");
        assert_eq!(&t[match_range(t, "FIRMO").unwrap()], "firmó");
        assert_eq!(&t[match_range(t, "informe nada").unwrap()], "informe", "the first word when the whole is not there");
        assert_eq!(match_range(t, "xyz"), None);
        assert!(noise_name("stdio.h", "stdio"), "a header file is not a common type");
        assert!(noise_name("perlfunc.pod", "perl"));
        assert!(noise_name("paquete.tgz", "paq"));
        assert!(!noise_name("stdio.h", "stdio.h"), "unless the query names it");
        assert!(!noise_name("Python3.12", "python"), "a version is not an extension");
        assert!(!noise_name("Clientes antiguos", "client"));
        assert!(!noise_name("Informe CB.pdf", "cb"));
        assert!(!noise_name("foto.JPG", "foto"));
        assert!(is_document_name("Informe.DOCX") && !is_document_name("foto.jpg") && !is_document_name("Documentos"));
        assert!(noise_name("app.ico", "app"));
        assert!(!noise_name("app.ico", "app.ico"));
        assert!(noise_name("~$Informe.docx", "informe"));
        assert!(!noise_name("Informe.docx", "informe"));
        assert!(noise_path(Path::new(r"C:\code\web\node_modules\left-pad\README.md"), "readme"));
        assert!(!noise_path(Path::new(r"C:\Users\Max\Documents\README.md"), "readme"));
    }

    #[test]
    fn two_letters_at_least_for_a_command() {
        assert!(find_commands("a").is_empty());
        assert!(find_commands("apag").iter().any(|i| i.target == Target::Command { id: "shutdown".into() }));
        assert!(find_commands("bloq").iter().any(|i| i.target == Target::Command { id: "lock".into() }));
        assert!(needs_confirmation("shutdown") && !needs_confirmation("lock"));
    }

    #[test]
    fn a_flow_result_becomes_a_row() {
        let r = serde_json::json!({ "title": "Comprar leche", "subTitle": "Tarea · Casa", "icoPath": "C:\\x.png",
            "jsonRPCAction": { "method": "pedir", "parameters": [{ "pindesk": 1, "accion": "abrir" }], "dontHideAfterAction": false } });
        let item = flow_result(&r, 0).unwrap();
        assert_eq!(item.title, "Comprar leche");
        let Target::PinDesk { action, icon, keep } = item.target else { panic!() };
        assert_eq!(icon, "C:\\x.png");
        assert!(!keep);
        let a: serde_json::Value = serde_json::from_str(&action).unwrap();
        assert_eq!(a["method"], "pedir");
        assert_eq!(a["parameters"][0]["accion"], "abrir");
    }
}

// ---------------------------------------------------------------------------------------------
// Scopes typed before the query

/// What a word typed first asks for (the user: "g and my search, with Google's suggestions"; "f for files, folder for folders";
/// ".pdf and the name: only PDFs").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Google,
    /// YouTube, with its own suggestions (the user: "in YouTube, YouTube's logo and its results").
    YouTube,
    Files,
    Folders,
    /// Files of this extension (lowercase, without the dot).
    Ext(String),
}

/// The words of the scopes (Settings → HyperSearch): Google's, YouTube's, the files', the folders'.
static SCOPE_WORDS: std::sync::RwLock<Option<[String; 4]>> = std::sync::RwLock::new(None);

pub const DEFAULT_SCOPE_WORDS: [&str; 4] = ["g", "y", "f", "folder"];

pub fn set_scope_words(google: &str, youtube: &str, files: &str, folders: &str) {
    if let Ok(mut w) = SCOPE_WORDS.write() {
        *w = Some([google, youtube, files, folders].map(|s| s.trim().to_lowercase()));
    }
}

/// The scope a query starts with, and the query after it: `g hola`, `F informe`, `folder clientes`, `.pdf informe`. The word must
/// be followed by a space (`gato` is a search for gato); an empty word in Settings turns that scope off.
pub fn scoped(query: &str) -> Option<(Scope, &str)> {
    let q = query.trim_start();
    let (first, rest) = q.split_once(' ')?;
    let lower = first.to_lowercase();
    if let Some(ext) = lower.strip_prefix('.') {
        return ((1..=6).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| (Scope::Ext(ext.to_string()), rest.trim_start()));
    }
    let words = SCOPE_WORDS.read().ok().and_then(|w| w.clone()).unwrap_or(DEFAULT_SCOPE_WORDS.map(String::from));
    let scope = [Scope::Google, Scope::YouTube, Scope::Files, Scope::Folders].into_iter().zip(words).find(|(_, w)| !w.is_empty() && *w == lower)?.0;
    Some((scope, rest.trim_start()))
}

/// Whether a name found by the index can be what `scope` asks for, from the name alone: a folder rarely has an extension, a file
/// does (the disk says it for sure afterwards).
pub fn scope_keeps_name(scope: &Scope, name: &str) -> bool {
    let ext = extension(&name.to_lowercase()).map(str::to_string);
    match scope {
        Scope::Google | Scope::YouTube => false,
        Scope::Files => ext.is_some(),
        Scope::Folders => ext.is_none(),
        Scope::Ext(e) => ext.as_deref() == Some(e.as_str()),
    }
}

/// Google's suggestions for what is typed, as its search box shows them while typing (its public suggestion service; asked only
/// once `g ` or `y ` was typed, so nothing else typed in HyperSearch leaves this PC), YouTube's with `youtube`. At most 8; none
/// when it does not answer in time.
pub fn google_suggestions(text: &str, youtube: bool) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let url = format!("https://suggestqueries.google.com/complete/search?client=firefox{}&q={}", if youtube { "&ds=yt" } else { "" }, encode(text));
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_millis(1500))).http_status_as_error(false).build().into();
    let Ok(mut resp) = agent.get(&url).call() else { return Vec::new() };
    let Ok(body) = resp.body_mut().read_to_string() else { return Vec::new() };
    parse_suggestions(&body)
}

/// `["hola",["hola mundo","hola soy german",...]]`: the second element's strings.
pub fn parse_suggestions(body: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return Vec::new() };
    v.get(1)
        .and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).take(8).collect())
        .unwrap_or_default()
}

fn encode(q: &str) -> String {
    q.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Where YouTube searches for `q`.
pub fn youtube_url(q: &str) -> String {
    format!("https://www.youtube.com/results?search_query={}", encode(q))
}

/// Which site's logo a web row shows.
pub fn site_of(url: &str) -> Option<Scope> {
    if url.starts_with("https://www.youtube.com/") {
        Some(Scope::YouTube)
    } else if url.starts_with("https://www.google.com/search") {
        Some(Scope::Google)
    } else {
        None
    }
}

/// The rows of `g ...` (`y ...`): what was typed first, then Google's (YouTube's) suggestions; Enter searches there for the row.
pub fn google_items(text: &str, youtube: bool) -> Vec<Item> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![text.to_string()];
    for s in google_suggestions(text, youtube) {
        if !rows.iter().any(|r| r.eq_ignore_ascii_case(&s)) {
            rows.push(s);
        }
    }
    rows.into_iter()
        .map(|q| Item {
            target: Target::Url { url: if youtube { youtube_url(&q) } else { crate::quick_search::web_url(crate::settings::WebSearch::Google, &q) } },
            detail: if youtube { t!("YouTube'da ara").to_string() } else { t!("Google'da ara").to_string() },
            title: q,
            section: Section::Web,
            score: 0,
        })
        .collect()
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn a_scope_is_a_word_and_a_space() {
        assert_eq!(scoped("g hola soy"), Some((Scope::Google, "hola soy")));
        assert_eq!(scoped("G hola"), Some((Scope::Google, "hola")));
        assert_eq!(scoped("y musica relajante"), Some((Scope::YouTube, "musica relajante")));
        assert_eq!(scoped("f informe"), Some((Scope::Files, "informe")));
        assert_eq!(scoped("Folder clientes"), Some((Scope::Folders, "clientes")));
        assert_eq!(scoped(".PDF informe cb"), Some((Scope::Ext("pdf".into()), "informe cb")));
        assert_eq!(scoped("g "), Some((Scope::Google, "")));
        assert_eq!(scoped("gato"), None);
        assert_eq!(scoped("informe g"), None);
        assert_eq!(scoped(".tar.gz x"), None);
    }

    #[test]
    fn a_scope_keeps_the_names_it_asks_for() {
        assert!(scope_keeps_name(&Scope::Ext("pdf".into()), "Informe CB.PDF"));
        assert!(!scope_keeps_name(&Scope::Ext("pdf".into()), "Informe CB.docx"));
        assert!(scope_keeps_name(&Scope::Folders, "Clientes antiguos") && !scope_keeps_name(&Scope::Folders, "Lista.xlsx"));
        assert!(scope_keeps_name(&Scope::Files, "Lista.xlsx") && !scope_keeps_name(&Scope::Files, "Clientes antiguos"));
    }

    #[test]
    fn google_s_answer_is_read() {
        assert_eq!(parse_suggestions(r#"["hola",["hola mundo","hola soy german"]]"#), ["hola mundo", "hola soy german"]);
        assert!(parse_suggestions("<html>").is_empty());
        assert_eq!(site_of(&youtube_url("hola mundo")), Some(Scope::YouTube));
        assert_eq!(youtube_url("a b"), "https://www.youtube.com/results?search_query=a+b");
        assert_eq!(site_of("https://www.google.com/search?q=x"), Some(Scope::Google));
        assert_eq!(site_of("https://example.com"), None);
    }
}

/// The folders pinned in the sidebar (Settings' pins, or Windows' own: Desktop, Downloads, Documents...), which a search names
/// before any other folder of the same name (the user: "I have several Downloads; the one I want is the one with its quick
/// access, the one I go to all the time").
static PINNED: std::sync::RwLock<Option<Vec<PathBuf>>> = std::sync::RwLock::new(None);

pub fn set_pinned(pins: Option<Vec<PathBuf>>) {
    if let Ok(mut p) = PINNED.write() {
        *p = pins;
    }
}

/// Above any other folder's score: a pinned folder that matches leads the folders.
const PINNED_LIFT: i32 = 5_000;

/// The pinned folders whose name matches `query`: the name on disk (`Downloads`), the name Windows shows for it in its language
/// (`Descargas`), and the app's own (`İndirilenler`). Touches the disk (the shown name): called from the search's worker.
pub fn pinned_matches(query: &str) -> Vec<Item> {
    let q = fold(query.trim());
    if q.chars().count() < 2 {
        return Vec::new();
    }
    let mut out: Vec<Item> = pinned_names()
        .into_iter()
        .filter_map(|(path, names)| {
            let s = names.iter().filter_map(|n| score_with(n, &q, false)).max()?;
            let title = names.get(1).cloned().unwrap_or_else(|| names[0].clone());
            Some(Item {
                score: s + PINNED_LIFT,
                title,
                detail: path.display().to_string(),
                section: Section::Folders,
                target: Target::Path { path, dir: true },
            })
        })
        .collect();
    out.sort_by_key(|i| std::cmp::Reverse(i.score));
    out
}

/// The pinned folders and the names each is found by, read once a minute (not at every letter typed: the shown name reads the
/// folder's desktop.ini).
fn pinned_names() -> Vec<(PathBuf, Vec<String>)> {
    type Kept = Option<(std::time::Instant, Vec<(PathBuf, Vec<String>)>)>;
    static KEPT: std::sync::Mutex<Kept> = std::sync::Mutex::new(None);
    if let Ok(k) = KEPT.lock()
        && let Some((at, v)) = k.as_ref()
        && at.elapsed() < Duration::from_secs(60)
    {
        return v.clone();
    }
    let known = rf_win::known_folders();
    let pins: Vec<PathBuf> = match PINNED.read().ok().and_then(|p| p.clone()) {
        Some(p) => p,
        None => known.iter().map(|(_, p)| p.clone()).collect(),
    };
    let v: Vec<(PathBuf, Vec<String>)> = pins
        .into_iter()
        .map(|path| {
            let mut names = vec![crate::quick_search::file_name(&path)];
            if let Some(l) = rf_win::localized::folder_label(&path, None) {
                names.push(l.to_string());
            }
            if let Some((k, _)) = known.iter().find(|(_, p)| *p == path) {
                names.push(k.title().to_string());
            }
            (path, names)
        })
        .collect();
    if let Ok(mut k) = KEPT.lock() {
        *k = Some((std::time::Instant::now(), v.clone()));
    }
    v
}

/// `pinned` first, and the same folders found again by the file search left out.
pub fn put_pinned_first(items: &mut Vec<Item>, mut pinned: Vec<Item>) {
    if pinned.is_empty() {
        return;
    }
    // the first of them is the best match (above Windows' settings named "Downloads..."), unless what was picked before already is
    if !items.iter().any(|i| i.section == Section::Best) {
        pinned[0].section = Section::Best;
    }
    items.retain(|i| !pinned.iter().any(|p| matches!((&p.target, &i.target), (Target::Path { path: a, .. }, Target::Path { path: b, .. }) if a == b)));
    items.splice(0..0, pinned);
}
