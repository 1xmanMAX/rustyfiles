//! Requests to the running PinDesk (the requests themselves are built in `rf_core::pindesk`).
//!
//! PinDesk takes one JSON request per `WM_COPYDATA` (`dwData` = `0x5049_5851`, UTF-8, at most 64 KiB) on its message window
//! `PinDeskVentanaMensajes` (or `PixPinMaxVentanaMensajes` of the versions before the rename), and answers 1 (done), 2 (version
//! not supported) or 3 (not understood). When it is not running it is started with `--sin-chat` (so that only what the request
//! opens comes forward) and the request waits for its window. This is the protocol of its Flow Launcher plugin
//! (`pindesk-lanzador/src/pedido.rs`).
//!
//! Everything here blocks (the send waits for PinDesk's answer, a start waits for its window): call it on a worker.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowExW, FindWindowW, HWND_MESSAGE, PostMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW,
    WM_COPYDATA, WM_NULL,
};
use windows::core::{PCWSTR, w};

/// The `dwData` of a request.
const REQUEST_JSON: usize = 0x5049_5851;
/// The largest request PinDesk takes.
const MOST: usize = 64 * 1024;
/// How long a just-started PinDesk gets to open its message window.
const START_WAIT: Duration = Duration::from_secs(8);

/// How a request went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// PinDesk took it.
    Done,
    /// This PinDesk is too old for the request (answers 2 or 3).
    TooOld,
    /// PinDesk is not installed, or did not start in time.
    NoApp(String),
    /// Another answer, or none in time.
    Other(isize),
}

/// PinDesk's message window, if it is running.
fn window() -> Option<HWND> {
    of_class(w!("PinDeskVentanaMensajes")).or_else(|| of_class(w!("PixPinMaxVentanaMensajes")))
}

fn of_class(class: PCWSTR) -> Option<HWND> {
    // SAFETY: the class is a static, zero-terminated literal; a missing window comes back as an error or null.
    if let Ok(h) = unsafe { FindWindowW(class, PCWSTR::null()) }
        && !h.0.is_null()
    {
        return Some(h);
    }
    // a message-only window (HWND_MESSAGE), which FindWindowW does not see
    // SAFETY: as above.
    match unsafe { FindWindowExW(Some(HWND_MESSAGE), None, class, PCWSTR::null()) } {
        Ok(h) if !h.0.is_null() => Some(h),
        _ => None,
    }
}

/// Whether PinDesk is running (its message window is there). Quick: nothing is sent.
pub fn running() -> bool {
    window().is_some()
}

fn deliver(to: HWND, json: &str, wait_ms: u32) -> Sent {
    let data = json.as_bytes();
    let packet = COPYDATASTRUCT { dwData: REQUEST_JSON, cbData: data.len() as u32, lpData: data.as_ptr() as *mut _ };
    let mut answer = 0usize;
    // SAFETY: SendMessageTimeoutW is synchronous: `data` and `packet` live through the call, as WM_COPYDATA needs.
    let r = unsafe {
        SendMessageTimeoutW(to, WM_COPYDATA, WPARAM(0), LPARAM(&packet as *const _ as isize), SMTO_ABORTIFHUNG | SMTO_BLOCK, wait_ms, Some(&mut answer))
    };
    if r.0 == 0 {
        return Sent::Other(0);
    }
    // a nudge to its queue, to wake its loop (WM_COPYDATA does not pass through the queue)
    // SAFETY: a message without pointers.
    let _ = unsafe { PostMessageW(Some(to), WM_NULL, WPARAM(0), LPARAM(0)) };
    match answer as isize {
        1 => Sent::Done,
        2 | 3 => Sent::TooOld,
        other => Sent::Other(other),
    }
}

/// Starts PinDesk without its chat in front, detached from us (it must outlive this window).
fn start(exe: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    if !exe.is_file() {
        return Err(format!("{} is not there", exe.display()));
    }
    let mut c = std::process::Command::new(exe);
    c.arg("--sin-chat").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if let Some(d) = exe.parent() {
        c.current_dir(d);
    }
    c.creation_flags(DETACHED_PROCESS).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Sends `request` to PinDesk, starting it when it is not running.
pub fn send(request: &serde_json::Value) -> Sent {
    let json = request.to_string();
    if json.len() > MOST {
        return Sent::TooOld;
    }
    // what PinDesk opens may come to the front: we have the focus now, and without this Windows leaves its window behind ours
    // SAFETY: no pointers; fails without effect when it cannot be given.
    unsafe {
        let _ = AllowSetForegroundWindow(u32::MAX);
    }
    let to = match window() {
        Some(h) => h,
        None => {
            let Some(exe) = rf_core::pindesk::installed_exe() else { return Sent::NoApp("no LOCALAPPDATA".into()) };
            if let Err(e) = start(&exe) {
                return Sent::NoApp(e);
            }
            let since = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(100));
                if let Some(h) = window() {
                    // let its loop finish starting before the request
                    std::thread::sleep(Duration::from_millis(300));
                    break h;
                }
                if since.elapsed() > START_WAIT {
                    return Sent::NoApp("its window did not appear within 8 s".into());
                }
            }
        }
    };
    deliver(to, &json, 5000)
}

/// Sends `request` only when PinDesk is already running, with a short wait: for what must not start it (following the
/// selection while its viewer is open).
pub fn send_if_running(request: &serde_json::Value) -> Sent {
    match window() {
        Some(h) => deliver(h, &request.to_string(), 250),
        None => Sent::NoApp("not running".into()),
    }
}
