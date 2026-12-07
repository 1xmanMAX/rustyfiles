//! PinDesk in the window: Space shows the file in PinDesk (it replaced our preview pane, DirectLook and the QuickLook hand-over),
//! and the Home page, the context menu and the command palette reach its tasks, notes, captures and pins.
//!
//! The requests and the reading of its data are `rf_core::pindesk`; the delivery (`WM_COPYDATA` to its message window, starting
//! it when needed) is `rf_win::pindesk`. Both block, so they run on the background executor and only the answer comes back to
//! the window: a PinDesk that is missing or too old is said in a notice, never by freezing the list.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use rf_core::pindesk as pd;
use rf_win::pindesk::Sent;

use crate::t;

/// Sends `request` to PinDesk (starting it when needed); a failure is told in a notice on `window`.
pub fn send(request: serde_json::Value, window: &mut Window, cx: &mut App) {
    send_with(move || Some(request), window, cx);
}

/// [`send`] of a request made on the background executor (`None`: nothing to send).
fn send_with(make: impl FnOnce() -> Option<serde_json::Value> + Send + 'static, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let task = cx.background_executor().spawn(async move {
        let request = make()?;
        Some((request["accion"].as_str().unwrap_or_default().to_string(), rf_win::pindesk::send(&request)))
    });
    cx.spawn(async move |cx| {
        let Some((what, sent)) = task.await else { return };
        log::info!("pindesk: {what} -> {sent:?}");
        let message = match sent {
            Sent::Done => return,
            Sent::NoApp(_) if !pd::installed() => t!("PinDesk bu bilgisayarda kurulu değil. Dosyaları göstermek, görevler ve notlar için PinDesk'i kurun."),
            Sent::NoApp(_) => t!("PinDesk başlatıldı ama zamanında yanıt vermedi. Biraz sonra yeniden deneyin."),
            Sent::TooOld => t!("Bu PinDesk sürümü isteği anlamıyor: PinDesk'i güncelleyin."),
            Sent::Other(_) => t!("PinDesk yanıt vermedi."),
        };
        let _ = cx.update_window(handle, |_, window, cx| crate::prompt::notice("PinDesk", message.to_string(), window, cx));
    })
    .detach();
}

/// Space on `path`: PinDesk shows it. An item inside an archive has no path PinDesk can open: it is extracted first (in the
/// background, `archive_view::real_copy`) and PinDesk gets the real file.
pub fn show(path: PathBuf, window: &mut Window, cx: &mut App) {
    send_with(
        move || {
            let real = if path.exists() || crate::archive_view::split_inside(&path).is_none() { Some(path) } else { crate::archive_view::real_copy(&path) };
            real.map(|p| pd::open_file(&p))
        },
        window,
        cx,
    );
}

/// Pin the files on top of every window, one request each (folders are left out, on the background executor: it is the disk).
pub fn pin(paths: &[PathBuf], window: &mut Window, cx: &mut App) {
    for p in paths.iter().cloned() {
        send_with(move || p.is_file().then(|| pd::pin(&p)), window, cx);
    }
}

/// What the Home page shows of PinDesk, read on the background executor.
#[derive(Debug, Clone, Default)]
pub struct HomeData {
    pub installed: bool,
    /// The open tasks, newest list first (at most [`HOME_TASKS`]), and how many are open in all.
    pub tasks: Vec<pd::Task>,
    pub open_tasks: usize,
    /// The chats touched last (at most [`HOME_PROJECTS`]).
    pub projects: Vec<pd::Project>,
    /// The pin groups PinDesk keeps (Ctrl+G there), in its order.
    pub pin_groups: Vec<pd::PinGroup>,
}

pub const HOME_TASKS: usize = 10;
/// Only the few chats touched last: Home is about files, the full list is PinDesk's.
pub const HOME_PROJECTS: usize = 4;

/// Reads it (blocks: disk).
pub fn read_home() -> HomeData {
    let installed = pd::installed();
    let Some(root) = pd::data_root().filter(|r| r.is_dir()) else { return HomeData { installed, ..Default::default() } };
    let all: Vec<pd::Task> = pd::tasks(&root).into_iter().filter(|t| !t.done).collect();
    HomeData {
        installed,
        open_tasks: all.len(),
        tasks: all.into_iter().take(HOME_TASKS).collect(),
        projects: pd::projects(&root).into_iter().take(HOME_PROJECTS).collect(),
        pin_groups: pd::pin_groups(&root),
    }
}

/// [`send`] from a place without a window (the desktop, the quick search, a download's "Watch"): on a thread of its own, a
/// failure is only logged.
pub fn send_quietly(request: serde_json::Value) {
    std::thread::spawn(move || {
        let sent = rf_win::pindesk::send(&request);
        log::info!("pindesk: {} -> {sent:?}", request["accion"].as_str().unwrap_or_default());
    });
}

/// Programs and scripts: run by the system, as a viewer would not do (a file here is opened with PinDesk, see [`open_in_viewer`]).
fn is_runnable(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "exe" | "com" | "scr" | "msi" | "msix" | "appx" | "bat" | "cmd" | "ps1" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "reg" | "lnk" | "url" | "cpl" | "jar")
}

/// Opening a file (Enter, double click) shows it in PinDesk's quick viewer, when PinDesk is installed: true when it took the file.
/// Programs and scripts still run, and an item inside an archive (no path PinDesk can open, and checking would touch the disk
/// here) goes the usual way.
pub fn open_in_viewer(path: &Path) -> bool {
    if !installed_cached() || is_runnable(path) || crate::nav_touch::may_hold_archive(path) {
        return false;
    }
    show_quietly(path.to_path_buf());
    true
}

/// [`show`] without a window.
pub fn show_quietly(path: PathBuf) {
    send_quietly(pd::open_file(&path));
}

/// Whether PinDesk is installed, asked once per run (menus are built on the interface thread, which must not touch the disk
/// each time).
pub fn installed_cached() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        let on = pd::installed();
        if on {
            // the chats and devices of the context menu, ready before its first opening
            refresh_menu_data();
        }
        on
    })
}

/// "New task" / "New note": the text is asked for, then PinDesk writes it down (a task's date, urgency and #tags are read from the
/// text by PinDesk itself).
pub fn ask(task: bool, window: &mut Window, cx: &mut App) {
    ask_then(task, |_| {}, window, cx);
}

/// [`ask`], with `sent` called once the request has gone (the Home page reads PinDesk again then).
pub fn ask_then(task: bool, sent: impl Fn(&mut App) + 'static, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Kind};
    let (title, hint) = if task { (t!("Yeni görev"), t!("Örneğin: bankayı ara yarın 9 acil #ev")) } else { (t!("Yeni not"), t!("Notunuz")) };
    let go = Button::new(t!("Ekle"), Kind::Primary, move |text, window, cx| {
        let text = text.unwrap_or_default();
        let text = text.trim();
        if text.is_empty() {
            return Err(t!("Bir şey yazın").to_string());
        }
        send(if task { pd::add_task(text) } else { pd::new_note(text) }, window, cx);
        sent(cx);
        Ok(())
    });
    crate::prompt::show(title, None, Some((String::new(), hint.to_string())), vec![go, Button::cancel()], window, cx);
}

/// The chats and devices the context menu offers: read on a worker and kept here, because a menu is built on the interface
/// thread, which must not read PinDesk's files each time.
#[derive(Debug, Clone, Default)]
pub struct MenuData {
    pub projects: Vec<pd::Project>,
    pub devices: Vec<pd::Device>,
}

/// How many chats "Send to chat" lists (the ones touched last); the rest are a click away in PinDesk.
pub const MENU_PROJECTS: usize = 12;

static MENU: std::sync::Mutex<Option<(std::time::Instant, MenuData)>> = std::sync::Mutex::new(None);
static MENU_READING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// What the menu shows now, starting a read when it is missing or older than half a minute (the next menu has it). The first
/// menu of a run may come before the first read: it then says so and offers PinDesk itself.
pub fn menu_data() -> Option<MenuData> {
    let held = MENU.lock().ok().and_then(|m| m.clone());
    if held.as_ref().is_none_or(|(at, _)| at.elapsed() > std::time::Duration::from_secs(30)) {
        refresh_menu_data();
    }
    held.map(|(_, d)| d)
}

/// Reads the chats and the devices again on a thread of its own (one read at a time).
pub fn refresh_menu_data() {
    use std::sync::atomic::Ordering;
    if MENU_READING.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        let data = match pd::data_root().filter(|r| r.is_dir()) {
            Some(root) => MenuData { projects: pd::projects(&root).into_iter().take(MENU_PROJECTS).collect(), devices: pd::devices(&root, now_ms()) },
            None => MenuData::default(),
        };
        if let Ok(mut m) = MENU.lock() {
            *m = Some((std::time::Instant::now(), data));
        }
        MENU_READING.store(false, Ordering::Release);
    });
}

/// The files among `paths`, for a request that carries them (folders are left out: PinDesk takes files). Blocks: the disk.
fn only_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths.iter().filter(|p| p.is_file()).cloned().collect()
}

/// Sends the files among `paths` with the request `make` builds from them; with no file among them, says so.
fn send_files(paths: Vec<PathBuf>, make: impl FnOnce(&[PathBuf]) -> serde_json::Value + Send + 'static, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let check = cx.background_executor().spawn({
        let paths = paths.clone();
        async move { only_files(&paths) }
    });
    cx.spawn(async move |cx| {
        let files = check.await;
        let _ = cx.update_window(handle, move |_, window, cx| {
            if files.is_empty() {
                crate::prompt::notice("PinDesk", t!("PinDesk yalnızca dosya alır: seçimde dosya yok.").to_string(), window, cx);
            } else {
                send(make(&files), window, cx);
            }
        });
    })
    .detach();
}

/// "Send to chat › <chat>": the files go as one message of that chat, as when they are dropped on it.
pub fn send_to_chat(project: pd::Project, paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    send_files(paths, move |f| pd::send_to_chat(&project, f), window, cx);
}

/// "Send to device › <device>" (or every device, [`pd::ALL_DEVICES`]): PinDesk sends the files to what it has open.
pub fn send_to_device(device: String, paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    send_files(paths, move |f| pd::send_to_device(&device, f), window, cx);
}
