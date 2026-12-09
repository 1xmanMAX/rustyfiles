//! Installed apps, as Windows' "All apps" lists them (the AppsFolder: classic programs and Store
//! apps alike), for the quick search: name, an id to start it with, and its icon.
//!
//! Blocks (shell enumeration, a few hundred ms): call from a worker thread.

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING};
use windows::core::PCWSTR;

use crate::shell::ensure_com;
use crate::wide::wide;

const APPS_FOLDER: &str = "shell:AppsFolder";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// The app's id in the AppsFolder (a Store app's AUMID, or a program's path / id).
    pub id: String,
}

impl App {
    /// What the shell takes to start it, or to draw its icon.
    pub fn parsing(&self) -> String {
        format!("{APPS_FOLDER}\\{}", self.id)
    }
}

fn display(item: &IShellItem, sigdn: SIGDN) -> Option<String> {
    unsafe {
        let p = item.GetDisplayName(sigdn).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Entries of "All apps" that are documents or web links (a readme, a help file, a vendor's
/// web page), not something to start.
fn is_document(id: &str) -> bool {
    let l = id.to_ascii_lowercase();
    [".url", ".chm", ".pdf", ".txt", ".html", ".htm", ".rtf", ".doc", ".docx", ".hlp", ".ini", ".log"].iter().any(|e| l.ends_with(e))
        || l.starts_with("http://")
        || l.starts_with("https://")
}

/// An "Uninstall X" shortcut: nothing to start from a search.
fn is_uninstaller(name: &str) -> bool {
    let l = name.to_lowercase();
    l.starts_with("uninstall") || l.contains("kaldır") || l.ends_with(" uninstall") || l.ends_with(" uninstaller")
}

/// Everything in "All apps", sorted by name.
pub fn list() -> anyhow::Result<Vec<App>> {
    ensure_com();
    let w = wide(APPS_FOLDER);
    let folder: IShellItem = unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None)? };
    let en: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems)? };
    let mut apps = Vec::new();
    loop {
        let mut buf: [Option<IShellItem>; 64] = std::array::from_fn(|_| None);
        let mut got = 0u32;
        let _ = unsafe { en.Next(&mut buf, Some(&mut got)) };
        for item in buf.iter().take(got as usize).flatten() {
            let (Some(id), Some(name)) = (display(item, SIGDN_PARENTRELATIVEPARSING), display(item, SIGDN_NORMALDISPLAY)) else { continue };
            if !is_document(&id) && !is_uninstaller(&name) && !name.trim().is_empty() {
                apps.push(App { name, id });
            }
        }
        if got < 64 {
            break;
        }
    }
    // the same program from the all-users and the per-user Start menu: one row
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.dedup_by(|a, b| a.name.to_lowercase() == b.name.to_lowercase());
    Ok(apps)
}

/// Starts `app`: through the shell's own "open" of its All-apps entry, and when the shell refuses, by ourselves.
///
/// With no Explorer running the shell answers that "open" with "class not registered" (0x80040154; seen while it
/// ran on our dock alone: every entry of Start said it could not be started). The entry still tells what is behind it, so then the
/// program or shortcut is started as a file, and a packaged app through its activation.
pub fn launch(app: &App) -> anyhow::Result<()> {
    let first = match crate::shellfolder::open(&app.parsing()) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    match launch_directly(app) {
        Ok(()) => {
            log::info!("apps: the shell did not start {:?} ({first}); started directly", app.name);
            Ok(())
        }
        Err(second) => Err(anyhow::anyhow!("{first}; directly: {second}")),
    }
}

/// What is tried for an entry: its shortcut, the program with its arguments, or the packaged app's activation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Direct {
    /// The Start-menu shortcut of the entry, run by the shell's "open" of a file path (its arguments, start folder, show state and
    /// AppUserModelID come along). See `apps_direct` for how it is found.
    Shortcut(std::path::PathBuf),
    /// The program the entry points at, with the arguments the entry carries and its own folder as the start folder.
    File { path: std::path::PathBuf, args: String },
    Packaged(String),
    Nothing,
}

/// The pure choice: the entry's shortcut wins (nothing is lost); else the program it names, with the arguments the entry carries;
/// else an id of the form `family!app` is a packaged app.
pub fn direct_way(id: &str, target: Option<std::path::PathBuf>, args: Option<String>, shortcut: Option<std::path::PathBuf>) -> Direct {
    if let Some(s) = shortcut.filter(|s| !s.as_os_str().is_empty()) {
        return Direct::Shortcut(s);
    }
    match target {
        Some(t) if !t.as_os_str().is_empty() => Direct::File { path: t, args: args.unwrap_or_default() },
        _ if id.contains('!') => Direct::Packaged(id.to_string()),
        _ => Direct::Nothing,
    }
}

/// The decision for an entry, from what the shell says about it (shell thread).
#[doc(hidden)]
pub fn direct_way_of(app: &App) -> Direct {
    let parsing = app.parsing();
    let target = crate::dock::startapps::target_of(&parsing);
    let args = crate::apps_direct::arguments_of(&parsing);
    let shortcut = target.as_deref().and_then(|t| crate::apps_direct::find_shortcut(&app.name, t));
    direct_way(&app.id, target, args, shortcut)
}

/// For the probe example: the direct way alone.
#[doc(hidden)]
pub fn launch_directly_for_probe(app: &App) -> anyhow::Result<()> {
    launch_directly(app)
}

fn launch_directly(app: &App) -> anyhow::Result<()> {
    use crate::dock::model::Launch;
    match direct_way_of(app) {
        Direct::Shortcut(lnk) => crate::dock::launch::start(&Launch::Link(lnk)),
        Direct::File { path, args } => crate::dock::launch::start(&Launch::Exe { path, args }),
        Direct::Packaged(id) => crate::activate::packaged(&id, ""),
        Direct::Nothing => anyhow::bail!("the entry names no file and is not a packaged app"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_started_when_the_shell_refuses() {
        use std::path::PathBuf;
        let exe = || PathBuf::from(r"C:\Program Files\Notepad++\notepad++.exe");
        let id = r"{6D809377-6AF0-444B-8957-A3773F02200E}\Notepad++\notepad++.exe";
        // the entry's shortcut wins over its target: the start folder, the show state and the identity come with it
        assert_eq!(direct_way(id, Some(exe()), Some("-multiInst".into()), Some(PathBuf::from(r"C:\x\Notepad++.lnk"))), Direct::Shortcut(PathBuf::from(r"C:\x\Notepad++.lnk")));
        // no shortcut found: the program, with the arguments the entry carries (a shortcut such as "pythonw.exe + a script")
        assert_eq!(direct_way(id, Some(exe()), Some("-multiInst".into()), None), Direct::File { path: exe(), args: "-multiInst".into() });
        assert_eq!(direct_way(id, Some(exe()), None, None), Direct::File { path: exe(), args: String::new() });
        // an empty shortcut path is no shortcut
        assert_eq!(direct_way(id, Some(exe()), None, Some(PathBuf::new())), Direct::File { path: exe(), args: String::new() });
        // a file the entry names wins over an id that looks packaged
        assert_eq!(direct_way("Vendor.App!Main", Some(PathBuf::from(r"C:\x\a.exe")), None, None), Direct::File { path: PathBuf::from(r"C:\x\a.exe"), args: String::new() });
        // a packaged app has no file: its activation
        assert_eq!(direct_way("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", None, None, None), Direct::Packaged("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()));
        assert_eq!(direct_way("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", Some(PathBuf::new()), None, None), Direct::Packaged("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()));
        // neither: nothing is guessed
        assert_eq!(direct_way("Some.Classic.Id", None, None, None), Direct::Nothing);
    }

    #[test]
    fn documents_are_not_apps() {
        assert!(is_document(r"C:\Program Files\X\readme.txt"));
        assert!(is_document("https://example.com"));
        assert!(!is_document("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        assert!(!is_document(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Notepad++\notepad++.exe"));
        assert!(is_uninstaller("Uninstall Notepad++"));
        assert!(is_uninstaller("WinRAR'ı kaldır"));
        assert!(!is_uninstaller("Notepad++"));
    }

    /// Lists the apps of this PC (needs a desktop session; Explorer, Settings or Notepad is in
    /// every Windows install).
    #[test]
    fn lists_installed_apps() {
        let t = std::time::Instant::now();
        let apps = list().expect("apps folder");
        eprintln!("{} apps in {} ms", apps.len(), t.elapsed().as_millis());
        assert!(apps.len() > 5, "{apps:?}");
        assert!(apps.iter().all(|a| !a.id.is_empty() && !a.name.is_empty()));
    }
}


// ---------------------------------------------------------------------------------------------
// An app that is already running: go to it, or bring it here

/// Whether a task window is one of `app`'s: by the AppUserModelID it (or its process's package) carries, else by the program the
/// All-apps entry starts (pure).
pub fn window_is_of(id: &str, target: Option<&std::path::Path>, window_id: Option<&str>, exe: Option<&std::path::Path>) -> bool {
    if window_id.is_some_and(|w| w.eq_ignore_ascii_case(id)) {
        return true;
    }
    match (target, exe) {
        (Some(t), Some(e)) => t.as_os_str().to_string_lossy().eq_ignore_ascii_case(&e.as_os_str().to_string_lossy()),
        _ => false,
    }
}

/// The task windows of `app` that are open now, the one in front first (the order of the window list). Blocks: a worker thread.
///
/// A Store app's window is matched by its package as well: Telegram from the Store gives its window an id of its own (or none),
/// which is not the id Start lists it under, so its open window was not found and Shift+Enter started it again, which took the
/// user to it instead of bringing it.
pub fn windows_of(app: &App) -> Vec<isize> {
    let target = crate::dock::startapps::target_of(&app.parsing());
    let family = package_family(&app.id);
    let mut by_process: std::collections::HashMap<u32, Option<String>> = std::collections::HashMap::new();
    crate::tasklist::tasks()
        .into_iter()
        .filter(|t| {
            if window_is_of(&app.id, target.as_deref(), t.app_id.as_deref(), t.exe.as_deref()) {
                return true;
            }
            let Some(family) = &family else { return false };
            let process = by_process.entry(t.pid).or_insert_with(|| crate::dock::identity::process_aumid(t.pid));
            [t.app_id.as_deref(), process.as_deref()].into_iter().flatten().any(|id| package_family(id).as_ref() == Some(family))
                || t.exe.as_deref().and_then(family_of_package_path).as_ref() == Some(family)
        })
        .map(|t| t.hwnd)
        .collect()
}

/// The package family of a Store app's id (`Name_publisherid!App` → `name_publisherid`), lower case; `None` for other ids.
fn package_family(id: &str) -> Option<String> {
    let (family, app) = id.split_once('!')?;
    (!app.is_empty() && family.contains('_')).then(|| family.to_ascii_lowercase())
}

/// The package family of a program under `WindowsApps` (`…\WindowsApps\Name_1.2.3.0_x64__publisherid\app.exe` → `name_publisherid`).
fn family_of_package_path(exe: &std::path::Path) -> Option<String> {
    let mut parts = exe.iter().map(|p| p.to_string_lossy());
    parts.find(|p| p.eq_ignore_ascii_case("WindowsApps"))?;
    let folder = parts.next()?.to_ascii_lowercase();
    let (head, publisher) = folder.rsplit_once("__")?;
    let name = head.split('_').next()?;
    (!name.is_empty() && !publisher.is_empty()).then(|| format!("{name}_{publisher}"))
}

/// Where a window of `size` goes on a screen whose work area is `work` (`[left, top, right, bottom]`): centred, made smaller when
/// it is bigger than the screen (pure).
pub fn centred_in(work: [i32; 4], size: (i32, i32)) -> [i32; 4] {
    let (ww, wh) = (work[2] - work[0], work[3] - work[1]);
    let (w, h) = (size.0.clamp(200, ww.max(200)), size.1.clamp(150, wh.max(150)));
    let (x, y) = (work[0] + (ww - w) / 2, work[1] + (wh - h) / 2);
    [x, y, x + w, y + h]
}

/// Whether a window is on the virtual desktop in use (`None`: the shell did not say).
fn on_current_desktop(hwnd: isize) -> Option<bool> {
    use crate::switcher::{ComRoute, Desktop, source::desktops};
    match desktops(vec![hwnd], ComRoute::ShellThread).get(&hwnd) {
        Some(Desktop::Current) => Some(true),
        Some(Desktop::Other) => Some(false),
        _ => None,
    }
}

/// Brings a window to the user, instead of taking the user to it (Shift+Enter in HyperSearch): onto the virtual desktop in use,
/// onto the screen the pointer is on, in the middle of it, and gives it the keyboard. A maximised window comes maximised; a
/// minimised one is restored.
///
/// The first version only moved a window that was on another screen, and only brought it forward otherwise: an app on another
/// virtual desktop took the user there, as Enter does (the user: "Shift+Enter takes me to the app instead of bringing it").
pub fn bring_here(hwnd: isize) {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetWindowRect, IsIconic, IsWindow, IsZoomed, SW_HIDE, SW_MAXIMIZE, SW_RESTORE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER,
        SetWindowPos, ShowWindow,
    };
    let h = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return;
        }
        // On another virtual desktop: the documented desktop manager moves only our own windows, and the shell's internal one
        // changes with every Windows build. A window hidden and shown again comes up on the desktop in use (as a program brought
        // back from the tray does), so that is what is done.
        if on_current_desktop(hwnd) == Some(false) {
            let _ = ShowWindow(h, SW_HIDE);
            let _ = ShowWindow(h, SW_SHOWNA);
            if on_current_desktop(hwnd) == Some(false) {
                log::info!("apps: the window {hwnd:#x} stayed on its virtual desktop");
            }
        }
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            let here = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let maximized = IsZoomed(h).as_bool();
            // a maximised window on this screen already fills it: nothing to move
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !(maximized && here == MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)) && GetMonitorInfoW(here, &mut mi).as_bool() {
                // a maximised or minimised window is moved as its normal self, then maximised again there
                if maximized || IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                let w = mi.rcWork;
                let to = centred_in([w.left, w.top, w.right, w.bottom], (r.right - r.left, r.bottom - r.top));
                let _ = SetWindowPos(h, None, to[0], to[1], to[2] - to[0], to[3] - to[1], SWP_NOZORDER | SWP_NOACTIVATE);
                if maximized {
                    let _ = ShowWindow(h, SW_MAXIMIZE);
                }
            }
        }
    }
    crate::dock::launch::activate(hwnd);
}

#[cfg(test)]
mod running_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_window_is_the_app_s_by_its_id_or_its_program() {
        let chrome = Path::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe");
        assert!(window_is_of("Chrome", None, Some("chrome"), None));
        assert!(window_is_of(r"{6D809377}\Google\Chrome\Application\chrome.exe", Some(chrome), None, Some(Path::new(r"c:\program files\google\chrome\application\CHROME.EXE"))));
        assert!(!window_is_of("Chrome", Some(chrome), Some("MSEdge"), Some(Path::new(r"C:\Program Files\Microsoft\Edge\msedge.exe"))));
        assert!(!window_is_of("Notepad", None, None, None));
    }

    #[test]
    fn a_store_app_s_window_is_found_by_its_package() {
        let telegram = "TelegramMessengerLLP.TelegramDesktop_t4vj0pshhgkwm!Telegram.TelegramDesktop.Store";
        assert_eq!(package_family(telegram).as_deref(), Some("telegrammessengerllp.telegramdesktop_t4vj0pshhgkwm"));
        assert_eq!(package_family("Chrome"), None);
        assert_eq!(package_family(r"{6D809377}\Google\Chrome\Application\chrome.exe"), None);
        let exe = Path::new(r"C:\Program Files\WindowsApps\TelegramMessengerLLP.TelegramDesktop_7.3.3.0_x64__t4vj0pshhgkwm\Telegram.exe");
        assert_eq!(family_of_package_path(exe), package_family(telegram));
        assert_eq!(family_of_package_path(Path::new(r"C:\Program Files\Telegram\Telegram.exe")), None);
    }

    #[test]
    fn a_window_brought_here_is_centred_and_fits() {
        assert_eq!(centred_in([1920, 0, 3840, 1040], (800, 600)), [2480, 220, 3280, 820]);
        assert_eq!(centred_in([0, 0, 1280, 680], (1920, 1040)), [0, 0, 1280, 680]);
    }
}
