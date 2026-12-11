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
    /// 0 for a task of the list; 1 to [`MAX_LEVEL`] for a subtask inside the task (or subtask) above it with a lower level.
    /// PinDesk writes subtasks as Markdown indentation, two spaces a level (6-dec-2026).
    pub level: u8,
    /// The line's text as PinDesk reads it (date and images included): `anadir_subtarea` sends it back, so PinDesk touches
    /// nothing when the line changed since it was read.
    pub raw: String,
}

/// How deep subtasks go (PinDesk's `mini::MAXIMO_NIVEL`).
pub const MAX_LEVEL: u8 = 3;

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

/// A group of pins saved in PinDesk (Ctrl+G there): a set of pinned windows it brings back together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinGroup {
    pub id: String,
    pub name: String,
    /// How many pins it holds.
    pub pins: usize,
    /// The group PinDesk has open now.
    pub current: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPinGroups {
    actual: String,
    grupos: Vec<RawPinGroup>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPinGroup {
    id: String,
    nombre: String,
    // only counted: each member's placement is PinDesk's own
    miembros: Vec<serde::de::IgnoredAny>,
}

/// The pin groups in `grupos-de-ventanas.json`, in the order PinDesk keeps them. A file that is missing or broken is no groups:
/// PinDesk's own file is read, never written.
pub fn pin_groups(root: &Path) -> Vec<PinGroup> {
    let raw = std::fs::read_to_string(root.join("grupos-de-ventanas.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<RawPinGroups>(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();
    raw.grupos
        .into_iter()
        .filter(|g| !g.id.is_empty())
        .map(|g| PinGroup { current: g.id == raw.actual, name: g.nombre.trim().to_string(), pins: g.miembros.len(), id: g.id })
        .collect()
}

/// Every task of every list in `root`, the open ones first (newest list first), then the done ones.
pub fn tasks(root: &Path) -> Vec<Task> {
    let mut out = Vec::new();
    for project in projects(root) {
        let Ok(text) = std::fs::read_to_string(root.join("proyectos").join(&project.id).join("guardados.jsonl")) else { continue };
        for m in text
            .lines()
            .map(|l| l.trim().trim_start_matches('\u{feff}'))
            .filter(|l| !l.is_empty())
            // a broken line is skipped, as the app does
            .filter_map(|l| serde_json::from_str::<RawMessage>(l).ok())
            .filter(|m| !m.id.is_empty() && !m.en_buzon && m.clase == "MINIAPP" && m.miniapp.as_deref() == Some("tareas"))
        {
            let doc = m.texto.as_deref().unwrap_or("");
            let title = document_title(doc);
            let mut previous: Option<u8> = None;
            for (index, (line, (text, done))) in doc.lines().filter_map(|l| Some((l, checkbox(l)?))).enumerate() {
                let level = level_of(line, previous);
                previous = Some(level);
                out.push(Task {
                    project: project.clone(),
                    list: m.id.clone(),
                    list_title: title.clone(),
                    index,
                    text: task_text(&text),
                    raw: text,
                    done,
                    when: m.cuando,
                    level,
                });
            }
        }
    }
    out.sort_by(|a, b| a.done.cmp(&b.done).then(b.when.cmp(&a.when)).then(a.index.cmp(&b.index)));
    out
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

/// A checkbox line's level from its indentation, knowing the level of the checkbox before it (`None` for the first), the way
/// PinDesk reads it (`mini::nivel_de`): two columns a level (a tab is four), at most [`MAX_LEVEL`], never more than one deeper
/// than the line before, and the first one is always a task of the list.
fn level_of(line: &str, previous: Option<u8>) -> u8 {
    let indent = &line[..line.len() - line.trim_start().len()];
    let width: usize = indent.chars().map(|c| match c {
        '\t' => 4,
        '\r' => 0,
        _ => 1,
    }).sum();
    let asked = (width / 2).min(usize::from(MAX_LEVEL)) as u8;
    match previous {
        None => 0,
        Some(p) => asked.min(p + 1),
    }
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

/// Open a PDF, Word or PowerPoint document in PinDesk's reader with its search box already holding `text` (the `buscar` of
/// `abrir`, PinDesk's protocol since 14-oct-2026).
pub fn open_file_searching(path: &Path, text: &str) -> Value {
    request("abrir", json!({ "que": { "tipo": "fichero", "ruta": path.to_string_lossy(), "buscar": text } }))
}

/// [`open_file_searching`] at a page (from 1; a slide of a presentation): the reader opens there and marks the first match of
/// `text` from that page on (`pagina` with `buscar`).
pub fn open_file_at(path: &Path, page: u32, text: &str) -> Value {
    request("abrir", json!({ "que": { "tipo": "fichero", "ruta": path.to_string_lossy(), "pagina": page.max(1), "buscar": text } }))
}

/// PinDesk's launcher (`pindesk-lanzador.exe`, the program behind its Flow Launcher plugin): beside PinDesk itself, where its
/// installer puts it, or in Flow Launcher's plugin folder.
pub fn launcher_exe() -> Option<PathBuf> {
    let beside = installed_exe().and_then(|e| e.parent().map(|d| d.join("pindesk-lanzador.exe"))).filter(|p| p.is_file());
    beside.or_else(|| {
        let plugins = PathBuf::from(std::env::var_os("APPDATA")?).join("FlowLauncher").join("Plugins");
        std::fs::read_dir(plugins)
            .ok()?
            .flatten()
            .filter(|d| d.file_name().to_string_lossy().to_lowercase().starts_with("pindesk"))
            .map(|d| d.path().join("pindesk-lanzador.exe"))
            .find(|p| p.is_file())
    })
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

/// Write down a subtask inside `task` (a task or a subtask): PinDesk puts it after the ones already inside, one level deeper
/// (`anadir_subtarea`, PinDesk's protocol since 11-dec-2026).
pub fn add_subtask(task: &Task, text: &str) -> Value {
    request(
        "anadir_subtarea",
        json!({ "proyecto": task.project.request_id(), "codigo": task.list, "indice": task.index, "texto": text, "crudo": task.raw }),
    )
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
    fn a_document_opens_at_a_page_with_its_search() {
        let r = open_file_at(Path::new(r"C:\Docs\Informe.pdf"), 3, "Max");
        assert_eq!(r["accion"], "abrir");
        assert_eq!(r["que"]["pagina"], 3);
        assert_eq!(r["que"]["buscar"], "Max");
        assert_eq!(open_file_at(Path::new("a.pdf"), 0, "x")["que"]["pagina"], 1, "pages count from 1");
    }

    #[test]
    fn pin_groups_are_counted_from_their_file() {
        let r = root("pingroups");
        assert!(pin_groups(&r).is_empty(), "no file is no groups");
        std::fs::write(
            r.join("grupos-de-ventanas.json"),
            json!({ "version": 2, "actual": "g2", "grupos": [
                { "id": "g1", "nombre": " Tesis ", "miembros": [{ "visible": true }, { "visible": false }] },
                { "id": "g2", "nombre": "Clase", "miembros": [{}] },
                { "id": "", "nombre": "no id", "miembros": [] },
            ] })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            pin_groups(&r),
            vec![
                PinGroup { id: "g1".into(), name: "Tesis".into(), pins: 2, current: false },
                PinGroup { id: "g2".into(), name: "Clase".into(), pins: 1, current: true },
            ]
        );
        std::fs::write(r.join("grupos-de-ventanas.json"), "{ broken").unwrap();
        assert!(pin_groups(&r).is_empty(), "a broken file is no groups");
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
    fn subtasks_keep_their_level_and_the_line_as_read() {
        let r = root("subtasks");
        std::fs::write(r.join("proyectos").join("indice.json"), json!({ "proyectos": [{ "id": "P1", "nombre": "Obra", "tocado": 5 }] }).to_string()).unwrap();
        // as PinDesk writes them: two spaces a level; a deeper jump or a fourth level is read the way PinDesk reads it
        let doc = "# Tesis\n- [ ] capítulo 1 ➕ 2026-12-01\n  - [x] índice\n  - [ ] marco\n      - [ ] autores\n        - [ ] muy hondo\n- [ ] capítulo 2\n\t- [ ] con tab";
        project(&r, "P1", &[json!({ "id": "t1", "cuando": 100, "clase": "MINIAPP", "miniapp": "tareas", "texto": doc })]);
        let mut t = tasks(&r);
        t.sort_by_key(|t| t.index);
        let levels: Vec<(&str, u8)> = t.iter().map(|t| (t.text.as_str(), t.level)).collect();
        assert_eq!(levels, [("capítulo 1", 0), ("índice", 1), ("marco", 1), ("autores", 2), ("muy hondo", 3), ("capítulo 2", 0), ("con tab", 1)]);
        assert_eq!(t[0].raw, "capítulo 1 ➕ 2026-12-01", "the line as PinDesk compares it");
        // the index counts subtasks too, as marcar_tarea and anadir_subtarea do
        assert_eq!(t[3].index, 3);
        assert_eq!(
            add_subtask(&t[2], "Bourdieu"),
            json!({ "pindesk": 1, "accion": "anadir_subtarea", "proyecto": "P1", "codigo": "t1", "indice": 2, "texto": "Bourdieu", "crudo": "marco" })
        );
        // a list written before subtasks has no indentation: every line is a task of the list
        assert_eq!(level_of("- [ ] a", None), 0);
        assert_eq!(level_of("    - [ ] b", None), 0, "the first checkbox is always a task");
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
}
