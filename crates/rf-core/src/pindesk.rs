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

/// A screen capture of a region.
pub fn capture() -> Value {
    request("capturar", json!({ "modo": "zona" }))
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
}
