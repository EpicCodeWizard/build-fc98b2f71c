//! Hears that the user signs out or that Windows shuts down, so that the phone is let go of first. Windows tells it only
//! to top-level windows, so there is one: without size, title or taskbar entry, and never shown.

use std::cell::RefCell;
use std::sync::mpsc::channel;

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::observe::Ending;

const CLOSE: u32 = WM_APP + 1;

thread_local!(static END: RefCell<Option<Ending>> = const { RefCell::new(None) });

/// Stops listening on drop.
pub struct Ear {
    window: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: posting to our window; it fails harmlessly when that is gone.
        let _ = unsafe { PostMessageW(Some(HWND(self.window as _)), CLOSE, WPARAM(0), LPARAM(0)) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// None without a desktop; the observer works all the same.
pub fn listen(end: Ending) -> Option<Ear> {
    let (tx, rx) = channel();
    let run = move || {
        END.set(Some(end));
        // SAFETY: a window and its message loop on this one thread.
        unsafe {
            let Ok(h) = window() else { return };
            let _ = tx.send(h.0 as isize);
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                DispatchMessageW(&m);
            }
        }
    };
    let thread = std::thread::Builder::new().name("session".into()).spawn(run).ok()?;
    let window = rx.recv().ok()?;
    Some(Ear { window, thread: Some(thread) })
}

unsafe fn window() -> windows::core::Result<HWND> {
    let class = w!("iphone-mcp.session");
    // SAFETY: the class name is static.
    unsafe {
        let inst = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: class, ..Default::default() });
        // a tool window is in no taskbar and no Alt+Tab, should anybody ever show it
        CreateWindowExW(WS_EX_TOOLWINDOW, class, PCWSTR::null(), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None)
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // Windows waits a few seconds for this
        WM_ENDSESSION if wp.0 != 0 => {
            if let Some(end) = END.with(|e| e.borrow().clone()) {
                end.run();
            }
            LRESULT(0)
        }
        CLOSE => {
            // SAFETY: our own window, on its thread.
            let _ = unsafe { DestroyWindow(h) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: passing on what we were given.
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_there_never_shown_and_goes_away() {
        let e = listen(Ending::nothing()).unwrap();
        let h = HWND(e.window as _);
        // SAFETY: only asks about a window.
        unsafe {
            assert!(IsWindow(Some(h)).as_bool() && !IsWindowVisible(h).as_bool());
            // a question first, which nothing here refuses
            assert_eq!(SendMessageW(h, WM_QUERYENDSESSION, None, None).0, 1);
            drop(e);
            assert!(!IsWindow(Some(h)).as_bool());
        }
    }
}
