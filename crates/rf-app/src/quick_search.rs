//! Quick search (Alt+Space by default): a small window over whatever app is in front that finds
//! installed apps, files and folders (rustyfiles' name index), Chrome / Edge bookmarks, and
//! offers a web search. A typed calculation is answered first (`calc.rs`; Enter copies). Enter
//! opens, Ctrl+Enter shows the item in its folder, Shift+Enter previews it with DirectLook, Esc
//! closes. What is opened often comes first, and what was chosen
//! for the same typed letters before comes first of all ("En iyi eşleşme": see `Picks`).
//!
//! The hotkey is registered by the running rustyfiles (`rf_win::hotkey`); with "keep running in
//! the background" on it works while no window is open.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::image_cache::ImageCache;
use crate::settings::{Settings, WebSearch};
use crate::t;
use crate::theme::{self, Palette};

/// The shortcut editor records into the quick-search hotkey under this name (keymap_editor).
pub const CAPTURE_ACTION: &str = "@quick-search";
/// `rustyfiles.exe --quick-search` opens it too (in the running rustyfiles).
pub const LAUNCH_ARG: &str = "--quick-search";

const WIDTH: f32 = 680.;
const ROW_H: f32 = 46.;
/// What a match on an app's program file name is worth less than the same match on its display name.
const FILE_NAME_MATCH: i32 = 60;
/// A run command's rank: under an app whose own name is exactly the query (1000), above every other app.
const RUN_COMMAND: i32 = 990;
/// Results per kind.
const MAX_APPS: usize = 4;
/// The files shown, and the folders: apart, so folders named exactly as typed never push the files out (the user found nothing but
/// folders for "pindesk": seven places shared by both were all taken by folders called PinDesk, and the PinDesk-….exe just
/// downloaded was not among them).
const MAX_FILES: usize = 25;
const MAX_DIRS: usize = 6;
/// The names the index ranks first, among which those shown are chosen (by kind, then the newest files first).
const FILE_POOL: usize = 300;
const MAX_BOOKMARKS: usize = 3;
/// An app list older than this is refreshed (in the background) when the window opens.
const APPS_STALE: Duration = Duration::from_secs(300);

// ---------------------------------------------------------------------------------------------
// The hotkey

/// The shortcut held now (None: none) and whether registering it failed.
static HELD: Mutex<Option<(Option<String>, Option<rf_win::hotkey::HotkeyError>)>> = Mutex::new(None);

static NO_HOTKEY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A side copy of rustyfiles (the taskbar preview) must not take the user's hotkey.
pub fn disable_hotkey() {
    NO_HOTKEY.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// This process registers the hotkey: the one rustyfiles (not DirectLook, not a test copy). `RUSTYFILES_QUICK_HOTKEY=1` lets a test
/// copy hold it like the real one (a copy the user tries the next version with, while the installed app is not running); without it a
/// test copy never takes the user's hotkey.
fn hotkey_owner() -> bool {
    let test_copy = std::env::var_os("RUSTYFILES_MULTI_INSTANCE").is_some() || std::env::var_os("RUSTYFILES_INSTANCE").is_some();
    !crate::background::DIRECTLOOK_PROCESS.load(std::sync::atomic::Ordering::Relaxed)
        && !NO_HOTKEY.load(std::sync::atomic::Ordering::Relaxed)
        && (!test_copy || std::env::var_os("RUSTYFILES_QUICK_HOTKEY").is_some())
}

/// Apps, files and pages being started on other threads: the app does not quit under them
/// (started only for the quick search, it quits when its window closes).
static LAUNCHING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn launching() -> usize {
    LAUNCHING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Runs `f` on a thread of its own, counted in `launching`.
fn launch(f: impl FnOnce() + Send + 'static) {
    LAUNCHING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        f();
        LAUNCHING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    });
}

/// Settings applied: holds the configured hotkey (or none). Registering waits for the hotkey
/// thread, a few microseconds.
pub fn sync(s: &Settings) {
    if !hotkey_owner() {
        return;
    }
    let want = s.quick_search.then(|| s.quick_search_keys.clone()).filter(|k| !k.trim().is_empty());
    let mut held = HELD.lock().unwrap();
    // (a shortcut another app held is tried again: that app may have let it go)
    if held.as_ref().is_some_and(|(k, e)| *k == want && e.is_none()) {
        return;
    }
    let r = rf_win::hotkey::set(want.as_deref());
    if let Err(e) = &r {
        log::warn!("quick search hotkey {want:?}: {e:?}");
    }
    *held = Some((want, r.err()));
}

/// Lets the next `sync` register again (after the shortcut editor let go of the keys).
pub fn resync(cx: &App) {
    *HELD.lock().unwrap() = None;
    sync(cx.global::<Settings>());
}

/// The shortcut editor is recording a new hotkey: the old one must not swallow the keys.
pub fn release_for_capture() {
    if !hotkey_owner() {
        return;
    }
    let _ = rf_win::hotkey::set(None);
    *HELD.lock().unwrap() = Some((None, None));
}

/// Why the configured hotkey does not work, if it doesn't.
pub fn problem() -> Option<rf_win::hotkey::HotkeyError> {
    HELD.lock().unwrap().as_ref().and_then(|(_, e)| e.clone())
}

/// Routes hotkey presses to the app and warms the app list (call once at startup).
pub fn init(cx: &mut App) {
    if !hotkey_owner() {
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
    rf_win::hotkey::set_handler(move || {
        let _ = tx.unbounded_send(());
    });
    cx.spawn(async move |cx| {
        use futures::StreamExt;
        while rx.next().await.is_some() {
            log::info!("quick search: the hotkey was pressed");
            cx.update(toggle);
        }
    })
    .detach();
    // A shortcut another program held when rustyfiles started (at sign-in, programs start together) is asked for again every
    // 20 seconds until it is ours, instead of only when Settings change (the user: "it has to answer the shortcut always").
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(20)).await;
            cx.update(|cx| {
                if problem() == Some(rf_win::hotkey::HotkeyError::Taken) {
                    resync(cx);
                }
            });
        }
    })
    .detach();
    // the first press should not wait for "All apps" (about a second cold)
    if cx.global::<Settings>().quick_search {
        std::thread::Builder::new()
            .name("quick-search-warm".into())
            .spawn(|| {
                std::thread::sleep(Duration::from_secs(8));
                let _ = apps();
                // (and Windows' settings catalogue: the first search then has its rows)
                crate::settings_rows::warm();
            })
            .ok();
    }
}

// ---------------------------------------------------------------------------------------------
// Sources

static APPS: Mutex<Option<(Instant, Arc<Vec<rf_win::apps::App>>)>> = Mutex::new(None);
/// One enumeration at a time (each keystroke's search would start its own).
static LISTING: Mutex<()> = Mutex::new(());

/// Reads "All apps" from the shell. In the dock process this runs on the one shell thread that pumps messages: a worker thread that
/// asks the shell becomes an apartment that never pumps, and several of those asking at once hang the shell (see `rf_win::sta::call`).
/// The main app has always asked from its own worker threads and keeps doing so.
fn read_apps() -> anyhow::Result<Vec<rf_win::apps::App>> {
    if crate::background::DOCK_PROCESS.load(std::sync::atomic::Ordering::Relaxed) {
        let limit = Duration::from_secs(20);
        return rf_win::sta::call(limit, rf_win::apps::list).unwrap_or_else(|| anyhow::bail!("the shell did not list the apps in {limit:?}"));
    }
    rf_win::apps::list()
}

/// "All apps" if it has been read already (stale or not); never waits for the shell.
pub(crate) fn apps_if_read() -> Option<Arc<Vec<rf_win::apps::App>>> {
    APPS.lock().ok()?.as_ref().map(|(_, l)| l.clone())
}

/// "All apps": cached; a stale list is served while a fresh one is read. Blocks while the very first list is read (a second to
/// start with): not on the UI thread.
pub(crate) fn apps() -> Arc<Vec<rf_win::apps::App>> {
    let cached = APPS.lock().unwrap().clone();
    match cached {
        Some((at, list)) => {
            if at.elapsed() > APPS_STALE {
                *APPS.lock().unwrap() = Some((Instant::now(), list.clone()));
                std::thread::spawn(|| {
                    if let Ok(l) = read_apps() {
                        *APPS.lock().unwrap() = Some((Instant::now(), Arc::new(l)));
                    }
                });
            }
            list
        }
        None => {
            let _one = LISTING.lock().unwrap();
            if let Some((_, list)) = APPS.lock().unwrap().clone() {
                return list;
            }
            match read_apps() {
                Ok(l) if !l.is_empty() => {
                    let list = Arc::new(l);
                    *APPS.lock().unwrap() = Some((Instant::now(), list.clone()));
                    list
                }
                // not cached: the shell may not be ready yet, the next search asks again
                _ => Arc::new(Vec::new()),
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bookmark {
    pub name: String,
    pub url: String,
}

/// Chrome's and Edge's bookmark files (every profile), with their change times: re-read only
/// when one changes.
static BOOKMARKS: Mutex<Option<(Vec<(PathBuf, Option<SystemTime>)>, Arc<Vec<Bookmark>>)>> = Mutex::new(None);

/// The browsers' profile list changes rarely: read at most every 30 s (not per keystroke).
fn bookmark_files() -> Vec<PathBuf> {
    static FILES: Mutex<Option<(Instant, Vec<PathBuf>)>> = Mutex::new(None);
    if let Some((at, f)) = FILES.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_secs(30) {
            return f.clone();
        }
    }
    let f = find_bookmark_files();
    *FILES.lock().unwrap() = Some((Instant::now(), f.clone()));
    f
}

fn find_bookmark_files() -> Vec<PathBuf> {
    let Some(local) = dirs::data_local_dir() else { return Vec::new() };
    let mut out = Vec::new();
    for browser in ["Google\\Chrome", "Microsoft\\Edge"] {
        let root = local.join(browser).join("User Data");
        // the profiles the browser knows (Local State → profile.info_cache), else Default
        let profiles: Vec<String> = std::fs::read(root.join("Local State"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v.pointer("/profile/info_cache").and_then(|c| c.as_object()).map(|o| o.keys().cloned().collect()))
            .unwrap_or_else(|| vec!["Default".to_string()]);
        for p in profiles {
            let f = root.join(p).join("Bookmarks");
            if f.is_file() {
                out.push(f);
            }
        }
    }
    out
}

fn collect_urls(node: &serde_json::Value, out: &mut Vec<Bookmark>) {
    match node.get("type").and_then(|t| t.as_str()) {
        Some("url") => {
            let url = node.get("url").and_then(|u| u.as_str()).unwrap_or("");
            if url.starts_with("https://") || url.starts_with("http://") {
                let name = node.get("name").and_then(|n| n.as_str()).unwrap_or("").trim();
                out.push(Bookmark { name: if name.is_empty() { url.to_string() } else { name.to_string() }, url: url.to_string() });
            }
        }
        _ => {
            if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
                for c in children {
                    collect_urls(c, out);
                }
            }
        }
    }
}

/// The bookmarks of one browser profile (`Bookmarks`, the browser's JSON).
pub fn parse_bookmarks(json: &[u8]) -> Vec<Bookmark> {
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(json) {
        if let Some(roots) = v.get("roots").and_then(|r| r.as_object()) {
            for root in roots.values().filter(|r| r.is_object()) {
                collect_urls(root, &mut out);
            }
        }
    }
    out
}

fn bookmarks() -> Arc<Vec<Bookmark>> {
    let files: Vec<(PathBuf, Option<SystemTime>)> =
        bookmark_files().into_iter().map(|f| { let m = std::fs::metadata(&f).ok().and_then(|m| m.modified().ok()); (f, m) }).collect();
    if let Some((stamp, list)) = BOOKMARKS.lock().unwrap().as_ref() {
        if *stamp == files {
            return list.clone();
        }
    }
    let mut all = Vec::new();
    for (f, _) in &files {
        if let Ok(b) = std::fs::read(f) {
            all.extend(parse_bookmarks(&b));
        }
    }
    // the same page saved in two browsers or profiles shows once
    let mut seen = std::collections::HashSet::new();
    all.retain(|b| seen.insert(b.url.clone()));
    let list = Arc::new(all);
    *BOOKMARKS.lock().unwrap() = Some((files, list.clone()));
    list
}

// ---------------------------------------------------------------------------------------------
// What was opened, and how often (`quicksearch.json` next to settings.toml)

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Use {
    count: u32,
    /// Seconds since 1970.
    last: u64,
    title: String,
    detail: String,
    target: Target,
}

#[derive(Default)]
struct Usage {
    map: HashMap<String, Use>,
    /// What was chosen for what was typed.
    picks: Picks,
    loaded: bool,
    /// The dates of the two files when they were read: a file that another rustyfiles process has written since is read again.
    stamps: [Option<SystemTime>; 2],
}

static USAGE: std::sync::LazyLock<Mutex<Usage>> = std::sync::LazyLock::new(|| Mutex::new(Usage::default()));

fn usage_path() -> Option<PathBuf> {
    crate::settings::app_dir().map(|d| d.join("quicksearch.json"))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Reads the use counts from the file again at the next search. The dock calls it when its panel opens: the main app writes the same
/// file, and a process that loaded it once would otherwise rank by what it saw at its own start.
pub(crate) fn reload_usage() {
    USAGE.lock().unwrap().loaded = false;
}

fn file_stamp(path: Option<PathBuf>) -> Option<SystemTime> {
    path.and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok())
}

/// The use counts and the picks, read from their files when they were not read yet or when a file's date is not the one they were
/// read at: the dock and the main app are two processes that both write them (a choice made in the dock's Start must count in the
/// main app's file search at the next keystroke, not at the next start). Two looks at a file's date for every search.
fn with_store<R>(f: impl FnOnce(&mut Usage) -> R) -> R {
    let mut u = USAGE.lock().unwrap();
    let stamps = [file_stamp(usage_path()), file_stamp(picks_path())];
    if !u.loaded || u.stamps != stamps {
        u.loaded = true;
        u.stamps = stamps;
        u.map.clear();
        if let Some(text) = usage_path().and_then(|p| std::fs::read(p).ok()) {
            // entry by entry: one this version can't read does not cost the others
            let raw: HashMap<String, serde_json::Value> = serde_json::from_slice(&text).unwrap_or_default();
            u.map = raw.into_iter().filter_map(|(k, v)| serde_json::from_value(v).ok().map(|u| (k, u))).collect();
        }
        u.picks = picks_path().and_then(|p| std::fs::read(p).ok()).map(|text| parse_picks(&text)).unwrap_or_default();
    }
    f(&mut u)
}

fn with_usage<R>(f: impl FnOnce(&mut HashMap<String, Use>) -> R) -> R {
    with_store(|u| f(&mut u.map))
}

/// How much use lifts an item: grows with the count, fades over weeks without use.
fn boost(u: &Use) -> i32 {
    let days = now_secs().saturating_sub(u.last) as f64 / 86_400.0;
    let recency = 1.0 / (1.0 + days / 14.0);
    ((u.count as f64).ln_1p() * 60.0 * recency).min(240.0) as i32
}

/// The item was opened after `query` was typed: its use is counted ([`remember`]) and the choice is kept for those letters
/// ([`remember_pick`]).
pub(crate) fn remember_for(query: &str, item: &Item) {
    remember(item);
    remember_pick(query, &item.target);
}

pub(crate) fn remember(item: &Item) {
    // a typed web search or calculation is not something to offer again (and stays off the disk)
    if matches!(item.target, Target::Web { .. } | Target::Calc { .. } | Target::PinDesk { .. } | Target::Inside { .. }) {
        return;
    }
    let key = item.target.key();
    let snapshot = with_usage(|m| {
        let e = m.entry(key).or_insert_with(|| Use { count: 0, last: 0, title: item.title.clone(), detail: item.detail.clone(), target: item.target.clone() });
        e.count += 1;
        e.last = now_secs();
        e.title = item.title.clone();
        e.detail = item.detail.clone();
        // a long tail of one-off items is not worth keeping
        if m.len() > 600 {
            let mut v: Vec<(String, i32, u64)> = m.iter().map(|(k, u)| (k.clone(), boost(u), u.last)).collect();
            v.sort_by_key(|(_, b, last)| (*b, *last));
            for (k, _, _) in v.into_iter().take(m.len() - 500) {
                m.remove(&k);
            }
        }
        serde_json::to_vec(m).ok()
    });
    if let (Some(bytes), Some(path)) = (snapshot, usage_path()) {
        std::thread::spawn(move || {
            static WRITE: Mutex<()> = Mutex::new(());
            let _g = WRITE.lock().unwrap();
            let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        });
    }
}

// ---------------------------------------------------------------------------------------------
// What was chosen for what was typed (`quicksearch-picks.json` next to settings.toml)
//
// The use counts above say what is opened often. They do not say what the user MEANS by two letters: "ph" matches Phone Link by its
// first letters and Photoshop by a word, and the one the user opens after typing "ph" is the answer. So every choice made with a
// query in the box is kept under that query (folded, as the matching folds it), and at the next search:
// * an item chosen for these letters is lifted in its own section (`pick_points`, up to 800: above a better match by name), and
// * the item the picks speak for most becomes the first row, whatever its kind, under "En iyi eşleşme" (`merge_with`): Enter opens
//   what was opened the last times.
// A choice counts in full for the very letters it was made with, less for a shorter or a longer query that begins the same way
// (typed "pho" then, "ph" now), and fades over months without use. A web search is never kept (as its use is not): what was typed
// to be looked up on the web stays off the disk.

/// One choice: how often, and when last (seconds since 1970).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pick {
    count: u32,
    last: u64,
}

/// Folded query -> the key of what was opened (`Target::key`) -> the choice.
pub(crate) type Picks = HashMap<String, HashMap<String, Pick>>;

/// How many typed queries are kept, and how many choices under each.
const MAX_PICK_QUERIES: usize = 400;
const MAX_PICKS_PER_QUERY: usize = 6;
/// A query is kept up to this many characters (a longer one is a sentence, not a habit).
const MAX_PICK_QUERY_CHARS: usize = 48;
/// What a choice is worth for a query that is not the one it was made with: the user typed more then (and less now), or less then.
const PICK_TYPED_MORE: f64 = 0.6;
const PICK_TYPED_LESS: f64 = 0.4;
/// A choice loses half its weight in this many days without being made again.
const PICK_HALF_DAYS: f64 = 60.0;
/// The weight from which an item is the best match: one choice for these very letters within about two months, or more than one
/// for letters that begin the same way.
const BEST_MIN: f64 = 0.5;

fn picks_path() -> Option<PathBuf> {
    crate::settings::app_dir().map(|d| d.join("quicksearch-picks.json"))
}

/// The picks file (a query whose entry this version cannot read does not cost the others).
pub(crate) fn parse_picks(json: &[u8]) -> Picks {
    let raw: HashMap<String, serde_json::Value> = serde_json::from_slice(json).unwrap_or_default();
    raw.into_iter().filter_map(|(q, v)| serde_json::from_value::<HashMap<String, Pick>>(v).ok().map(|m| (q, m))).filter(|(_, m)| !m.is_empty()).collect()
}

/// The query as the picks know it: folded like the matching folds it, without the spaces around it, not longer than a habit is.
pub(crate) fn pick_query(query: &str) -> String {
    fold(query.trim()).chars().take(MAX_PICK_QUERY_CHARS).collect()
}

/// Notes that `key` was opened after `query` was typed, at `now`. False when there is nothing to note (no query). Keeps the list
/// small: the weakest choice of a query goes when it has more than [`MAX_PICKS_PER_QUERY`], and the queries not chosen from for the
/// longest go when there are more than [`MAX_PICK_QUERIES`].
pub(crate) fn note_pick(picks: &mut Picks, query: &str, key: &str, now: u64) -> bool {
    let q = pick_query(query);
    if q.is_empty() {
        return false;
    }
    let chosen = picks.entry(q).or_default();
    let p = chosen.entry(key.to_string()).or_insert(Pick { count: 0, last: 0 });
    p.count = p.count.saturating_add(1);
    p.last = now;
    while chosen.len() > MAX_PICKS_PER_QUERY {
        let Some(weakest) = chosen.iter().filter(|(k, _)| k.as_str() != key).min_by_key(|(_, p)| (p.count, p.last)).map(|(k, _)| k.clone()) else { break };
        chosen.remove(&weakest);
    }
    if picks.len() > MAX_PICK_QUERIES {
        let mut by_age: Vec<(u64, String)> = picks.iter().map(|(q, m)| (m.values().map(|p| p.last).max().unwrap_or(0), q.clone())).collect();
        by_age.sort();
        for (_, q) in by_age.into_iter().take(picks.len() - MAX_PICK_QUERIES * 9 / 10) {
            picks.remove(&q);
        }
    }
    true
}

/// What the picks say for the folded query `q` at `now`: the key of each item that was chosen for these letters, or for letters that
/// begin the same way, and how much speaks for it. One pass over the picks for a search, not one for every candidate.
pub(crate) fn pick_weights(picks: &Picks, q: &str, now: u64) -> HashMap<String, f64> {
    let mut out: HashMap<String, f64> = HashMap::new();
    if q.is_empty() {
        return out;
    }
    for (typed, chosen) in picks {
        let closeness = if typed == q {
            1.0
        } else if typed.starts_with(q) {
            PICK_TYPED_MORE
        } else if q.starts_with(typed.as_str()) {
            PICK_TYPED_LESS
        } else {
            continue;
        };
        for (key, p) in chosen {
            let days = now.saturating_sub(p.last) as f64 / 86_400.0;
            *out.entry(key.clone()).or_default() += closeness * p.count as f64 * 0.5f64.powf(days / PICK_HALF_DAYS);
        }
    }
    out
}

/// What a weight lifts an item by in its own section: 277 for one fresh choice (more than the step from a match at a word's start to
/// a match at the name's start, so one choice is enough to put the chosen one first), up to 800.
pub(crate) fn pick_points(weight: f64) -> i32 {
    (weight.max(0.0).ln_1p() * 400.0).min(800.0) as i32
}

/// The key of the item that would be the best match for these weights, if any is: the heaviest from [`BEST_MIN`] on.
fn best_key(weights: &HashMap<String, f64>) -> Option<&String> {
    weights.iter().filter(|(_, w)| **w >= BEST_MIN).max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| b.0.cmp(a.0))).map(|(k, _)| k)
}

/// What the picks say for a query as typed (read from the store).
fn weights_for(query: &str) -> HashMap<String, f64> {
    let q = pick_query(query);
    with_store(|u| pick_weights(&u.picks, &q, now_secs()))
}

/// Whether the item the picks speak for most, for this query, is a file or a folder: the dock's search gets its files a moment after
/// the rest, and Enter in that moment must wait for them (the first row is about to change).
pub(crate) fn best_is_a_file(query: &str) -> bool {
    best_key(&weights_for(query)).is_some_and(|k| k.starts_with("path:"))
}

/// Keeps the choice of `target` for the typed `query` (not a web search, not without a query). The use count is another matter
/// ([`remember`]).
pub(crate) fn remember_pick(query: &str, target: &Target) {
    if matches!(target, Target::Web { .. } | Target::Calc { .. } | Target::PinDesk { .. } | Target::Inside { .. }) {
        return;
    }
    let key = target.key();
    let snapshot = with_store(|u| note_pick(&mut u.picks, query, &key, now_secs()).then(|| serde_json::to_vec(&u.picks).ok()).flatten());
    if let (Some(bytes), Some(path)) = (snapshot, picks_path()) {
        std::thread::spawn(move || {
            static WRITE: Mutex<()> = Mutex::new(());
            let _g = WRITE.lock().unwrap();
            let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        });
    }
}

/// Forgets what was opened (issue 1230: a recent item could not be taken off the list): `Some(key)` one item, its use and every
/// choice made for it; `None` all of them, the use counts and the choices, so the recent list is empty and nothing typed is kept.
/// Only the memory: no file the items stand for is touched.
pub(crate) fn forget(key: Option<&str>) {
    let (usage, picks) = with_store(|u| {
        forget_in(&mut u.map, &mut u.picks, key);
        (serde_json::to_vec(&u.map).ok(), serde_json::to_vec(&u.picks).ok())
    });
    for (bytes, path) in [(usage, usage_path()), (picks, picks_path())] {
        if let (Some(bytes), Some(path)) = (bytes, path) {
            std::thread::spawn(move || {
                static WRITE: Mutex<()> = Mutex::new(());
                let _g = WRITE.lock().unwrap();
                let tmp = path.with_extension(format!("json.{}.forget.tmp", std::process::id()));
                if std::fs::write(&tmp, bytes).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            });
        }
    }
}

/// [`forget`] on the two maps (pure).
fn forget_in(map: &mut HashMap<String, Use>, picks: &mut Picks, key: Option<&str>) {
    match key {
        Some(k) => {
            map.remove(k);
            for choices in picks.values_mut() {
                choices.remove(k);
            }
            picks.retain(|_, choices| !choices.is_empty());
        }
        None => {
            map.clear();
            picks.clear();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Matching and ranking (pure)

/// Lower case without Turkish / accented letters' marks: "Şarkı" and "sarki" match.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| *c != '\u{307}')
        .map(|c| match c {
            'ş' => 's',
            'ğ' => 'g',
            // (and the accents of Spanish, French, Portuguese: "pagina" finds "Página", "jose" finds "José")
            'ü' | 'û' | 'ú' | 'ù' => 'u',
            'ö' | 'ó' | 'ò' | 'ô' | 'õ' => 'o',
            'ç' => 'c',
            'ñ' => 'n',
            'ı' | 'î' | 'í' | 'ì' | 'ï' => 'i',
            'â' | 'á' | 'à' | 'ä' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            c => c,
        })
        .collect()
}

/// How well `name` matches the folded query `q`: whole name, start, start of a word, anywhere.
/// `None`: no match.
pub fn score(name: &str, q: &str) -> Option<i32> {
    score_with(name, q, false)
}

/// `score`, and for app names also the initials of their words ("vsc" → Visual Studio Code;
/// for page titles and file names that matched too much by chance).
pub(crate) fn score_with(name: &str, q: &str, initials: bool) -> Option<i32> {
    score_folded(&fold(name), q, initials)
}

/// [`score_with`] for a name that is folded already (a list of many names folds them once and compares at every keystroke).
pub(crate) fn score_folded(n: &str, q: &str, initials: bool) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    let short = (40 - n.chars().count() as i32).max(0);
    if n == q {
        return Some(1000);
    }
    if n.starts_with(q) {
        return Some(800 + short);
    }
    let is_start = |i: usize| i == 0 || !n[..i].chars().last().is_some_and(char::is_alphanumeric);
    if let Some(i) = n.match_indices(q).map(|(i, _)| i).find(|&i| is_start(i)) {
        let _ = i;
        return Some(600 + short);
    }
    if let Some(i) = n.find(q) {
        return Some(400 - (i as i32).min(100) + short / 2);
    }
    if !initials {
        return None;
    }
    // initials: each query letter starts a word, in order
    let starts: Vec<char> = n.char_indices().filter(|(i, _)| is_start(*i)).map(|(_, c)| c).collect();
    let mut it = starts.iter();
    if q.chars().all(|qc| it.any(|&c| c == qc)) && q.chars().count() >= 2 {
        return Some(300 + short / 2);
    }
    None
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    App { id: String, name: String },
    Path { path: PathBuf, dir: bool },
    Url { url: String },
    Web { query: String },
    /// A page of Windows' Settings, a setting on one, or a Control Panel task or tool (`settings_rows.rs`): how it is opened, as
    /// `rf_win::settingscat::Launch` writes it, and its name.
    Setting { launch: String, name: String },
    /// The answer to a typed calculation (`calc.rs`): copied, never opened or remembered.
    Calc { result: String },
    /// A command of the system (`qs_more::find_commands`): lock, shut down...
    Command { id: String },
    /// A result of PinDesk's launcher (`qs_more::pindesk_results`): the Flow request Enter sends it, its picture (a file, or
    /// `glyph:` and a Segoe Fluent Icons character) and whether the search stays open after it. Never remembered.
    PinDesk { action: String, icon: String, keep: bool },
    /// A place inside a file where `query` was found: a page (from 1; a slide of a presentation) PinDesk's reader opens at, or a
    /// line of a text file; neither: the document opens in PinDesk searching `query`. Never remembered.
    Inside { path: PathBuf, page: Option<u32>, line: Option<u32>, query: String },
}

impl Target {
    pub(crate) fn key(&self) -> String {
        match self {
            Target::App { id, .. } => format!("app:{id}"),
            Target::Path { path, .. } => format!("path:{}", path.to_string_lossy().to_lowercase()),
            Target::Url { url } => format!("url:{url}"),
            Target::Web { query } => format!("web:{query}"),
            Target::Setting { launch, name } => format!("setting:{launch}:{}", name.to_lowercase()),
            Target::Calc { result } => format!("calc:{result}"),
            Target::Command { id } => format!("cmd:{id}"),
            Target::PinDesk { action, .. } => format!("pindesk:{action}"),
            Target::Inside { path, page, line, .. } => format!("inside:{}:{page:?}:{line:?}", path.to_string_lossy().to_lowercase()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Recent,
    /// The answer to a typed calculation: above everything else, without a header.
    Calc,
    /// The one item the picks speak for most for this query (`merge_with`): first, whatever its kind.
    Best,
    Apps,
    /// Lock, sleep, shut down... (`qs_more`)
    Commands,
    /// Windows' settings and tools: before the files, as Windows' own search has them (seven files named like the query would push
    /// the page the user wants out of sight).
    Settings,
    /// What PinDesk's launcher answered for `p ...`.
    PinDesk,
    /// Folders found by name, above the files (the user: "tell folders and files apart").
    Folders,
    /// PDFs, Word, Excel, PowerPoint, text... (`qs_more::is_document_name`): apart from the other files; Enter opens them in
    /// PinDesk's reader.
    Documents,
    Files,
    /// Lines inside the file being searched (`QuickSearch::inside`).
    Inside,
    Bookmarks,
    Web,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub target: Target,
    pub title: String,
    pub detail: String,
    pub section: Section,
    pub score: i32,
}

/// Everything found for one query, in the order shown.
pub struct Found {
    pub items: Vec<Item>,
    /// The file index is still being built: files may be missing.
    pub index_building: bool,
    /// No file index (turned off in Settings): no files at all.
    pub index_off: bool,
}

pub(crate) fn web_url(engine: WebSearch, q: &str) -> String {
    let enc: String = q
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    match engine {
        WebSearch::Google => format!("https://www.google.com/search?q={enc}"),
        WebSearch::Bing => format!("https://www.bing.com/search?q={enc}"),
        WebSearch::DuckDuckGo => format!("https://duckduckgo.com/?q={enc}"),
        WebSearch::Yandex => format!("https://yandex.com/search/?text={enc}"),
    }
}

pub(crate) fn engine_name(engine: WebSearch) -> &'static str {
    match engine {
        WebSearch::Google => "Google",
        WebSearch::Bing => "Bing",
        WebSearch::DuckDuckGo => "DuckDuckGo",
        WebSearch::Yandex => "Yandex",
    }
}

pub(crate) fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

/// Folders and documents found by name get sections of their own, apart from the other files.
pub(crate) fn split_folders(items: &mut [Item]) {
    for i in items.iter_mut() {
        if i.section != Section::Files {
            continue;
        }
        match &i.target {
            Target::Path { dir: true, .. } => i.section = Section::Folders,
            Target::Path { path, dir: false } if crate::qs_more::is_document_name(&file_name(path)) => i.section = Section::Documents,
            _ => {}
        }
    }
    items.sort_by_key(|i| section_rank(i.section));
}

/// The sections whose order Settings → HyperSearch → "Order of the results" sets, by their names in the settings file.
pub(crate) const ORDERED: [(&str, Section); 5] =
    [("apps", Section::Apps), ("settings", Section::Settings), ("folders", Section::Folders), ("documents", Section::Documents), ("files", Section::Files)];

/// The order chosen in Settings (names of [`ORDERED`]); a name missing from it keeps its default place after the others.
static ORDER: std::sync::RwLock<Vec<Section>> = std::sync::RwLock::new(Vec::new());

pub(crate) fn set_order(names: &[String]) {
    let mut order: Vec<Section> = names.iter().filter_map(|n| ORDERED.iter().find(|(k, _)| k == n).map(|(_, s)| *s)).collect();
    for (_, s) in ORDERED {
        if !order.contains(&s) {
            order.push(s);
        }
    }
    order.dedup();
    if let Ok(mut o) = ORDER.write() {
        *o = order;
    }
}

/// Where a section is shown: the recent ones, the answer and the best match first, the system's commands and PinDesk's answers
/// (asked for by their words or `p `), then the sections in the chosen order, then lines inside a file, bookmarks and the web.
pub(crate) fn section_rank(s: Section) -> u8 {
    match s {
        Section::Recent => 0,
        Section::Calc => 1,
        Section::Best => 2,
        Section::Commands => 3,
        Section::PinDesk => 4,
        Section::Inside => 20,
        Section::Bookmarks => 21,
        Section::Web => 22,
        _ => {
            let at = ORDER.read().ok().and_then(|o| o.iter().position(|x| *x == s));
            // (nothing set yet: the default order of [`ORDERED`])
            5 + at.or_else(|| ORDERED.iter().position(|(_, x)| *x == s)).unwrap_or(9) as u8
        }
    }
}

/// Where the search looks besides everywhere: one folder and what is under it, or inside one file.
#[derive(Clone, Default)]
struct Mode {
    /// Only under this folder (the tab HyperSearch was opened from, while "this folder" is chosen).
    under: Option<PathBuf>,
    /// Inside this file.
    inside: Option<PathBuf>,
    /// What is in this folder (walked into with →).
    browse: Option<PathBuf>,
}

/// Searches every source for `query` (blocks: run off the UI thread).
fn search(query: &str, engine: WebSearch, with_bookmarks: bool, index_on: bool, show_recent: bool, mode: Mode) -> Found {
    if let Some(file) = &mode.inside {
        return Found { items: crate::qs_more::inside(file, query), index_building: false, index_off: false };
    }
    if let Some(dir) = &mode.browse {
        let mut items = crate::qs_more::list_folder(dir, query, INCLUDE_HIDDEN.load(std::sync::atomic::Ordering::Relaxed));
        split_folders(&mut items);
        return Found { items, index_building: false, index_off: false };
    }
    // `p ...`: PinDesk's launcher answers, as in Flow Launcher (`p` alone lists what it can do)
    if crate::pindesk::installed_cached()
        && let Some(rest) = crate::qs_more::pindesk_query(query)
    {
        return Found { items: crate::qs_more::pindesk_results(rest), index_building: false, index_off: false };
    }
    // a scope typed first: `g ` Google with its suggestions, `f ` files, `folder ` folders, `.pdf ` one kind of file
    if let Some((scope, rest)) = crate::qs_more::scoped(query) {
        return scoped_search(&scope, rest, index_on, &mode);
    }
    if let Some(folder) = &mode.under {
        if fold(query.trim()).is_empty() {
            return Found { items: Vec::new(), index_building: false, index_off: false };
        }
        let hidden = INCLUDE_HIDDEN.load(std::sync::atomic::Ordering::Relaxed);
        let mut items = crate::qs_more::search_under(folder, query, hidden);
        // the installed apps too, above (the user: "it should find the apps as well"), from two letters on
        if fold(query.trim()).chars().count() >= 2 {
            items.extend(search_local(query, engine, false).into_iter().filter(|i| i.section == Section::Apps));
        }
        split_folders(&mut items);
        if let Some(result) = crate::calc::answer(query) {
            items.insert(0, Item { title: result.clone(), detail: t!("Panoya kopyala").to_string(), target: Target::Calc { result }, section: Section::Calc, score: 0 });
        }
        return Found { items, index_building: false, index_off: false };
    }
    if fold(query.trim()).is_empty() {
        // nothing typed: what was opened most lately, unless the setting says to show nothing (`quick_search_recent`)
        return Found { items: if show_recent { recent() } else { Vec::new() }, index_building: false, index_off: false };
    }
    let mut local = search_local(query, engine, with_bookmarks);
    local.extend(crate::qs_more::find_commands(query));
    let mut files = search_files(query, index_on);
    let answer = crate::calc::answer(query);
    // the "*" of a multiplication is not a wildcard: what the index matched with it is noise
    if answer.is_some() && query.contains('*') {
        files.items.clear();
    }
    let mut items = merge(query, local, files.items);
    // the pinned folders (Downloads, Documents...) before every other folder of their name
    crate::qs_more::put_pinned_first(&mut items, crate::qs_more::pinned_matches(query));
    split_folders(&mut items);
    if let Some(result) = answer {
        items.insert(0, Item { title: result.clone(), detail: t!("Panoya kopyala").to_string(), target: Target::Calc { result }, section: Section::Calc, score: 0 });
    }
    Found { items, index_building: files.index_building, index_off: files.index_off }
}

/// [`search`] within a scope typed first ([`crate::qs_more::scoped`]): in this folder or everywhere, as chosen.
fn scoped_search(scope: &crate::qs_more::Scope, rest: &str, index_on: bool, mode: &Mode) -> Found {
    use crate::qs_more::{Scope, scope_keeps_name};
    if matches!(scope, Scope::Google | Scope::YouTube) {
        return Found { items: crate::qs_more::google_items(rest, *scope == Scope::YouTube), index_building: false, index_off: false };
    }
    let keep = |name: &str| scope_keeps_name(scope, name);
    let (mut items, building, off) = match &mode.under {
        Some(folder) => {
            let hidden = INCLUDE_HIDDEN.load(std::sync::atomic::Ordering::Relaxed);
            let found = crate::qs_more::search_under(folder, rest, hidden);
            (found.into_iter().filter(|i| matches!(&i.target, Target::Path { path, .. } if keep(&file_name(path)))).collect::<Vec<_>>(), false, false)
        }
        None => {
            let f = search_files_where(rest, index_on, &keep);
            (f.items, f.index_building, f.index_off)
        }
    };
    // the name said what it may be; the disk says what it is
    items.retain_mut(|i| match &mut i.target {
        Target::Path { path, dir } => {
            *dir = path.is_dir();
            (*scope == Scope::Folders) == *dir
        }
        _ => false,
    });
    if *scope == Scope::Folders && mode.under.is_none() {
        crate::qs_more::put_pinned_first(&mut items, crate::qs_more::pinned_matches(rest));
    }
    split_folders(&mut items);
    Found { items, index_building: building, index_off: off }
}

/// Google's or YouTube's logo, drawn (no picture of theirs is shipped): Google's blue G on white, YouTube's white play triangle
/// on its red.
fn site_logo(site: &crate::qs_more::Scope, size: f32) -> AnyElement {
    let base = div().size(px(size)).flex_none().flex().items_center().justify_center();
    match site {
        crate::qs_more::Scope::YouTube => base
            .rounded(px(size * 0.25))
            .bg(gpui_kit::rgb(0xFF0000))
            .child(Icon::new(L::Play).size(px(size * 0.55)).text_color(gpui_kit::rgb(0xFFFFFF)))
            .into_any_element(),
        _ => base
            .rounded_full()
            .bg(gpui_kit::rgb(0xFFFFFF))
            .border_1()
            .border_color(gpui_kit::rgb(0xDADCE0))
            .text_size(px(size * 0.68))
            .font_weight(FontWeight::BOLD)
            .text_color(gpui_kit::rgb(0x4285F4))
            .child("G")
            .into_any_element(),
    }
}

/// Whether the app `id` is among the installed apps. An empty list (not read yet, or the read failed) keeps everything: nothing is
/// taken away on a guess.
fn still_installed(id: &str, installed: &[rf_win::apps::App]) -> bool {
    installed.is_empty() || installed.iter().any(|a| a.id.eq_ignore_ascii_case(id))
}

/// What was opened most lately, for an empty query.
pub(crate) fn recent() -> Vec<Item> {
    let used: HashMap<String, Use> = with_usage(|m| m.clone());
    let mut v: Vec<&Use> = used.values().filter(|u| !matches!(u.target, Target::Web { .. })).collect();
    v.sort_by_key(|u| std::cmp::Reverse(boost(u)));
    // a file deleted since is left out, and so is an app that is no longer installed (the usage memory kept FL Studio 2025 after it was replaced by 2026)
    let installed = apps();
    v.into_iter()
        .filter(|u| !matches!(&u.target, Target::Path { path, .. } if !path.exists()))
        .filter(|u| match &u.target {
            Target::App { id, .. } => still_installed(id, &installed),
            _ => true,
        })
        .take(8)
        .map(|u| Item { target: u.target.clone(), title: u.title.clone(), detail: u.detail.clone(), section: Section::Recent, score: 0 })
        .collect()
}

/// The sources that need no file index and answer at once: installed apps, bookmarks (when asked for) and the web search, in that
/// order. The dock's search shows these on every keystroke and the files when they arrive. `query` must not be blank.
pub(crate) fn search_local(query: &str, engine: WebSearch, with_bookmarks: bool) -> Vec<Item> {
    let q = fold(query.trim());
    let (_, lift) = lifts(query);
    let mut items = Vec::new();
    // apps: by their display name, and by the file name of their program (`cmd` finds "Komut İstemi"; see `run_names.rs`). A match on
    // the program's name ranks a little below the same kind of match on the display name.
    let listed = apps();
    let mut a: Vec<Item> = listed
        .iter()
        .filter_map(|app| {
            let t = Target::App { id: app.id.clone(), name: app.name.clone() };
            let by_name = score_with(&app.name, &q, true);
            let by_file = crate::run_names::app_file_stem(&app.id).and_then(|stem| score(&stem, &q)).map(|s| s - FILE_NAME_MATCH);
            let s = by_name.max(by_file)?;
            Some(Item { score: s + lift(&t), title: app.name.clone(), detail: String::new(), section: Section::Apps, target: t })
        })
        .collect();
    // a run command, as Windows' search and the Run box have it: the query IS the name of a program (`dxdiag`, `regedit`,
    // `services.msc`). Not offered when an app in the list is that very program (the app's own row stands for it).
    if let Some(exe) = crate::run_names::resolve(query.trim()) {
        let wanted = crate::run_names::stem_of(query.trim());
        let an_app_is_it = listed.iter().any(|app| crate::run_names::app_file_stem(&app.id).is_some_and(|s| s == wanted));
        if !an_app_is_it {
            let folder = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
            let t = Target::Path { path: exe.clone(), dir: false };
            a.push(Item { score: RUN_COMMAND + lift(&t), title: file_name(&exe), detail: format!("{} · {folder}", t!("Komut")), section: Section::Apps, target: t });
        }
    }
    a.sort_by_key(|i| std::cmp::Reverse(i.score));
    items.extend(a.into_iter().take(MAX_APPS));
    // Windows' settings and tools, from Windows' own catalogue (read in the background the first time: no rows until it is there)
    items.extend(crate::settings_rows::find(&q, &lift));
    // bookmarks
    if with_bookmarks {
        let mut b: Vec<Item> = bookmarks()
            .iter()
            .filter_map(|bm| {
                let host = bm.url.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("").trim_start_matches("www.");
                let s = score(&bm.name, &q).or_else(|| score(host, &q).map(|s| s - 100))?;
                let t = Target::Url { url: bm.url.clone() };
                Some(Item { score: s + lift(&t), title: bm.name.clone(), detail: host.to_string(), section: Section::Bookmarks, target: t })
            })
            .collect();
        b.sort_by_key(|i| std::cmp::Reverse(i.score));
        items.extend(b.into_iter().take(MAX_BOOKMARKS));
    }
    // the web, always last
    items.push(Item {
        target: Target::Web { query: query.trim().to_string() },
        title: query.trim().to_string(),
        detail: engine_name(engine).to_string(),
        section: Section::Web,
        score: 0,
    });
    items
}

/// What the file index found for a query.
pub(crate) struct FilesFound {
    pub items: Vec<Item>,
    /// The file index is still being built: files may be missing.
    pub index_building: bool,
    /// No file index (turned off in Settings): no files at all.
    pub index_off: bool,
}

/// Files and folders from the name index, every indexed drive, ranked (blocks: off the UI thread). Needs the index, which only the
/// main app loads. `query` must not be blank.
/// Whether HyperSearch finds hidden items too: the file manager's "Show hidden items" (`Settings::show_hidden`), set with the
/// settings. Off, everything under a hidden folder was left out, AppData with it: issue 1230 could not find the Bluetooth
/// shortcut of SendTo (`%APPDATA%\Microsoft\Windows\SendTo`) that Everything finds.
static INCLUDE_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn set_include_hidden(on: bool) {
    INCLUDE_HIDDEN.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn search_files(query: &str, index_on: bool) -> FilesFound {
    search_files_where(query, index_on, &|_| true)
}

/// [`search_files`] among the names `keep` takes (a scope typed first: `.pdf `, `folder `).
pub(crate) fn search_files_where(query: &str, index_on: bool, keep: &(dyn Fn(&str) -> bool + Sync)) -> FilesFound {
    let q = fold(query.trim());
    // One letter matches millions of names: ranking them all only delays the second letter's search, which comes a moment later
    // (the window opens with the first letter typed in a folder). The files come from two letters on.
    if q.chars().count() < 2 && !query.contains(['*', '?']) {
        return FilesFound { items: Vec::new(), index_building: false, index_off: !index_on };
    }
    let (used, lift) = lifts(query);
    let mut index_building = false;
    let status = rf_win::indexer::status();
    // on in Settings but not started yet (it starts a few seconds after rustyfiles): coming
    let index_off = !index_on;
    if index_on && status.is_empty() {
        index_building = true;
    }
    // a wildcard query ("*.psd") is the index's glob: its hits all match equally
    let glob = query.contains(['*', '?']);
    let mut hits: Vec<(i32, PathBuf)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |p: PathBuf, hits: &mut Vec<(i32, PathBuf)>| {
        if !seen.insert(p.clone()) {
            return;
        }
        let s = if glob { Some(500) } else { score(&file_name(&p), &q) };
        if let Some(s) = s {
            // a shallower path is likelier what is meant
            let depth = p.components().count() as i32;
            hits.push((s - depth * 4, p));
        }
    };
    for (root, state, _, _) in status {
        match state {
            rf_win::indexer::State::Ready => {}
            rf_win::indexer::State::Building => {
                index_building = true;
                continue;
            }
            _ => continue,
        }
        // the best names first, whatever their place in the index (a common fragment matches
        // tens of thousands of files)
        // (system, cache and temporary files never take a place among the best: `qs_more::noise_name`)
        let rank = |name: &str| {
            if crate::qs_more::noise_name(name, &q) || !keep(name) {
                return None;
            }
            if glob { Some(500) } else { score(name, &q) }
        };
        let hidden = INCLUDE_HIDDEN.load(std::sync::atomic::Ordering::Relaxed);
        if let Some(found) = rf_win::indexer::search_ranked(query.trim(), &root, hidden, FILE_POOL, &rank) {
            for (_, p) in found {
                if !crate::qs_more::noise_path(&p, &q) {
                    add(p, &mut hits);
                }
            }
        }
    }
    // what was opened before is always a candidate (the cap above could leave it out); only a
    // name that matches is looked for on the disk
    for u in used.values() {
        if let Target::Path { path, .. } = &u.target
            && (glob || score(&file_name(path), &q).is_some())
            && keep(&file_name(path))
            && path.exists()
        {
            add(path.clone(), &mut hits);
        }
    }
    let mut f: Vec<Item> = hits
        .into_iter()
        .map(|(s, p)| {
            let target = Target::Path { path: p.clone(), dir: false };
            Item { score: s + lift(&target), title: file_name(&p), detail: p.parent().map(|d| d.display().to_string()).unwrap_or_default(), section: Section::Files, target }
        })
        .collect();
    f.sort_by_key(|i| std::cmp::Reverse(i.score));
    FilesFound { items: newest_first(f), index_building, index_off }
}

/// Of what matched the name (best first): the best folders, then the files from the newest to the oldest (the user: "the most
/// recent files first"), each kind to its own cap. Reads each candidate's metadata (blocks: the search's background task).
pub(crate) fn newest_first(found: Vec<Item>) -> Vec<Item> {
    let mut dirs = Vec::new();
    let mut files: Vec<(std::time::SystemTime, Item)> = Vec::new();
    for mut i in found {
        let Target::Path { path, dir } = &mut i.target else { continue };
        let Some((is_dir, modified)) = stat_kept(path) else { continue };
        *dir = is_dir;
        if *dir {
            if dirs.len() < MAX_DIRS {
                dirs.push(i);
            }
        } else {
            files.push((modified, i));
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    dirs.extend(files.into_iter().take(MAX_FILES).map(|(_, i)| i));
    dirs
}

/// The search of this number is the newest: an older one still waiting is not run ([`SETTLE_MS`]).
static LATEST_SEARCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long a query waits before it is looked up: typing on in that time drops it. Low enough not to be seen; it spares the disk
/// and the processor the searches for "p", "pi", "pin"... of a word typed quickly (the user: "searching with little consumption").
const SETTLE_MS: u64 = 35;

/// Whether a path is a folder, and when it was changed, kept for a minute: each letter typed finds mostly the same files again,
/// and every one was asked of the disk again ([`newest_first`]).
fn stat_kept(path: &Path) -> Option<(bool, std::time::SystemTime)> {
    type Kept = HashMap<PathBuf, (bool, std::time::SystemTime, std::time::Instant)>;
    static KEPT: std::sync::LazyLock<std::sync::Mutex<Kept>> = std::sync::LazyLock::new(Default::default);
    const FOR: std::time::Duration = std::time::Duration::from_secs(60);
    if let Some(&(d, m, at)) = KEPT.lock().ok()?.get(path)
        && at.elapsed() < FOR
    {
        return Some((d, m));
    }
    let meta = std::fs::metadata(path).ok()?;
    let v = (meta.is_dir(), meta.modified().unwrap_or(std::time::UNIX_EPOCH));
    if let Ok(mut k) = KEPT.lock() {
        if k.len() > 8192 {
            k.clear();
        }
        k.insert(path.to_path_buf(), (v.0, v.1, std::time::Instant::now()));
    }
    Some(v)
}

/// What was opened before (for the candidates it adds) and what use lifts an item by for this query: how often it is opened
/// ([`boost`]) and whether it was chosen for these letters ([`pick_points`]).
fn lifts(query: &str) -> (HashMap<String, Use>, impl Fn(&Target) -> i32) {
    let q = pick_query(query);
    let (used, weights) = with_store(|u| (u.map.clone(), pick_weights(&u.picks, &q, now_secs())));
    let counts = used.clone();
    (used, move |t: &Target| {
        let key = t.key();
        counts.get(&key).map_or(0, boost) + weights.get(&key).map_or(0, |w| pick_points(*w))
    })
}

/// Puts the sources' answers in the order shown: the best match for the typed `query` first if the picks know one, then by section
/// (apps, settings, files, bookmarks, web), each section keeping its own ranking.
pub(crate) fn merge(query: &str, local: Vec<Item>, files: Vec<Item>) -> Vec<Item> {
    merge_with(&weights_for(query), local, files)
}

/// [`merge`] for weights that are known ([`pick_weights`]). The item the picks speak for most (from [`BEST_MIN`] on; never the web
/// search) leaves its section and becomes the first row, under "En iyi eşleşme".
pub(crate) fn merge_with(weights: &HashMap<String, f64>, local: Vec<Item>, files: Vec<Item>) -> Vec<Item> {
    let mut all = local;
    all.extend(files);
    let best = all
        .iter()
        .enumerate()
        .filter(|(_, i)| !matches!(i.target, Target::Web { .. }))
        .filter_map(|(ix, i)| weights.get(&i.target.key()).map(|w| (ix, *w, i.score)))
        .filter(|(_, w, _)| *w >= BEST_MIN)
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(a.2.cmp(&b.2)).then(b.0.cmp(&a.0)))
        .map(|(ix, _, _)| ix);
    if let Some(ix) = best {
        all[ix].section = Section::Best;
    }
    all.sort_by_key(|i| section_rank(i.section));
    all
}

// ---------------------------------------------------------------------------------------------
// The window

struct Host {
    window: Option<WindowHandle<QuickSearch>>,
    images: Option<Entity<ImageCache>>,
}
impl Global for Host {}

fn host(cx: &mut App) -> &mut Host {
    if !cx.has_global::<Host>() {
        cx.set_global(Host { window: None, images: None });
    }
    cx.global_mut::<Host>()
}

pub fn close(cx: &mut App) {
    if let Some(w) = host(cx).window.take() {
        let _ = w.update(cx, |qs, window, cx| {
            // kept for the next opening by the shortcut (`restore_saved`)
            qs.save(cx);
            window.remove_window()
        });
    }
}

/// Opens the window with `text` already typed (a letter typed in a folder's list: Settings → "Typing in a folder"), or types it
/// into the window when it is open.
pub fn open_with(text: String, cx: &mut App) {
    let open = host(cx).window.is_some_and(|w| w.update(cx, |_, _, _| ()).is_ok());
    if !open {
        host(cx).window = None;
        show(cx);
    }
    if let Some(w) = host(cx).window {
        let _ = w.update(cx, |qs, window, cx| {
            let q = if open { format!("{}{text}", qs.input.read(cx).value()) } else { text.clone() };
            qs.input.update(cx, |s, cx| s.set_value(q, window, cx));
            qs.run_search(cx);
        });
    }
}

/// Where a search opened by typing in a list (a tab, or an Open/Save dialog) sends what is picked: that view goes to the file's
/// folder and selects it (the user: "it takes me to where the file is, selected, so I can send it right away").
pub struct Back {
    pub view: WeakEntity<crate::folder_view::FolderView>,
    pub window: AnyWindowHandle,
    /// Search the whole PC first (an Open/Save dialog: the file is rarely in the folder it opened on); else this folder first.
    pub whole: bool,
}

/// [`open_with`] from a folder's list: the first search is under `folder` ("this folder", or the whole PC for a dialog) and Tab
/// switches; what is picked goes back to the list (`back`).
pub fn open_in(text: String, folder: Option<PathBuf>, back: Option<Back>, cx: &mut App) {
    let open = host(cx).window.is_some_and(|w| w.update(cx, |_, _, _| ()).is_ok());
    if !open {
        host(cx).window = None;
        show(cx);
        if let Some(w) = host(cx).window {
            let _ = w.update(cx, |qs, _, _| {
                qs.whole = back.as_ref().is_some_and(|b| b.whole) || folder.is_none();
                qs.folder = folder;
                qs.back = back;
            });
        }
    }
    open_with(text, cx);
}

/// The hotkey: opens the window, or closes it when it is open.
pub fn toggle(cx: &mut App) {
    if let Some(w) = host(cx).window {
        // (closed some other way, Alt+F4: the press opens a new one)
        if w.update(cx, |_, _, _| ()).is_ok() {
            close(cx);
            return;
        }
        host(cx).window = None;
    }
    show(cx);
    // the shortcut opens it where it was left (typing a letter in a list, `open_with`, starts afresh)
    if let Some(w) = host(cx).window {
        let _ = w.update(cx, |qs, _, cx| qs.restore_saved(cx));
    }
}

/// The window, opened empty.
fn show(cx: &mut App) {
    let images = match host(cx).images.clone() {
        Some(i) => i,
        None => {
            let i = cx.new(ImageCache::new);
            host(cx).images = Some(i.clone());
            i
        }
    };
    // centered on the screen under the pointer, in its upper part (where the eyes are)
    let work = rf_win::look::win::work_area_at_cursor();
    let origin = point(px(work[0] + (work[2] - WIDTH) / 2.), px(work[1] + work[3] * 0.22));
    let max_h = (work[3] * 0.78 - 24.).max(200.);
    let display_id = cx
        .displays()
        .into_iter()
        .find(|d| {
            let b = d.visible_bounds();
            (f32::from(b.origin.x) - work[0]).abs() < 2.0 && (f32::from(b.origin.y) - work[1]).abs() < 2.0
        })
        .map(|d| d.id());
    // automated UI tests: shown without taking the foreground from the user
    let test = std::env::var_os("RUSTYFILES_QUICK_SEARCH_NOACTIVATE").is_some();
    // with HyperGlass as the app's backdrop the search is on the same glass; else Windows' acrylic as before
    let glassy = crate::settings::glass_available()
        && cx.try_global::<Settings>().is_some_and(|s| s.backdrop_in_use() == crate::settings::BackdropPref::Glass);
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, size(px(WIDTH), px(64.))))),
        display_id,
        titlebar: None,
        focus: !test,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        // (opaque with "ClearType text" while the material is Solid; Windows rounds its corners)
        window_background: if !glassy && crate::theme::cleartype_solid() { WindowBackgroundAppearance::Opaque } else { crate::theme::popup_material(glassy) },
        ..Default::default()
    };
    match cx.open_window(opts, move |window, cx| {
        let hwnd = crate::look::window::hwnd_of(window);
        rf_win::window::set_dark_mode(hwnd, Palette::for_window(window).dark);
        if !glassy && (crate::theme::cleartype_solid() || crate::theme::black_popups()) {
            rf_win::window::set_rounded_no_border(hwnd);
            if crate::theme::black_popups() {
                // black on black needs an edge: the palette's border (white at 14%) over black
                rf_win::window::set_border_color(hwnd, 0x0024_2424);
            }
        }
        crate::glass::keep_out_of_capture(hwnd);
        // summoned from another app: take the keyboard (the hotkey press allows it)
        if !test {
            rf_win::window::bring_to_front(hwnd);
        }
        cx.new(|cx| QuickSearch::new(images, max_h, glassy, window, cx))
    }) {
        Ok(w) => host(cx).window = Some(w),
        Err(e) => log::warn!("quick search window: {e:#}"),
    }
}

pub struct QuickSearch {
    input: Entity<InputState>,
    images: Entity<ImageCache>,
    items: Vec<Item>,
    index_building: bool,
    index_off: bool,
    selected: usize,
    generation: u64,
    /// The search `items` came from: Enter pressed before the newest results arrive waits
    /// for them (it would open the previous query's result).
    items_generation: u64,
    pending: Option<How>,
    /// The window's tallest size (from its top to the screen's bottom): the list scrolls past it.
    max_h: f32,
    scroll: ScrollHandle,
    /// The keyboard moved the selection: bring it into view.
    reveal: bool,
    /// The glass behind the window, when HyperGlass is the app's backdrop (`None`: Windows' acrylic).
    glass: Option<crate::glass_watch::PopupGlass>,
    _glass_watch: Option<Task<()>>,
    _search: Option<Task<()>>,
    _subs: Vec<Subscription>,
    /// The folder of the tab HyperSearch was opened from by typing (`open_in`): files are looked for under it while `whole` is
    /// off; Tab switches.
    folder: Option<PathBuf>,
    whole: bool,
    /// Searching inside this file (Ctrl+F on a file's row; Backspace in an empty box or its chip's × leaves).
    inside: Option<PathBuf>,
    /// The command waiting for its second Enter (restart, shut down, sign out).
    confirm: Option<String>,
    /// A query PinDesk's launcher asked for, to type in at the next frame.
    next_query: Option<String>,
    /// The list the search was opened from by typing: Enter on a file or folder goes there (`Back`).
    back: Option<Back>,
    /// Walking folders in the search: the folder listed (→ on a folder's row went in), and the way back (← comes out).
    browse: Option<PathBuf>,
    trail: Vec<Crumb>,
    /// The row to select when the next results come (back out of a folder: the one that was selected there).
    restore: Option<Restore>,
    /// The text typed in at the next frame is selected whole (the search opened again where it was left).
    select_next: bool,
    /// A press on a row (its index and where), which becomes a drag of its file when the pointer moves on (`drag_threshold`).
    press: Option<(usize, Point<Pixels>)>,
    /// The press became a drag: its release is no click.
    dragged: bool,
}

/// Where the search was before → went into a folder.
#[derive(Clone)]
struct Crumb {
    query: String,
    browse: Option<PathBuf>,
    selected: usize,
}

#[derive(Clone)]
enum Restore {
    Row(usize),
    Path(PathBuf),
}

/// How far the pointer moves with the button down before a press on a row becomes a drag of its file.
const DRAG_PX: f32 = 6.;

/// What the search held when it closed, given back when the shortcut opens it again (the user: "I come back and it is where I was,
/// with what I typed, selected").
#[derive(Clone)]
struct Saved {
    query: String,
    inside: Option<PathBuf>,
    browse: Option<PathBuf>,
    trail: Vec<Crumb>,
    selected: usize,
}

static SAVED: std::sync::Mutex<Option<Saved>> = std::sync::Mutex::new(None);

impl QuickSearch {
    fn new(images: Entity<ImageCache>, max_h: f32, glassy: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Uygulama, dosya ya da web'de ara")));
        let mut subs = vec![cx.subscribe_in(&input, window, |this: &mut Self, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                this.run_search(cx);
            }
        })];
        subs.push(cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() {
                let wid = window.window_handle().window_id();
                if crate::fluent_menu::is_open_for(wid, cx) {
                    crate::fluent_menu::on_dismiss_for(wid, close, cx);
                    return;
                }
                // Issue 1283 ("HyperSearch intermittently closes while I am typing"): the foreground is looked at again a moment later.
                // It may have come back (a window of the system passing through, or none at all for an instant), and then the search
                // stays; otherwise it closes, and the log says which window took the foreground, so that the next report names it.
                let me = crate::look::window::hwnd_of(window);
                cx.spawn(async move |_, cx| {
                    // (up to half a second: the foreground back to the search keeps it; another window's closes it; nobody's waits)
                    let mut front = 0;
                    for _ in 0..4 {
                        cx.background_executor().timer(Duration::from_millis(120)).await;
                        front = rf_win::window::foreground();
                        if front != 0 {
                            break;
                        }
                    }
                    if stays_open(me, front) {
                        log::info!("quick search: the foreground went away for a moment and came back: the window stays");
                        return;
                    }
                    log::info!("quick search: the window lost the foreground to {} and closes", window_owner(front));
                    // (only this window: one closed and opened again in the meantime is a new one, and stays)
                    cx.update(|cx| {
                        if host(cx).window.is_some_and(|w| w.window_id() == wid) {
                            close(cx);
                        }
                    });
                })
                .detach();
            }
        }));
        subs.push(cx.observe(&images, |_, _, cx| cx.notify()));
        input.update(cx, |s, cx| s.focus(window, cx));
        let glass = glassy.then(|| crate::glass_watch::PopupGlass::start_panel(crate::look::window::hwnd_of(window), Palette::for_window(window).dark));
        let glass_watch = glass.is_some().then(|| crate::glass_watch::watch(cx, |this: &mut Self| this.glass.as_mut()));
        let mut this = Self {
            input,
            images,
            items: Vec::new(),
            index_building: false,
            index_off: false,
            selected: 0,
            generation: 0,
            items_generation: 0,
            pending: None,
            max_h,
            scroll: ScrollHandle::new(),
            reveal: false,
            glass,
            _glass_watch: glass_watch,
            _search: None,
            _subs: subs,
            folder: None,
            whole: false,
            inside: None,
            confirm: None,
            next_query: None,
            back: None,
            browse: None,
            trail: Vec::new(),
            restore: None,
            select_next: false,
            press: None,
            dragged: false,
        };
        this.run_search(cx);
        this
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        // (a new query: a command waiting for its second Enter asks again; the index's own look-again keeps it)
        self.confirm = None;
        self.search_again(cx);
    }

    /// Looks the current query up, as the search numbered `generation`; [`Self::run_search`] numbers a new one.
    fn search_again(&mut self, cx: &mut Context<Self>) {
        let generation = self.generation;
        let query = self.input.read(cx).value().to_string();
        let s = cx.global::<Settings>();
        let (engine, with_bookmarks, index_on, show_recent) = (s.web_search, s.quick_search_bookmarks, s.name_index, s.quick_search_recent);
        let mode = Mode { under: self.folder.clone().filter(|_| !self.whole), inside: self.inside.clone(), browse: self.browse.clone() };
        LATEST_SEARCH.store(generation, std::sync::atomic::Ordering::Relaxed);
        let timer = cx.background_executor().timer(std::time::Duration::from_millis(SETTLE_MS));
        let work = cx.background_spawn(async move {
            // typed on since (a letter every few tens of milliseconds): this query is not looked up at all, only the last one is
            timer.await;
            if LATEST_SEARCH.load(std::sync::atomic::Ordering::Relaxed) != generation {
                return Found { items: Vec::new(), index_building: false, index_off: false };
            }
            search(&query, engine, with_bookmarks, index_on, show_recent, mode)
        });
        self._search = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                // the same query looked up again (the index was being built): keep the selection where it was
                let again = this.items_generation == generation;
                this.items = found.items;
                this.index_building = found.index_building;
                this.index_off = found.index_off;
                this.items_generation = generation;
                if !again {
                    this.selected = match this.restore.take() {
                        Some(Restore::Row(r)) => r.min(this.items.len().saturating_sub(1)),
                        Some(Restore::Path(p)) => this.items.iter().position(|i| matches!(&i.target, Target::Path { path, .. } if *path == p)).unwrap_or(0),
                        None => 0,
                    };
                    this.reveal = true;
                } else {
                    this.selected = this.selected.min(this.items.len().saturating_sub(1));
                }
                cx.notify();
                if let Some(how) = this.pending.take() {
                    this.activate(how, cx);
                }
                // Typed while the file index is still being built: look again until it is ready, so the files show up without
                // typing the query again (the first search after starting found nothing but the web line).
                if found.index_building {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                        let _ = this.update(cx, |this, cx| {
                            if this.generation == generation {
                                this.search_again(cx);
                            }
                        });
                    })
                    .detach();
                }
            });
        }));
    }

    /// Enter (`how` = Open), Ctrl+Enter (ShowInFolder), Shift+Enter (Preview).
    /// Takes a recent item (`Some(row)`) or all of them off the list and out of the memory ([`forget`]); the rows go at once.
    fn forget_recent(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        match row {
            Some(ix) => {
                let Some(item) = self.items.get(ix).filter(|i| i.section == Section::Recent) else { return };
                forget(Some(&item.target.key()));
                self.items.remove(ix);
            }
            None => {
                forget(None);
                self.items.retain(|i| i.section != Section::Recent);
            }
        }
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
        cx.notify();
    }

    /// Searching inside the selected file from now on (Ctrl+F): the box is emptied for the words.
    fn enter_inside(&mut self, cx: &mut Context<Self>) {
        let Some(Item { target: Target::Path { path, dir: false }, .. }) = self.items.get(self.selected) else { return };
        self.inside = Some(path.clone());
        self.next_query = Some(String::new());
        cx.notify();
    }

    fn leave_inside(&mut self, cx: &mut Context<Self>) {
        self.inside = None;
        self.next_query = Some(String::new());
        cx.notify();
    }

    /// → on a folder's row: what is in it is listed here, to walk on (the user: "right arrow goes into the folder").
    fn enter_folder(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(Item { target: Target::Path { path, dir: true }, .. }) = self.items.get(self.selected) else { return false };
        let path = path.clone();
        self.trail.push(Crumb { query: self.input.read(cx).value().to_string(), browse: self.browse.clone(), selected: self.selected });
        self.browse = Some(path);
        self.inside = None;
        self.restore = Some(Restore::Row(0));
        self.next_query = Some(String::new());
        cx.notify();
        true
    }

    /// ← while walking folders: back to where → was pressed (the search, or the folder before), its row selected again; with no
    /// way back (the search opened again in a folder), up to the folder that holds it.
    fn leave_folder(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(dir) = self.browse.clone() else { return false };
        match self.trail.pop() {
            Some(c) => {
                self.browse = c.browse;
                self.restore = Some(Restore::Row(c.selected));
                self.next_query = Some(c.query);
            }
            None => {
                self.browse = dir.parent().map(Path::to_path_buf);
                self.restore = Some(Restore::Path(dir));
                self.next_query = Some(String::new());
            }
        }
        cx.notify();
        true
    }

    /// What is kept for the next opening (`SAVED`).
    fn save(&self, cx: &App) {
        let saved = Saved {
            query: self.input.read(cx).value().to_string(),
            inside: self.inside.clone(),
            browse: self.browse.clone(),
            trail: self.trail.clone(),
            selected: self.selected,
        };
        if let Ok(mut s) = SAVED.lock() {
            *s = Some(saved);
        }
    }

    /// Opened again by the shortcut: back where it was left, the text selected (typing replaces it, an arrow or a click keeps it).
    fn restore_saved(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = SAVED.lock().ok().and_then(|s| s.clone()) else { return };
        if saved.query.is_empty() && saved.inside.is_none() && saved.browse.is_none() {
            return;
        }
        // (a file or folder that is gone since: the plain search)
        self.inside = saved.inside.filter(|p| p.is_file());
        self.browse = saved.browse.filter(|p| p.is_dir());
        self.trail = if self.browse.is_some() { saved.trail } else { Vec::new() };
        self.restore = Some(Restore::Row(saved.selected));
        self.select_next = true;
        self.next_query = Some(saved.query);
        cx.notify();
    }

    /// The chips under the box: the file searched inside, or "this folder" and "every drive" when opened from a folder's tab.
    fn chips(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chip = |id: &'static str, icon: L, label: String, on: bool| {
            h_flex()
                .id(id)
                .gap_1()
                .items_center()
                .px_2()
                .py(px(3.))
                .rounded(theme::RADIUS_SM)
                .border_1()
                .text_xs()
                .cursor_pointer()
                .when(on, |d| d.bg(p.selection).border_color(p.accent).text_color(p.text))
                .when(!on, |d| d.border_color(p.divider).text_color(p.text_secondary).hover(|s| s.bg(p.hover)))
                .child(Icon::new(icon).size(px(12.)))
                .child(label)
        };
        let row = h_flex().px_4().pb_2().gap_2().items_center();
        if let Some(file) = &self.inside {
            return Some(
                row.child(
                    chip("qs-inside", L::FileSearch, format!("{} {}", t!("İçinde:"), file_name(file)), true)
                        .child(Icon::new(L::X).size(px(11.)))
                        .on_click(cx.listener(|this, _, _, cx| this.leave_inside(cx))),
                )
                .child(div().text_xs().text_color(p.text_tertiary).child(t!("Boşken Backspace: geri")))
                .into_any_element(),
            );
        }
        // walking folders: the one listed, × or ← back out
        if let Some(dir) = &self.browse {
            return Some(
                row.child(
                    chip("qs-browse", L::Folder, file_name(dir), true)
                        .child(Icon::new(L::X).size(px(11.)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trail.clear();
                            this.browse = None;
                            this.next_query = Some(String::new());
                            cx.notify();
                        })),
                )
                .child(div().text_xs().text_color(p.text_tertiary).child(t!("←: geri")))
                .into_any_element(),
            );
        }
        // the scope typed first, said in words (`g `, `f `, `folder `, `.pdf `)
        let scope = crate::qs_more::scoped(self.input.read(cx).value().as_ref()).map(|(s, _)| s);
        let scope_chip = scope.as_ref().map(|s| {
            let (icon, label) = match s {
                crate::qs_more::Scope::Google => (L::Globe, t!("Google · öneriler").to_string()),
                crate::qs_more::Scope::YouTube => (L::Play, t!("YouTube · öneriler").to_string()),
                crate::qs_more::Scope::Files => (L::File, t!("Yalnızca dosyalar").to_string()),
                crate::qs_more::Scope::Folders => (L::Folder, t!("Yalnızca klasörler").to_string()),
                crate::qs_more::Scope::Ext(e) => (L::FileType, format!("{} .{e}", t!("Yalnızca"))),
            };
            // (Google and YouTube show their own logo in place of the picture)
            match s {
                crate::qs_more::Scope::Google | crate::qs_more::Scope::YouTube => h_flex()
                    .id("qs-scope")
                    .gap_1p5()
                    .items_center()
                    .pl_1()
                    .pr_2()
                    .py(px(3.))
                    .rounded(theme::RADIUS_SM)
                    .border_1()
                    .bg(p.selection)
                    .border_color(p.accent)
                    .text_xs()
                    .text_color(p.text)
                    .child(site_logo(s, 16.))
                    .child(label),
                _ => chip("qs-scope", icon, label, true),
            }
        });
        let Some(folder) = self.folder.as_ref().filter(|_| !matches!(scope, Some(crate::qs_more::Scope::Google | crate::qs_more::Scope::YouTube))) else {
            return scope_chip.map(|c| row.child(c).into_any_element());
        };
        let here = format!("{} \u{201c}{}\u{201d}", t!("Bu klasörde"), file_name(folder));
        Some(
            row.children(scope_chip).child(chip("qs-here", L::Folder, here, !self.whole).on_click(cx.listener(|this, _, _, cx| {
                this.whole = false;
                this.run_search(cx);
            })))
            .child(chip("qs-everywhere", L::HardDrive, t!("Tüm bilgisayarda").to_string(), self.whole).on_click(cx.listener(|this, _, _, cx| {
                this.whole = true;
                this.run_search(cx);
            })))
            .child(div().text_xs().text_color(p.text_tertiary).child(t!("Tab: değiştir")))
            .into_any_element(),
        )
    }

    fn activate(&mut self, how: How, cx: &mut Context<Self>) {
        if self.items_generation != self.generation {
            self.pending = Some(how);
            return;
        }
        let Some(item) = self.items.get(self.selected).cloned() else { return };
        let mut how = how;
        // Opened by typing in a list: Enter (or a click) takes that list to the file, selected, or into the folder; Ctrl+Enter
        // opens it instead.
        // (a place inside a file opens the document there, as everywhere: going to the file would lose the page)
        if let (Some(back), Target::Path { path, .. }) = (&self.back, &item.target) {
            match how {
                How::Open => {
                    let (view, win, path) = (back.view.clone(), back.window, path.clone());
                    let query = self.input.read(cx).value().to_string();
                    remember_for(&query, &item);
                    close_later(cx);
                    cx.defer(move |cx| {
                        let _ = win.update(cx, |_, window, cx| {
                            window.activate_window();
                            let _ = view.update(cx, |v, cx| v.go_and_select(&path, cx));
                        });
                    });
                    return;
                }
                How::ShowInFolder => how = How::Open,
                How::Preview => {}
            }
        }
        let engine = cx.global::<Settings>().web_search;
        match (&item.target, how) {
            (Target::App { id, name }, how) => {
                // an app that is open already: Enter goes to it (its window comes forward), Shift+Enter brings it to the screen the
                // search was used on (the user: "I go to the app, or the app comes to me"); one that is not open starts
                let app = rf_win::apps::App { id: id.clone(), name: name.clone() };
                let here = how == How::Preview;
                launch(move || match rf_win::apps::windows_of(&app).first() {
                    Some(&hwnd) if here => rf_win::apps::bring_here(hwnd),
                    Some(&hwnd) => rf_win::dock::launch::activate(hwnd),
                    None => {
                        if let Err(e) = rf_win::apps::launch(&app) {
                            log::warn!("quick search: start {}: {e:#}", app.name);
                            return;
                        }
                        // Shift+Enter on an app with no window open (Telegram closed to the tray): its window, once it is up, is brought
                        // here too, wherever the app opened it
                        if here {
                            for _ in 0..30 {
                                std::thread::sleep(std::time::Duration::from_millis(100));
                                if let Some(&hwnd) = rf_win::apps::windows_of(&app).first() {
                                    rf_win::apps::bring_here(hwnd);
                                    break;
                                }
                            }
                        }
                    }
                });
            }
            (Target::Path { path, .. }, How::ShowInFolder) => {
                let msg = format!("{}{}", crate::workspace::SELECT_HERE_PREFIX, path.display());
                cx.defer(move |cx| crate::workspace::route_ipc(msg, cx));
            }
            (Target::Path { path, .. }, How::Preview) => {
                rf_win::look::win::allow_any_foreground();
                crate::pindesk::show_quietly(path.clone());
            }
            (Target::Path { path, dir: true }, How::Open) => {
                // a folder opens in rustyfiles
                let msg = path.display().to_string();
                cx.defer(move |cx| crate::workspace::route_ipc(msg, cx));
            }
            (Target::Path { path, dir: false }, How::Open) => {
                // a file opens in PinDesk's quick viewer when PinDesk is installed, as a double click in a folder does (programs,
                // scripts and archives the usual way): quick, as the user asked
                rf_win::look::win::allow_any_foreground();
                if crate::pindesk::open_in_viewer(path) {
                    let query = self.input.read(cx).value().to_string();
                    remember_for(&query, &item);
                    close_later(cx);
                    return;
                }
                let p = path.clone();
                launch(move || {
                    if let Err(e) = rf_win::openrules::open(&p) {
                        log::warn!("quick search: open {}: {e:#}", p.display());
                    }
                });
            }
            (Target::Url { url }, _) => open_url(url.clone()),
            (Target::Web { query }, _) => open_url(web_url(engine, query)),
            (Target::Setting { launch: what, .. }, _) => {
                let what = what.clone();
                launch(move || {
                    if let Err(e) = crate::settings_rows::open(&what) {
                        log::warn!("quick search: a settings page could not be opened: {e:#}");
                    }
                });
            }
            (Target::Calc { result }, _) => cx.write_to_clipboard(ClipboardItem::new_string(result.clone())),
            (Target::Command { id }, _) => {
                // restart, shut down and sign out close programs: the first Enter asks, the second does it
                if crate::qs_more::needs_confirmation(id) && self.confirm.as_deref() != Some(id.as_str()) {
                    self.confirm = Some(id.clone());
                    cx.notify();
                    return;
                }
                let id = id.clone();
                launch(move || crate::qs_more::run_command(&id));
            }
            (Target::PinDesk { action, keep, .. }, _) => {
                // the launcher does it, and says what comes next: another query (a step of `p t`), a copy, a folder, or nothing
                let (action, keep) = (action.clone(), *keep);
                let work = cx.background_spawn(async move { crate::qs_more::pindesk_action(&action) });
                cx.spawn(async move |this, cx| {
                    let after = work.await;
                    let _ = this.update(cx, |this, cx| match after {
                        crate::qs_more::After::Query(q) => {
                            // (typed in at the next frame, which has the window the box needs)
                            this.next_query = Some(q);
                            cx.notify();
                        }
                        crate::qs_more::After::Copy(text) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            close_later(cx);
                        }
                        crate::qs_more::After::Folder(dir) => {
                            let msg = dir.display().to_string();
                            cx.defer(move |cx| crate::workspace::route_ipc(msg, cx));
                            close_later(cx);
                        }
                        crate::qs_more::After::Done => {
                            if keep {
                                this.run_search(cx);
                            } else {
                                close_later(cx);
                            }
                        }
                    });
                })
                .detach();
                return;
            }
            (Target::Inside { path, .. }, How::ShowInFolder) => {
                let msg = format!("{}{}", crate::workspace::SELECT_HERE_PREFIX, path.display());
                cx.defer(move |cx| crate::workspace::route_ipc(msg, cx));
            }
            (Target::Inside { path, page: Some(page), query, .. }, _) if crate::pindesk::installed_cached() => {
                // the page the words were found on: PinDesk's reader opens there with them marked
                rf_win::look::win::allow_any_foreground();
                crate::pindesk::send_quietly(rf_core::pindesk::open_file_at(path, *page, query));
            }
            (Target::Inside { path, line: None, query, .. }, _) if crate::pindesk::installed_cached() => {
                // a PDF, Word or PowerPoint document: PinDesk's reader opens it with the words in its search box
                rf_win::look::win::allow_any_foreground();
                crate::pindesk::send_quietly(rf_core::pindesk::open_file_searching(path, query));
            }
            (Target::Inside { path, .. }, _) => {
                let p = path.clone();
                launch(move || {
                    if let Err(e) = rf_win::openrules::open(&p) {
                        log::warn!("quick search: open {}: {e:#}", p.display());
                    }
                });
            }
        }
        // (an answer has nothing to preview: every way of choosing it copies and closes)
        if !matches!(how, How::Preview) || matches!(item.target, Target::Calc { .. } | Target::App { .. }) {
            let query = self.input.read(cx).value().to_string();
            remember_for(&query, &item);
            close_later(cx);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Open,
    ShowInFolder,
    Preview,
}

fn open_url(url: String) {
    launch(move || {
        if let Err(e) = rf_win::shell::open(Path::new(&url)) {
            log::warn!("quick search: open url: {e:#}");
        }
    });
}

/// Whether the search window stays after losing the foreground: it has it again (`front`, the window in front after the wait, is
/// itself). No window in front at all after the wait closes it too: a search without the keyboard is no use.
fn stays_open(me: isize, front: isize) -> bool {
    front == me && me != 0
}

/// The class and the program of a window, for the log: "Chrome_WidgetWin_1 of chrome.exe".
fn window_owner(hwnd: isize) -> String {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};
    if hwnd == 0 {
        return "no window".into();
    }
    let h = HWND(hwnd as *mut _);
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
    let class = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    let exe = rf_win::switcher::source::exe_of(pid).and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_else(|| format!("pid {pid}"));
    format!("{class} of {exe}")
}

fn close_later<T>(cx: &mut Context<T>) {
    cx.defer(close);
}

pub(crate) fn section_title(s: Section) -> &'static str {
    match s {
        Section::Recent => t!("Son kullanılanlar"),
        Section::Best => t!("En iyi eşleşme"),
        Section::Apps => t!("Uygulamalar"),
        Section::Files => t!("Dosyalar"),
        Section::Folders => t!("Klasörler"),
        Section::Documents => t!("Belgeler"),
        Section::Settings => t!("Ayarlar"),
        Section::Bookmarks => t!("Yer imleri"),
        Section::Web => t!("Web"),
        Section::Commands => t!("Sistem"),
        Section::PinDesk => "PinDesk",
        Section::Inside => t!("Dosyanın içinde"),
        // (no header: see `render`)
        Section::Calc => "",
    }
}

impl QuickSearch {
    fn icon(&self, item: &Item, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let img = match &item.target {
            Target::App { id, name } => {
                let parsing = rf_win::apps::App { id: id.clone(), name: name.clone() }.parsing();
                self.images.update(cx, |c, cx| c.shell_icon(&parsing, crate::image_cache::ICON_PX, cx))
            }
            Target::Path { path, dir } => {
                let name = file_name(path);
                let e = rf_core::Entry::new(&name, if *dir { rf_core::EntryKind::Dir } else { rf_core::EntryKind::File }, 0, 0, 0, 0);
                let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
                self.images.update(cx, |c, cx| c.icon(&parent, &e, cx))
            }
            _ => None,
        };
        let fallback = match &item.target {
            Target::App { .. } => L::AppWindow,
            Target::Path { dir: true, .. } => L::Folder,
            Target::Path { .. } => L::File,
            Target::Url { .. } => L::Globe,
            Target::Web { .. } => L::Search,
            Target::Setting { .. } => L::Settings,
            Target::Calc { .. } => L::Copy,
            Target::Command { id } => match id.as_str() {
                "lock" => L::Lock,
                "sleep" | "hibernate" => L::Moon,
                "signout" => L::LogOut,
                "restart" => L::RotateCw,
                "recycle" => L::Trash,
                _ => L::Power,
            },
            Target::PinDesk { .. } => L::Pin,
            Target::Inside { line: Some(_), .. } => L::TextSearch,
            Target::Inside { .. } => L::FileSearch,
        };
        // a search on Google or YouTube shows the site's logo
        if let Target::Url { url } = &item.target
            && let Some(site) = crate::qs_more::site_of(url)
        {
            return div().size(px(28.)).flex_shrink_0().flex().items_center().justify_center().child(site_logo(&site, 22.)).into_any_element();
        }
        // PinDesk's results bring their own picture: a Segoe Fluent Icons glyph, or an image file (Flow's `glyph` and `icoPath`)
        if let Target::PinDesk { icon, .. } = &item.target {
            let pic = div().size(px(28.)).flex_shrink_0().flex().items_center().justify_center();
            if let Some(g) = icon.strip_prefix("glyph:") {
                return pic.child(div().font_family("Segoe Fluent Icons").text_size(px(20.)).text_color(p.text_secondary).child(g.to_string())).into_any_element();
            }
            if !icon.is_empty() {
                return pic.child(gpui_kit::img(PathBuf::from(icon)).size(px(24.)).object_fit(ObjectFit::Contain)).into_any_element();
            }
        }
        div()
            .size(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .map(|d| match img {
                Some(i) => d.child(img_el(i)).into_any_element(),
                None => d.child(Icon::new(fallback).size(px(20.)).text_color(p.text_secondary)).into_any_element(),
            })
    }
}

fn img_el(i: Arc<RenderImage>) -> impl IntoElement {
    gpui_kit::img(i).size(px(28.)).object_fit(ObjectFit::Contain)
}

impl Render for QuickSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(q) = self.next_query.take() {
            let select = std::mem::take(&mut self.select_next);
            self.input.update(cx, |s, cx| {
                s.set_value(q, window, cx);
                if select {
                    s.select_all(window, cx);
                }
            });
            self.run_search(cx);
        }
        let p = Palette::for_window(window);
        let n = self.items.len();
        let mut list = v_flex().px_2().pb_2();
        let mut last: Option<Section> = None;
        let items = self.items.clone();
        // the selected row's place among the list's children (section headers in between)
        let mut child = 0;
        let mut selected_child = 0;
        for (ix, item) in items.iter().enumerate() {
            if last != Some(item.section) {
                last = Some(item.section);
                if item.section == Section::Recent {
                    // "Temizle": the recent list and what was typed are forgotten (issue 1230)
                    list = list.child(
                        h_flex()
                            .px_2()
                            .pt_2()
                            .pb_1()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child(div().flex_1().child(section_title(item.section)))
                            .child(
                                div()
                                    .id("qs-forget-all")
                                    .px_1()
                                    .rounded(theme::RADIUS_SM)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover).text_color(p.text))
                                    .child(t!("Temizle"))
                                    .on_click(cx.listener(|this, _, _, cx| this.forget_recent(None, cx))),
                            ),
                    );
                    child += 1;
                } else if item.section != Section::Calc {
                    list = list.child(div().px_2().pt_2().pb_1().text_xs().text_color(p.text_tertiary).child(section_title(item.section)));
                    child += 1;
                }
            }
            if ix == self.selected {
                selected_child = child;
            }
            child += 1;
            let sel = ix == self.selected;
            let title: SharedString = match &item.target {
                Target::Web { query } => format!("\u{201c}{query}\u{201d} {}", t!("için webde ara")).into(),
                _ => item.title.clone().into(),
            };
            let hint = if sel {
                match &item.target {
                    Target::Path { dir: false, .. } if self.back.is_some() => t!("Enter: seç · Ctrl+F: içinde ara"),
                    Target::Path { dir: false, .. } => t!("Ctrl+F: içinde ara"),
                    Target::Path { .. } if self.back.is_some() => t!("Enter: klasöre gir"),
                    Target::Path { .. } => t!("→: içine gir · Ctrl+Enter: klasörde göster"),
                    Target::App { .. } => t!("Enter: uygulamaya git · Shift+Enter: buraya getir"),
                    _ => "Enter",
                }
            } else {
                ""
            };
            let icon = self.icon(item, &p, cx);
            let recent = item.section == Section::Recent;
            let drag_path = match &item.target {
                Target::Path { path, .. } | Target::Inside { path, .. } => Some(path.clone()),
                _ => None,
            };
            list = list.child(
                h_flex()
                    .id(("qs", ix))
                    .group("qs-row")
                    .relative()
                    .h(px(ROW_H))
                    .px_2()
                    .gap_3()
                    .items_center()
                    .rounded(theme::RADIUS_SM)
                    .when(sel, |d| d.bg(p.selection).child(theme::selection_pill(&p)))
                    .when(!sel, |d| d.hover(|s| s.bg(p.hover)))
                    .child(icon)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(match &item.target {
                                // a place found inside a file: the words searched for stand out in their context
                                Target::Inside { query, .. } => match crate::qs_more::match_range(&title, query) {
                                    Some(r) => StyledText::new(title.clone())
                                        .with_highlights(vec![(r, HighlightStyle { font_weight: Some(FontWeight::BOLD), color: Some(p.accent), ..Default::default() })])
                                        .into_any_element(),
                                    None => title.clone().into_any_element(),
                                },
                                _ => title.clone().into_any_element(),
                            }))
                            .map(|d| {
                                // the command waiting for its second Enter says so on its own row
                                let asking = matches!(&item.target, Target::Command { id } if self.confirm.as_deref() == Some(id.as_str()));
                                if asking {
                                    d.child(div().text_xs().text_color(p.accent).truncate().child(t!("Emin misiniz? Onaylamak için Enter'a yeniden basın")))
                                } else {
                                    d.when(!item.detail.is_empty(), |d| d.child(div().text_xs().text_color(p.text_tertiary).truncate().child(item.detail.clone())))
                                }
                            }),
                    )
                    .when(!hint.is_empty(), |d| d.child(div().flex_shrink_0().text_xs().text_color(p.text_tertiary).child(hint)))
                    // a recent item can be taken off the list: its × under the pointer, Shift+Delete on the selected row (issue 1230)
                    .when(recent, |d| {
                        d.child(
                            div()
                                .id(("qs-forget", ix))
                                .flex_shrink_0()
                                .p_1()
                                .rounded(theme::RADIUS_SM)
                                .when(!sel, |d| d.opacity(0.).group_hover("qs-row", |s| s.opacity(1.)))
                                .hover(|s| s.bg(p.hover))
                                .child(Icon::new(L::X).size(px(12.)).text_color(p.text_secondary))
                                .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Listeden kaldır (Shift+Delete)")).build(w, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.forget_recent(Some(ix), cx);
                                })),
                        )
                    })
                    // a file or folder is dragged out of the list, onto a chat (WhatsApp, Telegram), a mail or a folder
                    .when_some(drag_path, |d, path| {
                        d.on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                            this.press = Some((ix, ev.position));
                            this.dragged = false;
                        }))
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            let Some((at, from)) = this.press else { return };
                            if at != ix || ev.pressed_button != Some(MouseButton::Left) {
                                return;
                            }
                            let d = ev.position - from;
                            if f32::from(d.x).abs() < DRAG_PX && f32::from(d.y).abs() < DRAG_PX {
                                return;
                            }
                            this.press = None;
                            this.dragged = true;
                            this.selected = ix;
                            cx.notify();
                            crate::ops::drag_paths_out(vec![path.clone()]);
                        }))
                    })
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        this.press = None;
                        if std::mem::take(&mut this.dragged) {
                            return;
                        }
                        this.selected = ix;
                        let m = ev.modifiers();
                        this.activate(if m.control { How::ShowInFolder } else if m.shift { How::Preview } else { How::Open }, cx);
                    })),
            );
        }
        let on_answer = matches!(self.items.get(self.selected), Some(Item { target: Target::Calc { .. }, .. }));
        let inside_mode = self.inside.is_some();
        let chips = self.chips(&p, cx);
        let back = self.back.is_some();
        let width = WIDTH;
        let vh = window.viewport_size().height;
        let max_h = self.max_h;
        // what is left for the list under the search box, the notes and the key hints
        let notes = if self.index_building || self.index_off { 26. } else { 0. };
        let list_max = (max_h - 61. - 31. - notes).max(ROW_H * 2.);
        if std::mem::take(&mut self.reveal) {
            self.scroll.scroll_to_item(selected_child);
        }
        // over glass a wash, or the plain fill until the glass runs (never a see-through window with nothing behind it)
        let fill = self.glass.as_ref().map(|g| crate::glass_watch::panel_fill(p.dark, g.fallback())).or_else(|| crate::theme::popup_fill(&p)).or_else(|| crate::theme::cleartype_popup_fill(&p));
        v_flex()
            .size_full()
            .when_some(fill, |d, f| d.bg(f))
            .text_color(p.text)
            .capture_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                let m = &ev.keystroke.modifiers;
                match ev.keystroke.key.as_str() {
                    "down" if n > 0 => {
                        this.selected = (this.selected + 1) % n;
                        this.confirm = None;
                        this.reveal = true;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "up" if n > 0 => {
                        this.selected = (this.selected + n - 1) % n;
                        this.confirm = None;
                        this.reveal = true;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "delete" if m.shift && this.items.get(this.selected).is_some_and(|i| i.section == Section::Recent) => {
                        cx.stop_propagation();
                        let ix = this.selected;
                        this.forget_recent(Some(ix), cx);
                    }
                    // Tab: this folder ⇄ every drive (only when opened from a folder's tab)
                    "tab" if this.folder.is_some() && this.inside.is_none() => {
                        cx.stop_propagation();
                        this.whole = !this.whole;
                        this.run_search(cx);
                    }
                    // Ctrl+F on a file's row: search inside it
                    "f" if m.control && !m.shift && !m.alt => {
                        cx.stop_propagation();
                        this.enter_inside(cx);
                    }
                    // Backspace in an empty box leaves the file
                    "backspace" if this.inside.is_some() && this.input.read(cx).value().is_empty() => {
                        cx.stop_propagation();
                        this.leave_inside(cx);
                    }
                    // → on a folder's row (the caret at the end of the text, where → has nothing to do in it) goes into the folder;
                    // ← while walking folders (the caret at the start, or nothing typed) comes back out
                    "right" if !m.shift && !m.control && {
                        let s = this.input.read(cx);
                        s.cursor() >= s.value().len()
                    } && this.enter_folder(cx) => {
                        cx.stop_propagation();
                    }
                    "left" if !m.shift && !m.control && this.browse.is_some() && this.input.read(cx).cursor() == 0 && this.leave_folder(cx) => {
                        cx.stop_propagation();
                    }
                    "backspace" if this.browse.is_some() && this.input.read(cx).value().is_empty() && this.leave_folder(cx) => {
                        cx.stop_propagation();
                    }
                    "enter" => {
                        cx.stop_propagation();
                        this.activate(if m.control { How::ShowInFolder } else if m.shift { How::Preview } else { How::Open }, cx);
                    }
                    "escape" => {
                        cx.stop_propagation();
                        close_later(cx);
                    }
                    _ => {}
                }
            }))
            .child(
                div().relative().w_full().child(
                    v_flex()
                        .w_full()
                        .child(
                            h_flex()
                                .h(px(60.))
                                .px_4()
                                .gap_3()
                                .items_center()
                                .child(Icon::new(L::Search).size(px(20.)).text_color(p.text_secondary))
                                .child(div().flex_1().text_lg().child(crate::text_menu::input(&self.input).appearance(false))),
                        )
                        .children(chips)
                        .when(n > 0 || self.index_building, |d| d.child(div().h(px(1.)).w_full().bg(p.divider)))
                        .when(self.index_building, |d| {
                            d.child(div().px_4().pt_2().text_xs().text_color(p.text_tertiary).child(t!("Dosya dizini hazırlanıyor: bazı dosyalar henüz çıkmayabilir")))
                        })
                        .when(self.index_off && n > 0, |d| {
                            d.child(div().px_4().pt_2().text_xs().text_color(p.text_tertiary).child(t!("Dosya araması kapalı: Ayarlar'da ad dizinini açın")))
                        })
                        .child(div().id("qs-list").max_h(px(list_max)).overflow_y_scroll().track_scroll(&self.scroll).child(list))
                        .when(n > 0, |d| {
                            d.child(
                                h_flex()
                                    .h(px(30.))
                                    .px_4()
                                    .gap_4()
                                    .items_center()
                                    .border_t_1()
                                    .border_color(p.divider)
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .when(!on_answer && !back && !inside_mode, |d| d.child(t!("Enter: aç")).child(t!("Ctrl+Enter: klasörde göster")).child(t!("Shift+Enter: önizle")))
                                    .when(!on_answer && back && !inside_mode, |d| d.child(t!("Enter: konumuna git ve seç")).child(t!("Ctrl+Enter: aç")).child(t!("Shift+Enter: önizle")))
                                    .when(!on_answer && inside_mode, |d| d.child(t!("Enter: o sayfada aç")).child(t!("Ctrl+Enter: klasörde göster")))
                                    .when(on_answer, |d| d.child(format!("Enter: {}", t!("Panoya kopyala"))))
                                    .child(t!("Esc: kapat")),
                            )
                        }),
                )
                // the window follows the content's height
                .child(
                    canvas(
                        move |b, window, _| {
                            let h = b.size.height.ceil().min(px(max_h));
                            if (f32::from(h) - f32::from(vh)).abs() > 1. {
                                window.on_next_frame(move |w, _| w.resize(size(px(width), h)));
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    // (not `super::*`: gpui's own `test` attribute would come with it)
    use super::{Bookmark, WebSearch, fold, parse_bookmarks, score, score_with, web_url};

    #[test]
    fn forgetting_one_item_takes_its_use_and_its_choices_and_nothing_else() {
        use super::{Pick, Picks, Target, Use, forget_in};
        use std::collections::HashMap;
        let used = |id: &str| Use { count: 3, last: 1, title: id.into(), detail: String::new(), target: Target::App { id: id.into(), name: id.into() } };
        let mut map: HashMap<String, Use> = [("app:a".to_string(), used("a")), ("app:b".to_string(), used("b"))].into_iter().collect();
        let pick = Pick { count: 1, last: 1 };
        let mut picks: Picks = HashMap::new();
        picks.entry("ph".into()).or_default().insert("app:a".into(), pick);
        picks.entry("ph".into()).or_default().insert("app:b".into(), pick);
        picks.entry("x".into()).or_default().insert("app:a".into(), pick);
        forget_in(&mut map, &mut picks, Some("app:a"));
        assert!(!map.contains_key("app:a") && map.contains_key("app:b"));
        assert!(!picks.contains_key("x"), "a query left with no choice goes");
        assert_eq!(picks["ph"].keys().collect::<Vec<_>>(), ["app:b"]);
        forget_in(&mut map, &mut picks, None);
        assert!(map.is_empty() && picks.is_empty());
    }

    #[test]
    fn folding_and_scores() {
        assert_eq!(fold("Şarkılar İçin"), "sarkilar icin");
        assert_eq!(fold("Página de José Muñoz"), "pagina de jose munoz");
        // whole > start > word start > anywhere > initials
        let whole = score("Chrome", "chrome").unwrap();
        let start = score("Chrome Remote Desktop", "chrome").unwrap();
        let word = score("Google Chrome", "chrome").unwrap();
        let inside = score("Mychromeapp", "chrome").unwrap();
        let initials = score_with("Visual Studio Code", "vsc", true).unwrap();
        assert_eq!(score("Visual Studio Code", "vsc"), None);
        assert!(whole > start && start > word && word > inside && inside > initials, "{whole} {start} {word} {inside} {initials}");
        assert_eq!(score("Notepad", "xyz"), None);
        assert!(score("Şarkı listesi", "sarki").is_some());
    }

    #[test]
    fn bookmarks_from_browser_json() {
        let json = br#"{"checksum":"x","roots":{"bookmark_bar":{"type":"folder","name":"Bar","children":[
            {"type":"url","name":"GitHub","url":"https://github.com/"},
            {"type":"folder","name":"Dev","children":[{"type":"url","name":"","url":"https://docs.rs/"}]},
            {"type":"url","name":"Bookmarklet","url":"javascript:alert(1)"}]},
            "other":{"type":"folder","children":[]},"synced":{"type":"folder","children":[]}},"version":1}"#;
        let b = parse_bookmarks(json);
        assert_eq!(b, vec![Bookmark { name: "GitHub".into(), url: "https://github.com/".into() }, Bookmark { name: "https://docs.rs/".into(), url: "https://docs.rs/".into() }]);
    }

    #[test]
    fn web_search_urls() {
        assert_eq!(web_url(WebSearch::Google, "rust gpui"), "https://www.google.com/search?q=rust+gpui");
        assert_eq!(web_url(WebSearch::DuckDuckGo, "ç&="), "https://duckduckgo.com/?q=%C3%A7%26%3D");
    }
}

#[cfg(test)]
mod pick_tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::{BEST_MIN, Item, MAX_PICK_QUERIES, MAX_PICKS_PER_QUERY, Pick, Picks, Section, Target, best_key, merge_with, note_pick, parse_picks, pick_points, pick_query, pick_weights, score_with};

    const DAY: u64 = 86_400;
    const NOW: u64 = 1_800_000_000;

    fn app(name: &str, score: i32) -> Item {
        Item { target: Target::App { id: format!("id-{name}"), name: name.into() }, title: name.into(), detail: String::new(), section: Section::Apps, score }
    }
    fn file(path: &str, score: i32) -> Item {
        Item { target: Target::Path { path: PathBuf::from(path), dir: false }, title: path.into(), detail: String::new(), section: Section::Files, score }
    }
    fn web(q: &str) -> Item {
        Item { target: Target::Web { query: q.into() }, title: q.into(), detail: String::new(), section: Section::Web, score: 0 }
    }

    #[test]
    fn a_choice_is_kept_under_the_letters_it_was_made_with_folded_like_the_matching() {
        let mut p = Picks::new();
        assert!(note_pick(&mut p, "  PH ", "app:photoshop", NOW));
        assert!(note_pick(&mut p, "ph", "app:photoshop", NOW + 5));
        assert!(note_pick(&mut p, "Şarkı", "path:c:\\sarki.mp3", NOW));
        assert!(!note_pick(&mut p, "   ", "app:x", NOW), "nothing typed: nothing to learn");
        assert_eq!(p.len(), 2);
        assert_eq!(p["ph"]["app:photoshop"], Pick { count: 2, last: NOW + 5 });
        assert!(p.contains_key("sarki"));
        assert_eq!(pick_query(&"x".repeat(200)).chars().count(), 48, "a sentence is not a habit");
    }

    #[test]
    fn one_choice_puts_the_chosen_app_above_a_better_match_by_name() {
        // "ph": Phone Link begins with it, Photoshop only has a word that does
        let (phone, shop) = (score_with("Phone Link", "ph", true).unwrap(), score_with("Adobe Photoshop 2026", "ph", true).unwrap());
        assert!(phone > shop);
        let mut p = Picks::new();
        note_pick(&mut p, "ph", "app:shop", NOW);
        let w = pick_weights(&p, "ph", NOW);
        assert!(shop + pick_points(w["app:shop"]) > phone, "one choice is enough");
        assert_eq!(pick_points(0.0), 0);
        assert!(pick_points(1.0) >= 270);
        assert_eq!(pick_points(1_000.0), 800, "never more than a whole step of the matching and a half");
    }

    #[test]
    fn a_choice_counts_in_full_for_its_own_letters_less_for_shorter_or_longer_ones_and_not_for_others() {
        let mut p = Picks::new();
        note_pick(&mut p, "pho", "app:shop", NOW);
        let at = |q: &str| pick_weights(&p, q, NOW).get("app:shop").copied().unwrap_or(0.0);
        assert!((at("pho") - 1.0).abs() < 1e-9);
        assert!((at("ph") - 0.6).abs() < 1e-9, "typed more then, less now");
        assert!((at("p") - 0.6).abs() < 1e-9);
        assert!((at("photo") - 0.4).abs() < 1e-9, "typed less then, more now");
        assert_eq!(at("x"), 0.0);
        assert_eq!(at("hop"), 0.0, "not the same beginning");
        assert!(pick_weights(&p, "", NOW).is_empty(), "no query: nothing");
    }

    #[test]
    fn choices_add_up_and_fade_without_use() {
        let mut p = Picks::new();
        for i in 0..3 {
            note_pick(&mut p, "ra", "path:c:\\rapor.xlsx", NOW + i);
        }
        let w = |now: u64| pick_weights(&p, "ra", now)["path:c:\\rapor.xlsx"];
        assert!((w(NOW + 2) - 3.0).abs() < 1e-3);
        assert!((w(NOW + 60 * DAY) - 1.5).abs() < 0.01, "half after two months");
        assert!(w(NOW + 120 * DAY) >= BEST_MIN, "three choices are remembered for a season");
        assert!(w(NOW + 365 * DAY) < BEST_MIN, "and not for ever");
    }

    #[test]
    fn the_item_the_picks_speak_for_most_becomes_the_first_row_whatever_its_kind() {
        let local = vec![app("Rapor Aracı", 840), app("Radyo", 830), web("ra")];
        let files = vec![file("C:\\rapor.xlsx", 700), file("C:\\raf.txt", 650)];
        // nothing learned: the sections in their order, as before
        let plain = merge_with(&HashMap::new(), local.clone(), files.clone());
        assert_eq!(plain.iter().map(|i| i.section).collect::<Vec<_>>(), [Section::Apps, Section::Apps, Section::Files, Section::Files, Section::Web]);
        // the file was opened for these letters: it is the first row, under a heading of its own, and the rest keeps its order
        let mut p = Picks::new();
        note_pick(&mut p, "ra", "path:c:\\rapor.xlsx", NOW);
        let got = merge_with(&pick_weights(&p, "ra", NOW), local.clone(), files.clone());
        assert_eq!((got[0].title.as_str(), got[0].section), ("C:\\rapor.xlsx", Section::Best));
        assert_eq!(got.iter().skip(1).map(|i| i.title.as_str()).collect::<Vec<_>>(), ["Rapor Aracı", "Radyo", "C:\\raf.txt", "ra"]);
        // an app chosen more often for the same letters is the best match instead; there is only ever one
        note_pick(&mut p, "ra", "app:id-Radyo", NOW);
        note_pick(&mut p, "ra", "app:id-Radyo", NOW);
        let got = merge_with(&pick_weights(&p, "ra", NOW), local.clone(), files.clone());
        assert_eq!((got[0].title.as_str(), got[0].section), ("Radyo", Section::Best));
        assert_eq!(got.iter().filter(|i| i.section == Section::Best).count(), 1);
        assert_eq!(got.len(), 5, "nothing is lost and nothing shown twice");
        // a weak hint is not a best match (one choice for a single letter, long ago), and what is not among the rows cannot be one
        let mut weak = Picks::new();
        note_pick(&mut weak, "r", "app:id-Radyo", NOW - 200 * DAY);
        assert!(merge_with(&pick_weights(&weak, "ra", NOW), local.clone(), files.clone()).iter().all(|i| i.section != Section::Best));
        let mut gone = Picks::new();
        note_pick(&mut gone, "ra", "app:id-Silinmiş", NOW);
        assert!(merge_with(&pick_weights(&gone, "ra", NOW), local, files).iter().all(|i| i.section != Section::Best));
    }

    #[test]
    fn the_web_search_is_never_the_best_match() {
        let mut w = HashMap::new();
        w.insert("web:ra".to_string(), 9.0);
        let got = merge_with(&w, vec![app("Radyo", 830), web("ra")], Vec::new());
        assert!(got.iter().all(|i| i.section != Section::Best));
    }

    #[test]
    fn the_best_key_is_the_heaviest_from_the_threshold_on() {
        let mut w = HashMap::new();
        assert_eq!(best_key(&w), None);
        w.insert("app:a".to_string(), BEST_MIN - 0.01);
        assert_eq!(best_key(&w), None);
        w.insert("path:c:\\x".to_string(), 2.0);
        w.insert("app:b".to_string(), 1.0);
        assert_eq!(best_key(&w).map(String::as_str), Some("path:c:\\x"));
    }

    #[test]
    fn the_list_of_choices_stays_small() {
        let mut p = Picks::new();
        for i in 0..20u64 {
            note_pick(&mut p, "a", &format!("app:{i}"), NOW + i);
        }
        assert_eq!(p["a"].len(), MAX_PICKS_PER_QUERY);
        assert!(p["a"].contains_key("app:19"), "the newest choice stays");
        for i in 0..(MAX_PICK_QUERIES as u64 + 50) {
            note_pick(&mut p, &format!("q{i}"), "app:x", NOW + 100 + i);
        }
        assert!(p.len() <= MAX_PICK_QUERIES);
        assert!(p.contains_key(&format!("q{}", MAX_PICK_QUERIES + 49)), "the newest query stays");
        assert!(!p.contains_key("a"), "the oldest went");
    }

    #[test]
    fn a_picks_file_is_read_entry_by_entry_and_comes_back_as_it_was_written() {
        let mut p = Picks::new();
        note_pick(&mut p, "ph", "app:shop", NOW);
        assert_eq!(parse_picks(&serde_json::to_vec(&p).unwrap()), p);
        // an entry of another shape does not cost the others; rubbish is an empty list
        let mixed = br#"{"ph":{"app:shop":{"count":2,"last":5}},"x":"not a map","y":{"k":{"count":"many"}}}"#;
        let got = parse_picks(mixed);
        assert_eq!(got.len(), 1);
        assert_eq!(got["ph"]["app:shop"], Pick { count: 2, last: 5 });
        assert!(parse_picks(b"not json").is_empty());
    }
}

#[cfg(test)]
mod installed_tests {
    #[test]
    fn the_search_stays_only_when_the_foreground_came_back_to_it() {
        assert!(super::stays_open(42, 42));
        assert!(!super::stays_open(42, 7), "another window took it");
        assert!(!super::stays_open(42, 0), "nobody has it after the wait");
        assert!(!super::stays_open(0, 0));
    }

    use super::still_installed;

    #[test]
    fn an_app_that_is_gone_is_not_offered_again() {
        let app = |id: &str| rf_win::apps::App { id: id.into(), name: String::new() };
        let list = vec![app(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Image-Line\FL Studio 2026\FL64.exe")];
        assert!(!still_installed(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Image-Line\FL Studio 2025\FL64.exe", &list));
        assert!(still_installed(r"{6d809377-6af0-444b-8957-a3773f02200e}\Image-Line\FL Studio 2026\FL64.exe", &list), "letters' case does not matter");
        assert!(still_installed("anything", &[]), "no list yet: nothing is taken away");
    }
}
