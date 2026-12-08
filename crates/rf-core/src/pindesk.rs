//! PinDesk, read from its disk (read only) and the requests it understands.
//!
//! PinDesk is the companion app that shows files (Space opens them there, it replaced our own preview pane and DirectLook) and
//! keeps chats, tasks and notes. Its Flow Launcher plugin (`PIXPIN_PRO_PLUGIN_FLOWLAUNCHER`, `pindesk-lanzador/src/datos.rs` and
//! `pedido.rs`) is the reference for everything here:
//!
//! * the data root is `%APPDATA%\PinDesk` (or the older `%APPDATA%\PixPinMax`), or the program's own folder when a `pindesk.toml`
//!   lies next to `%LOCALAPPDATA%\Programs\PinDesk\pindesk.exe` (portable);
//! * `proyectos\indice.json` lists the projects (chats), each a folder `proyectos\<id>` with one JSON message per line in
//!   `guardados.jsonl`; a task list is a message of class `MINIAPP` with `miniapp: "tareas"` whose text is Markdown with
//!   `- [ ] task` lines;
//! * nothing is ever written here: a change is asked of the running app with a request (`{"pindesk": 1, "accion": ...}`), which
//!   `rf_win::pindesk` delivers.
//!
//! Every struct reads only the fields it needs, all `#[serde(default)]`, so a new field of the app or the phone breaks nothing.
//! Reading blocks (disk): callers run it on a background executor.

use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The program, where PinDesk's installer puts it (`%LOCALAPPDATA%\Programs\PinDesk\pindesk.exe`), or the older PixPinMax one
/// when only that is there.
pub fn installed_exe() -> Option<PathBuf> {
    let programs = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs");
    Some(newer_or_older(programs.join("PinDesk").join("pindesk.exe"), programs.join("PixPinMax").join("pixpinmax.exe")))
}

fn newer_or_older(new: PathBuf, old: PathBuf) -> PathBuf {
    if !new.is_file() && old.is_file() { old } else { new }
}

/// Whether PinDesk is installed for this user.
pub fn installed() -> bool {
    installed_exe().is_some_and(|e| e.is_file())
}

/// PinDesk's data folder (see the module's notes).
pub fn data_root() -> Option<PathBuf> {
    if let Some(dir) = installed_exe().as_deref().and_then(Path::parent) {
        if dir.join("pindesk.toml").is_file() || dir.join("pixpinmax.toml").is_file() {
            return Some(dir.to_path_buf());
        }
    }
    Some(data_folder_in(Path::new(&std::env::var_os("APPDATA")?)))
}

/// `base\PinDesk`, or `base\PixPinMax` when only that one is there and the app did not leave it behind when it moved.
fn data_folder_in(base: &Path) -> PathBuf {
    let new = base.join("PinDesk");
    let old = base.join("PixPinMax");
    if !new.is_dir() && old.is_dir() && !old.join("MOVIDO-A-PINDESK.txt").is_file() { old } else { new }
}

// --- What is read -------------------------------------------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawIndex {
    proyectos: Vec<RawProject>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct RawProject {
    id: String,
    nombre: String,
    tocado: i64,
    guardados: bool,
    papelera: bool,
    #[serde(rename = "enPapelera")]
    en_papelera: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct RawMessage {
    id: String,
    cuando: i64,
    clase: String,
    texto: Option<String>,
    miniapp: Option<String>,
    #[serde(rename = "enBuzon")]
    en_buzon: bool,
    /// The file of an attachment or a voice note (`voz-1.m4a`).
    nombre: String,
    /// What a voice note says, when it was transcribed.
    transcripcion: Option<String>,
    /// The reminder's time, ms since 1970 in UTC (`recordatorios::CAMPO` of the app, the phone's `Mensaje.recuerdaEn`). Anything
    /// but an integer there means no reminder, as in the app.
    #[serde(rename = "recuerdaEn")]
    recuerda_en: Value,
}

/// What the app shows for the project marked `guardados` (its own saved messages), whatever the index calls it.
pub const SAVED_NAME: &str = "Mensajes guardados";

/// A project (a chat) of PinDesk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    /// The name the app shows.
    pub name: String,
    /// Last change, in milliseconds since 1970.
    pub touched: i64,
    /// The project of the saved messages: requests name it `null`.
    pub saved: bool,
}

impl Project {
    /// The `proyecto` of a request.
    pub fn request_id(&self) -> Value {
        if self.saved { Value::Null } else { Value::String(self.id.clone()) }
    }
}

/// One checkbox of a task list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub project: Project,
    /// The list's message id (`codigo` in requests) and its title.
    pub list: String,
    pub list_title: String,
    /// Its number among the list's checkboxes, from 0 (`indice` of `marcar_tarea`).
    pub index: usize,
    pub text: String,
    pub done: bool,
    /// When the list last changed (ms).
    pub when: i64,
}

/// The projects in the index that are in use (not in the bin, with a folder), most recently touched first.
pub fn projects(root: &Path) -> Vec<Project> {
    let base = root.join("proyectos");
    let index = std::fs::read_to_string(base.join("indice.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<RawIndex>(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();
    let mut out: Vec<Project> = index
        .proyectos
        .into_iter()
        .filter(|p| !(p.id.is_empty() || p.papelera || p.en_papelera || p.id.contains(['/', '\\', '.'])) && base.join(&p.id).is_dir())
        .map(|p| Project {
            name: if p.guardados { SAVED_NAME.to_string() } else { p.nombre.trim().to_string() },
            id: p.id,
            touched: p.tocado,
            saved: p.guardados,
        })
        .collect();
    out.sort_by(|a, b| b.touched.cmp(&a.touched));
    out
}

/// Every task of every list in `root`, the open ones first (newest list first), then the done ones.
pub fn tasks(root: &Path) -> Vec<Task> {
    let mut out = Vec::new();
    for project in projects(root) {
        for m in messages(root, &project).into_iter().filter(is_task_list) {
            let doc = m.texto.as_deref().unwrap_or("");
            let title = document_title(doc);
            for (index, (text, done)) in doc.lines().filter_map(checkbox).enumerate() {
                out.push(Task {
                    project: project.clone(),
                    list: m.id.clone(),
                    list_title: title.clone(),
                    index,
                    text: task_text(&text),
                    done,
                    when: m.cuando,
                });
            }
        }
    }
    out.sort_by(|a, b| a.done.cmp(&b.done).then(b.when.cmp(&a.when)).then(a.index.cmp(&b.index)));
    out
}

/// The messages of a project's chat (`guardados.jsonl`, one JSON message per line); a broken line is skipped, as the app does.
fn messages(root: &Path, project: &Project) -> Vec<RawMessage> {
    let Ok(text) = std::fs::read_to_string(root.join("proyectos").join(&project.id).join("guardados.jsonl")) else { return Vec::new() };
    text.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .filter(|l| !l.is_empty())
        .filter_map(|l| serde_json::from_str::<RawMessage>(l).ok())
        .filter(|m| !m.id.is_empty())
        .collect()
}

/// A task list that is in the chat (one in the drop box is not shown by the app's task window either).
fn is_task_list(m: &RawMessage) -> bool {
    !m.en_buzon && m.clase == "MINIAPP" && m.miniapp.as_deref() == Some("tareas")
}

/// The document's title: `# Title` on its first line (the app's `mini::titulo`).
pub fn document_title(doc: &str) -> String {
    let first = doc.split('\n').next().unwrap_or("").trim();
    let hashes = first.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) || !first[hashes..].starts_with([' ', '\t']) {
        return String::new();
    }
    first[hashes..].trim().to_string()
}

/// `- [ ] text` / `* [x] text`: the text and whether it is done.
fn checkbox(line: &str) -> Option<(String, bool)> {
    let rest = line.trim_start().strip_prefix(['-', '*', '+'])?;
    if !rest.starts_with([' ', '\t']) {
        return None;
    }
    let rest = rest.trim_start().strip_prefix('[')?;
    let mark = rest.chars().next()?;
    let rest = rest.get(mark.len_utf8()..)?.strip_prefix(']')?;
    let done = match mark {
        'x' | 'X' => true,
        ' ' => false,
        _ => return None,
    };
    Some((rest.trim().to_string(), done))
}

/// A task's text for a line on screen: without its creation date (`➕ YYYY-MM-DD` at the end) and with each image
/// (`![img 01](pixpin:files/…)`) shown as its label (`[img 01]`).
fn task_text(text: &str) -> String {
    let mut t = text.trim_end().to_string();
    if let Some(i) = t.rfind('\u{2795}') {
        let date = t[i + '\u{2795}'.len_utf8()..].trim();
        if date.len() == 10 && date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-' {
            t.truncate(i);
        }
    }
    let mut out = String::new();
    let mut rest = t.as_str();
    while let Some(i) = rest.find("![") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find("](").and_then(|c| after[c + 2..].find(')').map(|e| (c, c + 2 + e + 1))) {
            Some((c, end)) if !after[..c].contains(']') => {
                let alt = after[..c].trim();
                out.push('[');
                out.push_str(if alt.is_empty() { "img" } else { alt });
                out.push(']');
                rest = &after[end..];
            }
            _ => {
                out.push_str("![");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

// --- Requests ---------------------------------------------------------------------------------------------------------------

/// A request: `{"pindesk": 1, "accion": action, ...fields}`.
pub fn request(action: &str, fields: Value) -> Value {
    let mut r = json!({ "pindesk": 1, "accion": action });
    if let (Some(r), Value::Object(f)) = (r.as_object_mut(), fields) {
        r.extend(f);
    }
    r
}

/// Show a file in PinDesk's viewer (what Space does).
pub fn open_file(path: &Path) -> Value {
    request("abrir", json!({ "que": { "tipo": "fichero", "ruta": path.to_string_lossy() } }))
}

/// Pin a file on top of every window.
pub fn pin(path: &Path) -> Value {
    request("pinear", json!({ "ruta": path.to_string_lossy() }))
}

/// Open a project's chat.
pub fn open_project(project: &Project) -> Value {
    request("abrir", json!({ "que": { "tipo": "proyecto", "proyecto": project.request_id() } }))
}

/// Write down a task; the app reads the date, the urgency and the #tags from the text.
pub fn add_task(text: &str) -> Value {
    request("anadir_tarea", json!({ "texto": text }))
}

/// Tick or untick a task.
pub fn mark_task(task: &Task, done: bool) -> Value {
    request("marcar_tarea", json!({ "proyecto": task.project.request_id(), "codigo": task.list, "indice": task.index, "hecha": done }))
}

/// A new note in the saved messages.
pub fn new_note(text: &str) -> Value {
    request("nota_nueva", json!({ "texto": text, "proyecto": Value::Null }))
}

/// One of the app's windows: `tareas`, `galeria`, `lecciones`, `clase`.
pub fn window(which: &str) -> Value {
    request("ventana", json!({ "cual": which }))
}

/// The main window.
pub fn main_window() -> Value {
    request("ventana_principal", json!({}))
}

/// The floating box that takes dropped files, for the saved messages.
pub fn drop_box() -> Value {
    request("soltar", json!({ "proyecto": Value::Null }))
}

// --- Files to a chat or a device ---------------------------------------------------------------------------------------------

/// Whether PinDesk takes the file as an image (shown in the message) rather than as an attachment: the extensions its
/// Flow Launcher plugin sends as `imagenes`.
fn is_image(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp"))
}

/// `texto`, `imagenes` and `archivos` of a request that carries files: each file is a token in the text (`[img 01]` for an
/// image, `[archivo 01]` for anything else, numbered within its kind) and its path in the matching list, as the plugin's
/// `imagenes::con_imagenes` sends them.
fn with_files(fields: Value, paths: &[PathBuf]) -> Value {
    let (mut images, mut files, mut tokens) = (Vec::new(), Vec::new(), Vec::new());
    for p in paths {
        let path = p.to_string_lossy().to_string();
        if is_image(p) {
            images.push(path);
            tokens.push(format!("[img {:02}]", images.len()));
        } else {
            files.push(path);
            tokens.push(format!("[archivo {:02}]", files.len()));
        }
    }
    let mut f = fields;
    f["texto"] = json!(tokens.join(" "));
    if !images.is_empty() {
        f["imagenes"] = json!(images);
    }
    if !files.is_empty() {
        f["archivos"] = json!(files);
    }
    f
}

/// Send files to a chat, as attachments of one message (images shown in it).
pub fn send_to_chat(project: &Project, paths: &[PathBuf]) -> Value {
    request("chat", with_files(json!({ "proyecto": project.request_id() }), paths))
}

/// What `aparato` takes for every device of the group.
pub const ALL_DEVICES: &str = "todos";

/// Send files to a device of the sync group (or [`ALL_DEVICES`]): it gets them in what it has open.
pub fn send_to_device(device: &str, paths: &[PathBuf]) -> Value {
    request("enviar_al_movil", with_files(json!({ "aparato": device }), paths))
}

/// Sync with a device (or [`ALL_DEVICES`]): what it has new comes to this PC.
pub fn sync(device: &str) -> Value {
    request("sincronizar", json!({ "aparato": device }))
}

/// A device of PinDesk's sync group (not this PC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Whether it answered PinDesk's last check (a check older than 3 minutes says nothing: `None`).
    pub online: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawMember {
    id: String,
    nombre: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawIdentity {
    yo: RawMember,
    codigo: Option<String>,
    miembros: Vec<RawMember>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawSyncState {
    cuando: i64,
    responden: std::collections::BTreeMap<String, bool>,
}

/// The other devices of the sync group (`sincro\identidad.json`, with `sincro\estado.json` for who answers), the ones online
/// first; empty when this PC is in no group. `now` is in ms since 1970.
pub fn devices(root: &Path, now: i64) -> Vec<Device> {
    let sync = root.join("sincro");
    let Some(id) = std::fs::read_to_string(sync.join("identidad.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<RawIdentity>(t.trim_start_matches('\u{feff}')).ok())
    else {
        return Vec::new();
    };
    if id.codigo.as_deref().is_none_or(|c| c.trim().is_empty()) {
        return Vec::new();
    }
    let state: RawSyncState = std::fs::read_to_string(sync.join("estado.json"))
        .ok()
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();
    // PinDesk checks every minute while running: an older answer may no longer hold
    let fresh = state.cuando > 0 && now - state.cuando <= 3 * 60_000;
    let mut out: Vec<Device> = id
        .miembros
        .into_iter()
        .filter(|m| !m.id.is_empty() && m.id != id.yo.id)
        .map(|m| Device {
            online: if fresh { state.responden.get(&m.id).copied() } else { None },
            name: if m.nombre.trim().is_empty() { m.id.clone() } else { m.nombre.trim().to_string() },
            id: m.id,
        })
        .collect();
    out.sort_by(|a, b| (b.online == Some(true)).cmp(&(a.online == Some(true))).then_with(|| a.name.cmp(&b.name)));
    out
}

// --- Work groups -------------------------------------------------------------------------------------------------------------
//
// PinDesk's work groups (`grupos_ventanas.rs` of the app, `pindesk_store::grupos_de_trabajo`): a named set of pins and viewer
// windows (a PDF, a drawing, a model, a note...) that opens again where each was. They live in `<root>\grupos-de-ventanas.json`,
// version 2 an object `{version, actual, grupos: [{id, nombre, miembros: [{clase: {clase: "lector", ruta}, visible, ...}],
// guardado}]}`, version 1 a bare list of groups whose members were called `ventanas`. The app writes the file; here it is only read,
// and a change (add files, open, close) is a request.

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawGroups {
    actual: Option<String>,
    grupos: Vec<RawGroup>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawGroup {
    id: String,
    nombre: String,
    #[serde(alias = "ventanas")]
    miembros: Vec<RawGroupMember>,
    guardado: i64,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct RawGroupMember {
    clase: RawMemberKind,
    visible: bool,
}

impl Default for RawGroupMember {
    // a member without `visible` (the version 1 file) is shown, as the app reads it
    fn default() -> Self {
        RawGroupMember { clase: RawMemberKind::default(), visible: true }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawMemberKind {
    /// `lector` (a document in its viewer), `lienzo`, `nota`, `pin`, or one a newer app knows.
    clase: String,
    ruta: Option<String>,
}

/// A saved work group of PinDesk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkGroup {
    pub id: String,
    /// What requests name it by.
    pub name: String,
    /// How many members it has, and how many of them open with it (the rest are hidden for a while).
    pub members: usize,
    pub visible: usize,
    /// The documents among its members (the files a viewer shows), for a tooltip.
    pub files: Vec<PathBuf>,
    /// Last change, ms since 1970.
    pub saved: i64,
    /// The group Ctrl+G adds to in PinDesk (the one used last).
    pub current: bool,
}

/// The file of the work groups.
fn groups_file(root: &Path) -> PathBuf {
    root.join("grupos-de-ventanas.json")
}

/// The groups in a groups file's text, the one changed last first; a file that cannot be read is no groups (as in the app).
pub fn parse_work_groups(text: &str) -> Vec<WorkGroup> {
    let text = text.trim_start_matches('\u{feff}');
    let raw = match serde_json::from_str::<RawGroups>(text) {
        Ok(g) => g,
        Err(_) => RawGroups { actual: None, grupos: serde_json::from_str::<Vec<RawGroup>>(text).unwrap_or_default() },
    };
    let mut out: Vec<WorkGroup> = raw
        .grupos
        .into_iter()
        .filter(|g| !g.nombre.trim().is_empty())
        .map(|g| WorkGroup {
            current: raw.actual.as_deref() == Some(g.id.as_str()),
            members: g.miembros.len(),
            visible: g.miembros.iter().filter(|m| m.visible).count(),
            files: g
                .miembros
                .iter()
                .filter(|m| m.clase.clase == "lector")
                .filter_map(|m| m.clase.ruta.as_deref().filter(|r| !r.is_empty()).map(PathBuf::from))
                .collect(),
            name: g.nombre.trim().to_string(),
            id: g.id,
            saved: g.guardado,
        })
        .collect();
    out.sort_by(|a, b| b.saved.cmp(&a.saved));
    out
}

/// PinDesk's work groups (see above), the one changed last first.
pub fn work_groups(root: &Path) -> Vec<WorkGroup> {
    std::fs::read_to_string(groups_file(root)).map(|t| parse_work_groups(&t)).unwrap_or_default()
}

/// Add files to a work group: the group named `name`, or a new one PinDesk names when `name` is `None`. PinDesk opens each in its
/// viewer and keeps where it is.
pub fn group_add(paths: &[PathBuf], name: Option<&str>) -> Value {
    let mut f = json!({ "operacion": "anadir", "rutas": paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>() });
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        f["nombre"] = json!(n);
    }
    request("grupo", f)
}

/// Open a work group: its visible members come back where they were.
pub fn group_open(name: &str) -> Value {
    request("grupo", json!({ "operacion": "abrir", "nombre": name }))
}

/// Close a work group's windows (PinDesk notes where each was first).
pub fn group_close(name: &str) -> Value {
    request("grupo", json!({ "operacion": "cerrar", "nombre": name }))
}

/// Pin what the clipboard holds (a picture, text, copied files) on top of every window.
pub fn pin_clipboard() -> Value {
    request("pinear_portapapeles", json!({}))
}

// --- Captures --------------------------------------------------------------------------------------------------------------
//
// PinDesk's screen captures (`galeria_capturas.rs` of the app): the files of `<root>\capturas` (png, jpg, jpeg, bmp, gif, webp,
// mp4), the newest first. The text Windows' OCR read in each is kept by the app in its gallery's cache, `<root>\cache\galeria\
// <stem>-<modified s>-<bytes>.txt` (beside the thumbnail of the same name, `.png`): the name changes when the capture does, so an old
// text is never taken for a new capture. That text is what the gallery's search finds; here it is read, never made (OCR is the
// app's).

/// The extensions the gallery lists.
const CAPTURE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "bmp", "gif", "webp", "mp4"];

/// A capture of PinDesk's gallery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub path: PathBuf,
    /// Last change, whole seconds since 1970 (what names its cache files) and ms (for a list's entry).
    pub modified_s: u64,
    pub modified_ms: i64,
    pub size: u64,
}

impl Capture {
    /// Whether it is a video (no picture, no text).
    pub fn is_video(&self) -> bool {
        self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
    }

    /// The file name of what the gallery keeps of it (`<stem>-<s>-<bytes>.<ext>`).
    fn cache_name(&self, ext: &str) -> String {
        let stem = self.path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        format!("{stem}-{}-{}.{ext}", self.modified_s, self.size)
    }
}

/// The folder of the captures.
pub fn captures_folder(root: &Path) -> PathBuf {
    root.join("capturas")
}

/// The gallery's cache (thumbnails and read text).
fn gallery_cache(root: &Path) -> PathBuf {
    root.join("cache").join("galeria")
}

/// The captures, newest first (at equal times by name, backwards, as the gallery sorts them); `most` of them at most. A missing
/// folder is no captures; an empty file is one still being written and is left out, as in the gallery.
pub fn captures(root: &Path, most: usize) -> Vec<Capture> {
    let Ok(list) = std::fs::read_dir(captures_folder(root)) else { return Vec::new() };
    let mut v: Vec<Capture> = list
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
            if !CAPTURE_EXTENSIONS.contains(&ext.as_str()) {
                return None;
            }
            let meta = e.metadata().ok().filter(|m| m.is_file() && m.len() > 0)?;
            let since = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
            Some(Capture { path, modified_s: since.as_secs(), modified_ms: since.as_millis() as i64, size: meta.len() })
        })
        .collect();
    v.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then_with(|| b.path.cmp(&a.path)));
    v.truncate(most);
    v
}

/// The text PinDesk read in a capture (empty when it has not been read yet, or there is none).
pub fn capture_text(root: &Path, capture: &Capture) -> String {
    if capture.is_video() {
        return String::new();
    }
    std::fs::read_to_string(gallery_cache(root).join(capture.cache_name("txt"))).unwrap_or_default()
}

/// Lower case without accents (and the Turkish dotless i as i): what the search compares. OCR text loses or mistakes accents.
pub fn fold(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    s.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ı' { 'i' } else { c })
        .collect()
}

/// The captures with their text folded once, for a search at every keystroke.
#[derive(Debug, Clone, Default)]
pub struct CaptureIndex {
    items: Vec<(Capture, String, String, String)>,
}

/// A capture a search found: with a piece of its text around what was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureHit {
    pub capture: Capture,
    pub snippet: String,
    pub score: i32,
}

impl CaptureIndex {
    /// Reads every capture's text from the gallery's cache (blocks: disk).
    pub fn read(root: &Path) -> Self {
        let items = captures(root, usize::MAX)
            .into_iter()
            .filter(|c| !c.is_video())
            .map(|c| {
                let text = capture_text(root, &c).split_whitespace().collect::<Vec<_>>().join(" ");
                let name = c.path.file_name().map(|n| fold(&n.to_string_lossy())).unwrap_or_default();
                (c, fold(&text), name, text)
            })
            .collect();
        CaptureIndex { items }
    }

    /// From captures and their texts (tests, and a caller that has them already).
    pub fn from_texts(items: Vec<(Capture, String)>) -> Self {
        let items = items
            .into_iter()
            .map(|(c, text)| {
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let name = c.path.file_name().map(|n| fold(&n.to_string_lossy())).unwrap_or_default();
                (c, fold(&text), name, text)
            })
            .collect();
        CaptureIndex { items }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The captures whose text (or name) has every word of `query`, the best first (a word found at a word's start counts more,
    /// in the name more still), the newest first among equals; `most` at most. Words shorter than two letters are not looked for:
    /// a single letter is in every capture's text.
    pub fn search(&self, query: &str, most: usize) -> Vec<CaptureHit> {
        let words: Vec<String> = fold(query).split_whitespace().filter(|w| w.chars().count() >= 2).map(str::to_string).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<CaptureHit> = self
            .items
            .iter()
            .filter_map(|(c, folded, name, text)| {
                let mut score = 0;
                for w in &words {
                    score += if name.contains(w.as_str()) {
                        30
                    } else if let Some(at) = word_start(folded, w) {
                        20 - (at / 200).min(5) as i32
                    } else if folded.contains(w.as_str()) {
                        10
                    } else {
                        return None;
                    };
                }
                Some(CaptureHit { capture: c.clone(), snippet: snippet(text, &words[0]), score })
            })
            .collect();
        hits.sort_by(|a, b| b.score.cmp(&a.score).then(b.capture.modified_ms.cmp(&a.capture.modified_ms)));
        hits.truncate(most);
        hits
    }
}

/// Where `w` begins a word of the folded `text`, if it does somewhere.
fn word_start(text: &str, w: &str) -> Option<usize> {
    text.match_indices(w).map(|(i, _)| i).find(|&i| i == 0 || !text[..i].chars().last().is_some_and(char::is_alphanumeric))
}

/// A few words of `text` around the first word that has `w` (folded), with "…" where it was cut.
fn snippet(text: &str, w: &str) -> String {
    let words: Vec<&str> = text.split(' ').filter(|s| !s.is_empty()).collect();
    let Some(at) = words.iter().position(|x| fold(x).contains(w)) else {
        // found in the name only: the text's beginning
        let mut s: String = words.iter().take(10).copied().collect::<Vec<_>>().join(" ");
        if words.len() > 10 {
            s.push('…');
        }
        return s;
    };
    let from = at.saturating_sub(4);
    let to = (at + 7).min(words.len());
    let mut s = words[from..to].join(" ");
    if from > 0 {
        s.insert(0, '…');
    }
    if to < words.len() {
        s.push('…');
    }
    s
}

// --- Reminders ---------------------------------------------------------------------------------------------------------------
//
// What PinDesk will remind of (`recordatorios.rs` and `tareas.rs` of the app): there is no file of alarms. A message of a chat (a
// note, a voice note...) carries its time in `recuerdaEn` (ms since 1970, UTC, the phone's field); a task carries it in its text as
// `⏰ YYYY-MM-DD HH:MM`, local time, and stops reminding once ticked off. A reminder that went off stays in the message, so only the
// ones of the last [`OVERDUE_KEPT_MS`] and the coming ones are pending here.

/// How long after its time a reminder is still shown as pending (overdue).
pub const OVERDUE_KEPT_MS: i64 = 2 * 24 * 3600 * 1000;

/// What a reminder is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderKind {
    /// A task of a list: "Done" ticks it off.
    Task,
    /// A voice note with a time.
    Voice,
    /// Another message with a time (a note, a picture, a file).
    Message,
}

/// A pending reminder of PinDesk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    pub project: Project,
    /// The message with the time (for a task, its list's message).
    pub message: String,
    /// A task's number in its list, from 0.
    pub task: Option<usize>,
    pub kind: ReminderKind,
    pub text: String,
    /// When it goes off, ms since 1970 in UTC.
    pub when: i64,
}

/// The local time (ms since 1970, as if it were UTC) of a task's `⏰ YYYY-MM-DD HH:MM`, and where the mark begins.
fn task_time(text: &str) -> Option<(usize, i64)> {
    let i = text.rfind('\u{23f0}')?;
    let rest = text[i + '\u{23f0}'.len_utf8()..].trim_start();
    let b = rest.as_bytes();
    if b.len() < 16 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' {
        return None;
    }
    let num = |a: usize, z: usize| rest.get(a..z).and_then(|s| s.parse::<u32>().ok());
    let date = chrono::NaiveDate::from_ymd_opt(num(0, 4)? as i32, num(5, 7)?, num(8, 10)?)?;
    let at = date.and_hms_opt(num(11, 13)?, num(14, 16)?, 0)?;
    Some((i, at.and_utc().timestamp_millis()))
}

/// The pending reminders (see above), the soonest first. `now` is UTC ms; `local_offset_ms` is how far the local clock is ahead of
/// UTC (what a task's local time is turned into UTC with).
pub fn reminders(root: &Path, now: i64, local_offset_ms: i64) -> Vec<Reminder> {
    let mut out = Vec::new();
    for project in projects(root) {
        for m in messages(root, &project) {
            if is_task_list(&m) {
                let doc = m.texto.as_deref().unwrap_or("");
                for (index, (text, done)) in doc.lines().filter_map(checkbox).enumerate() {
                    let Some((at, local)) = task_time(&text).filter(|_| !done) else { continue };
                    out.push(Reminder {
                        project: project.clone(),
                        message: m.id.clone(),
                        task: Some(index),
                        kind: ReminderKind::Task,
                        text: task_text(&text[..at]),
                        when: local - local_offset_ms,
                    });
                }
            } else if let Some(when) = m.recuerda_en.as_i64() {
                let voice = m.clase == "VOZ";
                // what the app shows: the transcription, the text, the file's name
                let text = [m.transcripcion.as_deref().unwrap_or(""), m.texto.as_deref().unwrap_or(""), m.nombre.as_str()]
                    .into_iter()
                    .map(str::trim)
                    .find(|t| !t.is_empty())
                    .unwrap_or("");
                out.push(Reminder {
                    project: project.clone(),
                    message: m.id.clone(),
                    task: None,
                    kind: if voice { ReminderKind::Voice } else { ReminderKind::Message },
                    text: task_text(text.lines().next().unwrap_or("")),
                    when,
                });
            }
        }
    }
    out.retain(|r| r.when >= now - OVERDUE_KEPT_MS);
    out.sort_by(|a, b| a.when.cmp(&b.when).then_with(|| a.message.cmp(&b.message)));
    out
}

/// "Snooze": the reminder goes off again in `minutes` (the "+10 min" of PinDesk's notification).
pub fn snooze(r: &Reminder, minutes: u32) -> Value {
    let mut f = json!({ "proyecto": r.project.request_id(), "mensaje": r.message, "minutos": minutes });
    if let Some(i) = r.task {
        f["indice"] = json!(i);
    }
    request("posponer", f)
}

/// "Done" of a task's reminder: the task is ticked off (a message's reminder has no such request).
pub fn reminder_done(r: &Reminder) -> Option<Value> {
    let i = r.task?;
    Some(request("marcar_tarea", json!({ "proyecto": r.project.request_id(), "codigo": r.message, "indice": i, "hecha": true })))
}

/// Open the message of a reminder in its chat.
pub fn open_message(project: &Project, message: &str) -> Value {
    request("abrir", json!({ "que": { "tipo": "mensaje", "proyecto": project.request_id(), "codigo": message } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rf-pindesk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("proyectos")).unwrap();
        d
    }

    fn project(root: &Path, id: &str, lines: &[Value]) {
        let dir = root.join("proyectos").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(dir.join("guardados.jsonl"), text.join("\n")).unwrap();
    }

    #[test]
    fn tasks_come_from_the_task_lists_open_ones_first() {
        let r = root("tasks");
        std::fs::write(
            r.join("proyectos").join("indice.json"),
            json!({ "proyectos": [
                { "id": "P1", "nombre": " Obra ", "tocado": 5 },
                { "id": "G", "nombre": "x", "tocado": 9, "guardados": true },
                { "id": "B", "nombre": "bin", "tocado": 10, "papelera": true },
            ] })
            .to_string(),
        )
        .unwrap();
        project(&r, "P1", &[
            json!({ "id": "t1", "cuando": 100, "clase": "MINIAPP", "miniapp": "tareas", "texto": "# Compra\n- [x] pan\n- [ ] leche ➕ 2026-10-02\nno es tarea\n* [ ] foto ![img 01](pixpin:files/a.png) aquí" }),
            json!({ "id": "n1", "cuando": 200, "clase": "TEXTO", "texto": "- [ ] not a list" }),
            json!({ "id": "t2", "cuando": 300, "clase": "MINIAPP", "miniapp": "tareas", "texto": "- [ ] llamar", "enBuzon": true }),
        ]);
        project(&r, "G", &[json!({ "id": "t3", "cuando": 50, "clase": "MINIAPP", "miniapp": "tareas", "texto": "- [ ] idea" })]);
        project(&r, "B", &[json!({ "id": "t4", "cuando": 999, "clase": "MINIAPP", "miniapp": "tareas", "texto": "- [ ] gone" })]);
        std::fs::write(r.join("proyectos").join("P1").join("broken"), "").unwrap();

        let ps = projects(&r);
        assert_eq!(ps.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), [SAVED_NAME, "Obra"]);
        let t = tasks(&r);
        let texts: Vec<(&str, bool)> = t.iter().map(|t| (t.text.as_str(), t.done)).collect();
        assert_eq!(texts, [("leche", false), ("foto [img 01] aquí", false), ("idea", false), ("pan", true)]);
        assert_eq!(t[0].list_title, "Compra");
        assert_eq!(t[0].index, 1);
        assert_eq!(mark_task(&t[0], true), json!({ "pindesk": 1, "accion": "marcar_tarea", "proyecto": "P1", "codigo": "t1", "indice": 1, "hecha": true }));
        // the saved messages are `null` in a request
        assert_eq!(mark_task(&t[2], true)["proyecto"], Value::Null);
        let _ = std::fs::remove_dir_all(&r);
    }

    #[test]
    fn no_index_means_nothing() {
        let r = root("empty");
        assert!(projects(&r).is_empty());
        assert!(tasks(&r).is_empty());
        let _ = std::fs::remove_dir_all(&r);
    }

    #[test]
    fn titles_need_a_hash_and_a_blank() {
        assert_eq!(document_title("# Viaje\n- [ ] x"), "Viaje");
        assert_eq!(document_title("#Viaje"), "");
        assert_eq!(document_title("- [ ] x"), "");
    }

    #[test]
    fn requests_are_versioned_json() {
        assert_eq!(open_file(Path::new("C:/a b/c.pdf")), json!({ "pindesk": 1, "accion": "abrir", "que": { "tipo": "fichero", "ruta": "C:/a b/c.pdf" } }));
        assert_eq!(add_task("pan mañana"), json!({ "pindesk": 1, "accion": "anadir_tarea", "texto": "pan mañana" }));
        assert_eq!(window("tareas")["cual"], "tareas");
    }

    #[test]
    fn the_older_data_folder_is_used_only_when_it_was_not_left_behind() {
        let r = root("folders");
        assert_eq!(data_folder_in(&r), r.join("PinDesk"));
        std::fs::create_dir_all(r.join("PixPinMax")).unwrap();
        assert_eq!(data_folder_in(&r), r.join("PixPinMax"));
        std::fs::write(r.join("PixPinMax").join("MOVIDO-A-PINDESK.txt"), "").unwrap();
        assert_eq!(data_folder_in(&r), r.join("PinDesk"));
        let _ = std::fs::remove_dir_all(&r);
    }

    #[test]
    fn files_go_as_tokens_images_apart() {
        let saved = Project { id: "g".into(), name: SAVED_NAME.into(), touched: 0, saved: true };
        let r = send_to_chat(&saved, &[PathBuf::from("C:\\a\\x.PNG"), PathBuf::from("C:\\a\\doc.pdf"), PathBuf::from("C:\\a\\y.jpg")]);
        assert_eq!(r["accion"], "chat");
        assert_eq!(r["proyecto"], Value::Null);
        assert_eq!(r["texto"], "[img 01] [archivo 01] [img 02]");
        assert_eq!(r["imagenes"], json!(["C:\\a\\x.PNG", "C:\\a\\y.jpg"]));
        assert_eq!(r["archivos"], json!(["C:\\a\\doc.pdf"]));
        let d = send_to_device(ALL_DEVICES, &[PathBuf::from("C:\\a\\doc.pdf")]);
        assert_eq!(d["accion"], "enviar_al_movil");
        assert_eq!(d["aparato"], "todos");
        assert!(d.get("imagenes").is_none());
    }

    #[test]
    fn devices_of_the_group() {
        let r = root("devices");
        assert!(devices(&r, 0).is_empty());
        std::fs::create_dir_all(r.join("sincro")).unwrap();
        std::fs::write(
            r.join("sincro").join("identidad.json"),
            json!({"yo":{"id":"pc"},"codigo":"ABC","miembros":[{"id":"pc","nombre":"PC"},{"id":"m1","nombre":"Móvil"},{"id":"t1","nombre":"Tablet"}]}).to_string(),
        )
        .unwrap();
        std::fs::write(r.join("sincro").join("estado.json"), json!({"cuando":1000,"responden":{"t1":true,"m1":false}}).to_string()).unwrap();
        let d = devices(&r, 2000);
        assert_eq!(d.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["t1", "m1"]);
        assert_eq!(d[0].online, Some(true));
        // an old check says nothing
        assert!(devices(&r, 1000 + 10 * 60_000).iter().all(|d| d.online.is_none()));
        let _ = std::fs::remove_dir_all(&r);
    }
    #[test]
    fn work_groups_of_both_versions_with_fields_more_and_less() {
        // version 2, with fields this reader does not know and members of every kind
        let v2 = json!({
            "version": 2, "actual": "g-2", "nuevo": [1, 2],
            "grupos": [
                { "id": "g-1", "nombre": " Obra ", "guardado": 5, "miembros": [
                    { "clase": { "clase": "lector", "ruta": "C:\\a.pdf" }, "colocacion": { "mostrar": 1 }, "escala_por_cien": 125, "visible": true },
                    { "clase": { "clase": "pin", "entrada": 9 }, "pin": { "x": 1 }, "visible": false },
                    { "clase": { "clase": "nota", "destino": { "Mensaje": { "proyecto": "p1", "codigo": "U1" } } } },
                ] },
                { "id": "g-2", "nombre": "Tesis", "guardado": 9, "miembros": [{ "clase": { "clase": "lienzo", "proyecto": "p", "referencia": "d" }, "otra": true }] },
                { "id": "g-3", "nombre": "  ", "miembros": [] },
                { "id": "g-4", "nombre": "Vacío" },
            ]
        });
        let g = parse_work_groups(&format!("\u{feff}{v2}"));
        assert_eq!(g.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Tesis", "Obra", "Vacío"]);
        assert!(g[0].current && !g[1].current);
        assert_eq!((g[1].members, g[1].visible), (3, 2));
        assert_eq!(g[1].files, [PathBuf::from("C:\\a.pdf")]);
        assert_eq!(g[2].members, 0);
        // version 1: a list of groups with `ventanas`, no `visible`
        let v1 = r#"[{"id":"g-1","nombre":"Obra","guardado":1,"ventanas":[{"clase":{"clase":"lector","ruta":"C:\\a.pdf"},"colocacion":{"mostrar":1}}]}]"#;
        let g = parse_work_groups(v1);
        assert_eq!((g[0].name.as_str(), g[0].members, g[0].visible), ("Obra", 1, 1));
        // broken: no groups
        assert!(parse_work_groups("{ not json").is_empty());
        assert!(parse_work_groups("").is_empty());
    }

    #[test]
    fn group_and_clipboard_requests() {
        let r = group_add(&[PathBuf::from("C:\\a.pdf"), PathBuf::from("C:\\b.dwg")], Some(" Obra "));
        assert_eq!(r, json!({ "pindesk": 1, "accion": "grupo", "operacion": "anadir", "rutas": ["C:\\a.pdf", "C:\\b.dwg"], "nombre": "Obra" }));
        assert!(group_add(&[PathBuf::from("C:\\a.pdf")], None).get("nombre").is_none());
        assert_eq!(group_open("Obra"), json!({ "pindesk": 1, "accion": "grupo", "operacion": "abrir", "nombre": "Obra" }));
        assert_eq!(group_close("Obra")["operacion"], "cerrar");
        assert_eq!(pin_clipboard(), json!({ "pindesk": 1, "accion": "pinear_portapapeles" }));
    }

    fn capture(name: &str, s: u64) -> Capture {
        Capture { path: PathBuf::from(format!("C:\\d\\capturas\\{name}")), modified_s: s, modified_ms: s as i64 * 1000, size: 10 }
    }

    #[test]
    fn captures_and_their_text_come_from_the_gallery_and_its_cache() {
        let r = root("captures");
        assert!(captures(&r, 10).is_empty());
        let dir = captures_folder(&r);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("captura-20261201-100000.png"), b"png").unwrap();
        std::fs::write(dir.join("vacia.png"), b"").unwrap();
        std::fs::write(dir.join("leeme.txt"), b"x").unwrap();
        std::fs::write(dir.join("clip.mp4"), b"mp4").unwrap();
        let c = captures(&r, 10);
        assert_eq!(c.len(), 2);
        let png = c.iter().find(|c| !c.is_video()).unwrap().clone();
        assert_eq!(capture_text(&r, &png), "");
        let cache = r.join("cache").join("galeria");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join(format!("captura-20261201-100000-{}-3.txt", png.modified_s)), "Factura\nJR. ANTISUYO 123").unwrap();
        assert_eq!(capture_text(&r, &png), "Factura\nJR. ANTISUYO 123");
        let idx = CaptureIndex::read(&r);
        assert_eq!(idx.len(), 1);
        assert_eq!(idx.search("antisuyo", 5)[0].snippet, "Factura JR. ANTISUYO 123");
        assert_eq!(captures(&r, 1).len(), 1);
        let _ = std::fs::remove_dir_all(&r);
    }

    #[test]
    fn the_capture_search_needs_every_word_without_accents() {
        let idx = CaptureIndex::from_texts(vec![
            (capture("captura-1.png", 1), "Reunión de obra: cálculo de la losa".into()),
            (capture("captura-2.png", 2), "presupuesto losa aligerada".into()),
            (capture("factura-luz.png", 3), "".into()),
        ]);
        let found: Vec<String> = idx.search("LOSA", 5).iter().map(|h| h.capture.path.to_string_lossy().to_string()).collect();
        assert_eq!(found.len(), 2);
        // the newest first among equals
        assert!(found[0].ends_with("captura-2.png"));
        let h = idx.search("reunion calculo", 5);
        assert_eq!(h.len(), 1);
        assert!(h[0].snippet.starts_with("Reunión"));
        // by its name too
        assert_eq!(idx.search("factura", 5).len(), 1);
        assert!(idx.search("losa piso", 5).is_empty());
        assert!(idx.search("a", 5).is_empty());
        assert_eq!(fold("Şarkı ÁÉ"), "sarki ae");
    }

    #[test]
    fn reminders_of_tasks_and_messages() {
        let r = root("reminders");
        std::fs::write(r.join("proyectos").join("indice.json"), json!({ "proyectos": [{ "id": "P1", "nombre": "Obra", "tocado": 1 }] }).to_string()).unwrap();
        let day = 86_400_000i64;
        // 2026-12-07 00:00 UTC
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis();
        project(&r, "P1", &[
            json!({ "id": "t1", "cuando": 1, "clase": "MINIAPP", "miniapp": "tareas", "otro": 3,
                    "texto": "# Hoy\n- [ ] llamar ➕ 2026-12-01 ⏰ 2026-12-07 10:30\n- [x] hecha ⏰ 2026-12-07 09:00\n- [ ] sin hora\n- [ ] mal ⏰ 2026-13-07 10:30" }),
            json!({ "id": "v1", "clase": "VOZ", "nombre": "voz-1.m4a", "transcripcion": "comprar cemento", "recuerdaEn": now + day }),
            json!({ "id": "n1", "clase": "NOTA", "texto": "revisar planos\nmás", "recuerdaEn": now - day }),
            json!({ "id": "viejo", "clase": "NOTA", "texto": "pasado", "recuerdaEn": now - 10 * day }),
            json!({ "id": "cadena", "clase": "NOTA", "texto": "x", "recuerdaEn": "mañana" }),
            json!({ "id": "sin", "clase": "NOTA" }),
        ]);
        // the local clock 5 hours behind UTC (Lima): 10:30 local is 15:30 UTC
        let v = reminders(&r, now, -5 * 3600 * 1000);
        let got: Vec<(&str, ReminderKind)> = v.iter().map(|r| (r.text.as_str(), r.kind)).collect();
        assert_eq!(got, [("revisar planos", ReminderKind::Message), ("llamar", ReminderKind::Task), ("comprar cemento", ReminderKind::Voice)]);
        assert_eq!(v[1].when, now + (15 * 60 + 30) * 60_000);
        assert_eq!(v[1].task, Some(0));
        assert_eq!(snooze(&v[1], 10), json!({ "pindesk": 1, "accion": "posponer", "proyecto": "P1", "mensaje": "t1", "indice": 0, "minutos": 10 }));
        assert!(snooze(&v[2], 10).get("indice").is_none());
        assert_eq!(reminder_done(&v[1]).unwrap()["accion"], "marcar_tarea");
        assert!(reminder_done(&v[2]).is_none());
        // the task list still reads as before
        assert_eq!(tasks(&r).iter().filter(|t| !t.done).count(), 3);
        let _ = std::fs::remove_dir_all(&r);
    }
}
