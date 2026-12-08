//! Back and Forward as Windows sends them as an application command (`WM_APPCOMMAND`, `APPCOMMAND_BROWSER_BACKWARD` /
//! `_FORWARD`): what a touchpad's three-finger swipe set to "back / forward" and many mice and drivers send to the window in front,
//! without any key. GPUI hands every message it does not know to `DefWindowProcW`, which passes an application command up to the
//! shell, and the window never heard it. A hook on the interface thread (`WH_GETMESSAGE` for posted ones, `WH_CALLWNDPROC` for
//! sent ones) sees them first and calls back; a posted one is then emptied, so that nothing else acts on it too.
//!
//! The keyboard's Browser Back / Forward keys are keys, not this: GPUI reads them as `back` / `forward` (bound in the app).

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CWPSTRUCT, CallNextHookEx, HC_ACTION, MSG, SetWindowsHookExW, WH_CALLWNDPROC, WH_GETMESSAGE, WM_APPCOMMAND, WM_NULL,
};

/// `APPCOMMAND_BROWSER_BACKWARD` and `_FORWARD` (winuser.h).
const BACKWARD: u32 = 1;
const FORWARD: u32 = 2;

type Callback = Box<dyn Fn(bool) + Send + Sync>;
static CALLBACK: OnceLock<Callback> = OnceLock::new();
/// The last command handled and when: the same command reaching both hooks (or bubbling up from a child window) counts once.
static LAST: Mutex<Option<(u32, Instant)>> = Mutex::new(None);

/// The command in a `WM_APPCOMMAND`'s `lParam` (`GET_APPCOMMAND_LPARAM`: the high word without the device bits).
fn command(lparam: isize) -> u32 {
    ((lparam as usize >> 16) & 0x0FFF) as u32
}

/// Back (`false`) or Forward (`true`) for a `WM_APPCOMMAND`, once.
fn take(message: u32, lparam: isize) -> bool {
    if message != WM_APPCOMMAND {
        return false;
    }
    let cmd = command(lparam);
    if cmd != BACKWARD && cmd != FORWARD {
        return false;
    }
    {
        let mut last = LAST.lock();
        if last.is_some_and(|(c, at)| c == cmd && at.elapsed() < Duration::from_millis(120)) {
            return true;
        }
        *last = Some((cmd, Instant::now()));
    }
    if let Some(f) = CALLBACK.get() {
        f(cmd == FORWARD);
    }
    true
}

unsafe extern "system" fn get_message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: for WH_GETMESSAGE, lParam points to the MSG being taken off the queue, which the hook may change.
        let msg = unsafe { &mut *(lparam.0 as *mut MSG) };
        if take(msg.message, msg.lParam.0) {
            msg.message = WM_NULL;
        }
    }
    // SAFETY: passing the hook on, as every hook must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn call_wnd_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: for WH_CALLWNDPROC, lParam points to the CWPSTRUCT of the message being sent (read only).
        let m = unsafe { &*(lparam.0 as *const CWPSTRUCT) };
        take(m.message, m.lParam.0);
    }
    // SAFETY: as above.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Installs the hooks on the calling thread (the interface thread, whose windows get the commands); `on_nav(forward)` is called on
/// that thread, inside its message handling: it must only pass the request on. Once per process.
pub fn install(on_nav: impl Fn(bool) + Send + Sync + 'static) {
    if CALLBACK.set(Box::new(on_nav)).is_err() {
        return;
    }
    // SAFETY: thread hooks of our own thread with procedures of this module, kept for the life of the process.
    unsafe {
        let thread = GetCurrentThreadId();
        if let Err(e) = SetWindowsHookExW(WH_GETMESSAGE, Some(get_message), None, thread) {
            log::warn!("navcmd: WH_GETMESSAGE: {e}");
        }
        if let Err(e) = SetWindowsHookExW(WH_CALLWNDPROC, Some(call_wnd_proc), None, thread) {
            log::warn!("navcmd: WH_CALLWNDPROC: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_command_is_the_high_word_without_the_device_bits() {
        // APPCOMMAND_BROWSER_BACKWARD from a mouse (FAPPCOMMAND_MOUSE = 0x8000)
        assert_eq!(super::command(((0x8000 | 1) << 16) as isize), 1);
        assert_eq!(super::command((2 << 16) as isize), 2);
    }
}
