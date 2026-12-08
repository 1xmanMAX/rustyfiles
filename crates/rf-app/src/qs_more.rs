//! More of HyperSearch's sources, beside apps, settings, files and the web (`quick_search.rs`):
//!
//! - **Commands of the system**: lock, sleep, hibernate, sign out, restart, shut down, empty the Recycle Bin. Found by their names in
//!   Turkish, English and Spanish; restart, shut down and sign out ask for a second Enter (`QuickSearch::confirm`).
//! - **PinDesk**: `p ` and what follows goes to PinDesk's launcher, the program behind its Flow Launcher plugin
//!   (`PIXPIN_PRO_PLUGIN_FLOWLAUNCHER`, `pindesk-lanzador`), asked the way Flow asks it (one process per query, the request as a JSON
//!   argument, Flow's result list on stdout). So everything `p` does in Flow (chats, tasks, notes, lessons, the gallery, `p t` a new
//!   task, `p s` the devices, `p = 2x+3=7`) works here with the same words, icons and actions, and stays PinDesk's to change.
//! - **Inside a file**: the lines of a text file that hold the words, or a PDF, Word or PowerPoint document opened in PinDesk's
//!   reader with the words already in its search box.
//!
//! - **Scopes typed first**: `g ` and Google's suggestions as you type, `f ` files only, `folder ` folders only, `.pdf ` one kind of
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

/// Documents PinDesk's reader searches (`abrir` with `buscar`).
pub fn is_document(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "pdf" | "docx" | "doc" | "pptx" | "ppt")
}

/// The most lines listed from one file.
const MAX_LINES: usize = 60;
/// A larger file is not read whole for its lines.
const MAX_TEXT: u64 = 32 * 1024 * 1024;

/// What `text` finds inside `path`: its lines that hold every word, or for a document one row that opens it in PinDesk searching.
pub fn inside(path: &Path, text: &str) -> Vec<Item> {
    let words: Vec<String> = fold(text).split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let name = crate::quick_search::file_name(path);
    if is_document(path) {
        return vec![Item {
            title: format!("\u{201c}{}\u{201d} · {name}", text.trim()),
            detail: if crate::pindesk::installed_cached() { t!("PinDesk'te bu sözcükler aranmış olarak açılır").to_string() } else { t!("Belge açılır (PinDesk ile içinde aranır)").to_string() },
            target: Target::Inside { path: path.to_path_buf(), page: None, line: None, query: text.trim().to_string() },
            section: Section::Inside,
            score: 0,
        }];
    }
    if std::fs::metadata(path).map(|m| m.len() > MAX_TEXT).unwrap_or(true) {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(path) else { return Vec::new() };
    // a file with NUL bytes near its start is not text: no lines to show
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Vec::new();
    }
    let body = String::from_utf8_lossy(&bytes);
    lines_with(&body, &words)
        .into_iter()
        .take(MAX_LINES)
        .map(|(n, line)| Item {
            title: line,
            detail: format!("{} {n} · {name}", t!("Satır")),
            target: Target::Inside { path: path.to_path_buf(), page: None, line: Some(n as u32), query: text.trim().to_string() },
            section: Section::Inside,
            score: 0,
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

/// The lines of `body` (numbered from 1, trimmed and cut to 200 characters) that hold every one of the folded `words`.
pub fn lines_with(body: &str, words: &[String]) -> Vec<(usize, String)> {
    body.lines()
        .enumerate()
        .filter(|(_, l)| {
            let f = fold(l);
            words.iter().all(|w| f.contains(w.as_str()))
        })
        .map(|(i, l)| {
            let t = l.trim();
            let cut: String = t.chars().take(200).collect();
            (i + 1, if cut.len() < t.len() { format!("{cut}…") } else { cut })
        })
        .collect()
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
    items.truncate(MAX_UNDER);
    items
}

const MAX_UNDER: usize = 40;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyword_takes_what_follows_it() {
        assert_eq!(pindesk_query("p t comprar leche"), Some("t comprar leche"));
        assert_eq!(pindesk_query("p"), Some(""));
        assert_eq!(pindesk_query("  P  geometria"), Some("geometria"));
        assert_eq!(pindesk_query("pdf"), None);
        assert_eq!(pindesk_query("presupuesto"), None);
    }

    #[test]
    fn lines_hold_every_word() {
        let body = "Primera línea\nel informe FINAL de obra\n\notra cosa final\n";
        let words: Vec<String> = ["final", "informe"].iter().map(|s| s.to_string()).collect();
        assert_eq!(lines_with(body, &words), vec![(2, "el informe FINAL de obra".to_string())]);
        let one = vec![fold("línea")];
        assert_eq!(lines_with(body, &one), vec![(1, "Primera línea".to_string())]);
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
    Files,
    Folders,
    /// Files of this extension (lowercase, without the dot).
    Ext(String),
}

/// The words of the scopes (Settings → HyperSearch): Google's, the files', the folders'.
static SCOPE_WORDS: std::sync::RwLock<Option<[String; 3]>> = std::sync::RwLock::new(None);

pub const DEFAULT_SCOPE_WORDS: [&str; 3] = ["g", "f", "folder"];

pub fn set_scope_words(google: &str, files: &str, folders: &str) {
    if let Ok(mut w) = SCOPE_WORDS.write() {
        *w = Some([google, files, folders].map(|s| s.trim().to_lowercase()));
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
    let scope = [Scope::Google, Scope::Files, Scope::Folders].into_iter().zip(words).find(|(_, w)| !w.is_empty() && *w == lower)?.0;
    Some((scope, rest.trim_start()))
}

/// Whether a name found by the index can be what `scope` asks for, from the name alone: a folder rarely has an extension, a file
/// does (the disk says it for sure afterwards).
pub fn scope_keeps_name(scope: &Scope, name: &str) -> bool {
    let ext = extension(&name.to_lowercase()).map(str::to_string);
    match scope {
        Scope::Google => false,
        Scope::Files => ext.is_some(),
        Scope::Folders => ext.is_none(),
        Scope::Ext(e) => ext.as_deref() == Some(e.as_str()),
    }
}

/// Google's suggestions for what is typed, as its search box shows them while typing (its public suggestion service; asked only
/// once `g ` was typed, so nothing else typed in HyperSearch leaves this PC). At most 8; none when it does not answer in time.
pub fn google_suggestions(text: &str) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let url = format!("https://suggestqueries.google.com/complete/search?client=firefox&q={}", encode(text));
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

/// The rows of `g ...`: what was typed first, then Google's suggestions; Enter searches Google for the row.
pub fn google_items(text: &str) -> Vec<Item> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![text.to_string()];
    for s in google_suggestions(text) {
        if !rows.iter().any(|r| r.eq_ignore_ascii_case(&s)) {
            rows.push(s);
        }
    }
    rows.into_iter()
        .map(|q| Item {
            target: Target::Url { url: crate::quick_search::web_url(crate::settings::WebSearch::Google, &q) },
            detail: t!("Google'da ara").to_string(),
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
    }
}
