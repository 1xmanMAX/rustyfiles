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
    /// Every task list of every chat, each with its open tasks: the lists that still have some come first (newest first),
    /// then those that are all done. Home shows each as a card of its own, all of them, side by side.
    pub lists: Vec<TaskList>,
    /// How many tasks are open in all.
    pub open_tasks: usize,
    /// The chats touched last (at most [`HOME_PROJECTS`]).
    pub projects: Vec<pd::Project>,
    /// The pin groups PinDesk keeps (Ctrl+G there), in its order.
    pub pin_groups: Vec<pd::PinGroup>,
}

/// One task list ("Groceries" in the Home chat) as Home shows it.
#[derive(Debug, Clone)]
pub struct TaskList {
    pub project: pd::Project,
    /// The list's message id and its title (empty when it has none).
    pub list: String,
    pub title: String,
    /// Its open tasks, in the list's order, each with the subtasks inside it, and how many tasks it has in all (done ones too;
    /// subtasks are counted in their task, as PinDesk's task window does).
    pub open: Vec<OpenTask>,
    pub total: usize,
    pub when: i64,
}

/// An open task of a list, with every subtask inside it (all levels, done ones too, in the list's order).
#[derive(Debug, Clone)]
pub struct OpenTask {
    pub task: pd::Task,
    pub subs: Vec<pd::Task>,
}

impl OpenTask {
    /// How many of its subtasks are done, and how many it has: PinDesk's "x/y" of a task.
    pub fn progress(&self) -> (usize, usize) {
        (self.subs.iter().filter(|s| s.done).count(), self.subs.len())
    }
}

/// The flat task list of [`pd::tasks`] gathered by list, in the order [`HomeData::lists`] gives.
pub fn task_lists(tasks: Vec<pd::Task>) -> Vec<TaskList> {
    let mut lists: Vec<(TaskList, Vec<pd::Task>)> = Vec::new();
    for task in tasks {
        let i = match lists.iter().position(|(l, _)| l.project.id == task.project.id && l.list == task.list) {
            Some(i) => i,
            None => {
                let l = TaskList { project: task.project.clone(), list: task.list.clone(), title: task.list_title.clone(), when: task.when, open: Vec::new(), total: 0 };
                lists.push((l, Vec::new()));
                lists.len() - 1
            }
        };
        lists[i].1.push(task);
    }
    // In the list's order, a subtask belongs to the task of the list above it (PinDesk's subtasks, 6-dec-2026). A done task is
    // not shown, nor what is inside it.
    let mut lists: Vec<TaskList> = lists
        .into_iter()
        .map(|(mut l, mut all)| {
            all.sort_by_key(|t| t.index);
            let mut current: Option<OpenTask> = None;
            for t in all {
                if t.level == 0 {
                    l.total += 1;
                    l.open.extend(current.take().filter(|o| !o.task.done));
                    current = Some(OpenTask { task: t, subs: Vec::new() });
                } else if let Some(o) = current.as_mut() {
                    o.subs.push(t);
                }
            }
            l.open.extend(current.filter(|o| !o.task.done));
            l
        })
        .collect();
    // the lists with work left first, then the finished ones; newest first in each
    lists.sort_by(|a, b| a.open.is_empty().cmp(&b.open.is_empty()).then(b.when.cmp(&a.when)));
    lists
}

/// Only the few chats touched last: Home is about files, the full list is PinDesk's.
pub const HOME_PROJECTS: usize = 4;

/// Reads it (blocks: disk).
pub fn read_home() -> HomeData {
    let installed = pd::installed();
    let Some(root) = pd::data_root().filter(|r| r.is_dir()) else { return HomeData { installed, ..Default::default() } };
    let lists = task_lists(pd::tasks(&root));
    HomeData {
        installed,
        open_tasks: lists.iter().map(|l| l.open.len()).sum(),
        lists,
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
        note_sent(&files);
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

/// The devices of PinDesk's sync group, as read for the menus (empty until the first read, or without a group).
pub fn devices_cached() -> Vec<pd::Device> {
    menu_data().map(|d| d.devices).unwrap_or_default()
}

/// The file manager's own "Send to <device>" (the user: sending to the other devices is THE PinDesk feature to reach fast, not
/// a submenu of a submenu): one device gives one row "Send to Pixel", several give "Send to device ›" with "All devices" first.
/// Nothing without a sync group.
pub fn device_items(files: Vec<PathBuf>) -> Vec<crate::fluent_menu::Item> {
    use crate::fluent_menu::{Item, MenuIcon};
    use gpui_kit::assets::IconName as L;
    let icon = MenuIcon::Lucide;
    let devices = devices_cached();
    let row = |d: &pd::Device, files: Vec<PathBuf>, label: String| {
        let id = d.id.clone();
        Item::action(label, icon(L::Smartphone), move |w, cx| send_to_device(id.clone(), files.clone(), w, cx))
    };
    match devices.as_slice() {
        [] => Vec::new(),
        [one] => vec![row(one, files, t!("{name} cihazına gönder").replace("{name}", &one.name))],
        many => {
            let mut to = Vec::new();
            let all = files.clone();
            to.push(Item::action(t!("Tüm cihazlar"), icon(L::MonitorSmartphone), move |w, cx| send_to_device(pd::ALL_DEVICES.to_string(), all.clone(), w, cx)));
            for d in many {
                let label = if d.online == Some(true) { format!("{}  ●", d.name) } else { d.name.clone() };
                to.push(row(d, files.clone(), label));
            }
            vec![Item::sub(t!("Cihaza gönder"), icon(L::Smartphone), to)]
        }
    }
}

/// "Send to chat ›" and "Send to device ›" (with "Receive from devices") for `files`, for the context menu's PinDesk submenu and
/// the Shelf. The chats and devices were read on a worker (a menu must not read PinDesk's files); the first menu of a run may
/// come before that read, and then offers PinDesk itself.
pub fn send_items(files: Vec<PathBuf>) -> Vec<crate::fluent_menu::Item> {
    use crate::fluent_menu::{Item, MenuIcon};
    use gpui_kit::assets::IconName as L;
    let icon = MenuIcon::Lucide;
    let mut out = Vec::new();
    let known = menu_data();
    // "Send to chat": the files go as one message of that chat, as when they are dropped on it
    let mut chats = Vec::new();
    for project in known.as_ref().map(|d| d.projects.clone()).unwrap_or_default() {
        let (files, name) = (files.clone(), project.name.clone());
        let icon_of = if project.saved { L::Bookmark } else { L::MessageSquare };
        chats.push(Item::action(name, icon(icon_of), move |w, cx| send_to_chat(project.clone(), files.clone(), w, cx)));
    }
    if chats.is_empty() {
        chats.push(Item::action(t!("PinDesk'i aç"), icon(L::Pin), |w, cx| send(pd::main_window(), w, cx)));
    }
    out.push(Item::sub(t!("Sohbete gönder"), icon(L::MessageSquareShare), chats));
    // "Send to device": the other devices of PinDesk's sync group, every one of them first
    let devices = known.map(|d| d.devices).unwrap_or_default();
    if !devices.is_empty() {
        let mut to = Vec::new();
        if devices.len() > 1 {
            let files = files.clone();
            to.push(Item::action(t!("Tüm cihazlar"), icon(L::MonitorSmartphone), move |w, cx| send_to_device(pd::ALL_DEVICES.to_string(), files.clone(), w, cx)));
        }
        for d in devices.iter() {
            let (files, id) = (files.clone(), d.id.clone());
            let label = if d.online == Some(true) { format!("{}  ●", d.name) } else { d.name.clone() };
            to.push(Item::action(label, icon(L::Smartphone), move |w, cx| send_to_device(id.clone(), files.clone(), w, cx)));
        }
        out.push(Item::sub(t!("Cihaza gönder"), icon(L::Smartphone), to));
        // what the devices have new comes to this PC (PinDesk puts it in its chats, and the Shelf shows it: `received`)
        out.push(Item::action(t!("Cihazlardan al (eşitle)"), icon(L::RefreshCw), |w, cx| send(pd::sync(pd::ALL_DEVICES), w, cx)));
    }
    out
}

/// The names of the files sent to PinDesk lately, and when: PinDesk keeps its own copy of each among its received files, which the
/// Shelf must not take for something that arrived.
static SENT: std::sync::Mutex<Vec<(String, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());
const SENT_FOR: std::time::Duration = std::time::Duration::from_secs(60);

fn note_sent(files: &[PathBuf]) {
    if let Ok(mut v) = SENT.lock() {
        v.retain(|(_, at)| at.elapsed() < SENT_FOR);
        v.extend(files.iter().filter_map(|f| f.file_name()).map(|n| (n.to_string_lossy().to_lowercase(), std::time::Instant::now())));
    }
}

fn sent_lately(name: &str) -> bool {
    let name = name.to_lowercase();
    SENT.lock().is_ok_and(|v| v.iter().any(|(n, at)| at.elapsed() < SENT_FOR && (name == *n || name.ends_with(&format!(" {n}")) || name.contains(n.as_str()))))
}

/// The chat a received file belongs to: `<root>\proyectos\<id>\archivos\…` gives `<id>`.
pub fn received_chat(root: &std::path::Path, file: &std::path::Path) -> Option<String> {
    let rel = file.strip_prefix(root.join("proyectos")).ok()?;
    let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string());
    let id = parts.next()?;
    (parts.next()?.eq_ignore_ascii_case("archivos") && parts.next().is_some()).then_some(id)
}

/// Watches PinDesk's received files (the attachments of its chats, `proyectos\<chat>\archivos`, where what another device sends
/// lands) and calls `on_new(file, label)` on a worker for each one that arrives, the chat's name in the label; what we sent
/// ourselves is left out. The watch lasts for the process. Nothing when PinDesk keeps no data here.
pub fn watch_received(on_new: impl Fn(PathBuf, String) + Send + Sync + 'static) {
    std::thread::spawn(move || {
        let Some(root) = pd::data_root().filter(|r| r.join("proyectos").is_dir()) else { return };
        let names: std::collections::HashMap<String, String> = pd::projects(&root).into_iter().map(|p| (p.id, p.name)).collect();
        let base = root.clone();
        let watch = rf_win::watch::watch_created(&root.join("proyectos"), move |file| {
            let Some(chat) = received_chat(&base, &file) else { return };
            let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if name.starts_with('.') || name.ends_with(".tmp") || name.ends_with(".part") || sent_lately(&name) {
                return;
            }
            let chat_name = names.get(&chat).cloned().unwrap_or_else(|| pd::SAVED_NAME.to_string());
            log::info!("pindesk: received {} in {chat_name}", file.display());
            on_new(file, format!("PinDesk · {chat_name}"));
        });
        match watch {
            // (kept for the life of the process: this thread only holds it)
            Ok(w) => {
                std::mem::forget(w);
            }
            Err(e) => log::warn!("pindesk: cannot watch the received files: {e}"),
        }
    });
}

#[cfg(test)]
mod home_tests {
    use super::{pd, task_lists};

    fn task(project: &str, list: &str, index: usize, done: bool, when: i64) -> pd::Task {
        pd::Task {
            project: pd::Project { id: project.into(), name: project.into(), touched: 0, saved: false },
            list: list.into(),
            list_title: list.into(),
            index,
            text: format!("{list} {index}"),
            raw: format!("{list} {index}"),
            done,
            when,
            level: 0,
        }
    }

    fn sub(project: &str, list: &str, index: usize, level: u8, done: bool) -> pd::Task {
        pd::Task { level, ..task(project, list, index, done, 1) }
    }

    #[test]
    fn every_list_is_kept_and_finished_ones_go_last() {
        // as pd::tasks gives them: open first, newest list first
        let mut all = vec![task("a", "old", 0, false, 1), task("b", "new", 1, false, 9), task("b", "new", 0, false, 9)];
        all.extend((0..12).map(|i| task("a", "big", i, false, 5)));
        all.extend([task("a", "done", 0, true, 20), task("b", "new", 2, true, 9)]);
        let lists = task_lists(all);
        let names: Vec<&str> = lists.iter().map(|l| l.list.as_str()).collect();
        assert_eq!(names, ["new", "big", "old", "done"]);
        assert_eq!(lists[0].open.iter().map(|t| t.task.index).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(lists[0].total, 3);
        assert_eq!(lists[1].open.len(), 12, "no cap drops tasks or lists");
        assert!(lists[3].open.is_empty() && lists[3].total == 1);
    }

    #[test]
    fn subtasks_go_inside_their_task() {
        // 0 task ─ 1 sub (done) ─ 2 sub ─ 3 sub of 2 │ 4 done task ─ 5 its sub │ 6 task
        let all = vec![
            sub("a", "l", 3, 2, false),
            task("a", "l", 0, false, 1),
            sub("a", "l", 1, 1, true),
            sub("a", "l", 2, 1, false),
            task("a", "l", 4, true, 1),
            sub("a", "l", 5, 1, false),
            task("a", "l", 6, false, 1),
        ];
        let lists = task_lists(all);
        assert_eq!(lists.len(), 1);
        let l = &lists[0];
        assert_eq!(l.total, 3, "subtasks are not tasks of the list");
        assert_eq!(l.open.iter().map(|o| o.task.index).collect::<Vec<_>>(), [0, 6], "a done task goes, with what is inside it");
        assert_eq!(l.open[0].subs.iter().map(|s| s.index).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(l.open[0].progress(), (1, 3));
        assert_eq!(l.open[1].progress(), (0, 0));
        // a list whose only open lines are subtasks of a done task counts as finished
        let lists = task_lists(vec![task("b", "m", 0, true, 1), sub("b", "m", 1, 1, false)]);
        assert!(lists[0].open.is_empty());
    }

    #[test]
    fn same_list_id_in_two_chats_is_two_lists() {
        let lists = task_lists(vec![task("a", "m1", 0, false, 1), task("b", "m1", 0, false, 1)]);
        assert_eq!(lists.len(), 2);
    }
}
