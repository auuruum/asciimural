//! Reads top-level windows for fullscreen coverage. Read-only: no message
//! is ever sent to another process's window, so a hung app can't stall
//! the shell thread.

use std::cell::Cell;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{GetWindowRgnBox, RGN_ERROR};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;

use super::super::coverage::{Bounds, Window};
use super::{Kind, class, owner};

thread_local! {
    static CHANGED: Cell<bool> = const { Cell::new(false) };
}

/// Events after which a window may start or stop covering a screen. Moves
/// and resizes are left to the shell's regular check: they would also
/// arrive for every pointer move, waking us during games.
const EVENTS: [(u32, u32); 5] = [
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    // Destroy, show and hide.
    (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
];

unsafe extern "system" fn window_event(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if !hwnd.is_null() && object == OBJID_WINDOW && child == CHILDID_SELF as i32 {
        CHANGED.set(true);
    }
}

/// Window events from every process, queued to the shell thread's pump.
pub(super) struct Watch(Vec<HWINEVENTHOOK>);

impl Watch {
    pub fn new() -> Self {
        let hooks: Vec<_> = EVENTS
            .iter()
            // SAFETY: out-of-context events are queued to this pump thread;
            // the callback only sets thread-local state.
            .map(|&(min, max)| unsafe {
                SetWinEventHook(
                    min,
                    max,
                    null_mut(),
                    Some(window_event),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            })
            .filter(|hook| !hook.is_null())
            .collect();
        if hooks.len() < EVENTS.len() {
            log::warn!(
                "Can't watch every window change; fullscreen apps are noticed within a second."
            );
        }
        Self(hooks)
    }

    /// A window changed since the last call.
    pub fn changed(&self) -> bool {
        CHANGED.replace(false)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        for &hook in &self.0 {
            // SAFETY: unhook on the thread that registered it.
            unsafe { UnhookWinEvent(hook) };
        }
    }
}

/// Every top-level window, front to back. If Windows can't list them,
/// none: nothing is proven covered.
pub(super) fn windows() -> Vec<Window> {
    unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector below, alive during the synchronous
        // enumeration on this thread.
        unsafe { (*(list as *mut Vec<HWND>)).push(hwnd) };
        1
    }
    let mut found = Vec::<HWND>::new();
    // SAFETY: the callback runs before EnumWindows returns.
    if unsafe { EnumWindows(Some(collect), (&raw mut found) as LPARAM) } == 0 {
        return Vec::new();
    }
    let me = std::process::id();
    // SAFETY: a read-only query.
    let shell = unsafe { GetShellWindow() };
    let explorer = owner(shell);
    found
        .into_iter()
        .map(|hwnd| describe(hwnd, me, shell, explorer))
        .collect()
}

fn describe(hwnd: HWND, me: u32, shell: HWND, explorer: u32) -> Window {
    // SAFETY: read-only queries on a possibly stale handle; failures leave
    // the window unproven, never covering.
    unsafe {
        if IsWindowVisible(hwnd) == 0 {
            return Window::default();
        }
        let pid = owner(hwnd);
        let desktop = pid == me
            || hwnd == shell
            || (pid == explorer && matches!(class(hwnd), Some(Kind::Progman | Kind::Worker)));
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let see = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW;
        let mut region = RECT::default();
        let see_through = style & see != 0 || GetWindowRgnBox(hwnd, &mut region) != RGN_ERROR;
        let mut cloaked = 0u32;
        let cloaked = (DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        ) >= 0)
            .then_some(cloaked != 0);
        let mut frame = RECT::default();
        // Physical pixels, without the invisible resize borders.
        let bounds = (DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut frame).cast(),
            size_of::<RECT>() as u32,
        ) >= 0)
            .then_some(Bounds {
                left: frame.left,
                top: frame.top,
                right: frame.right,
                bottom: frame.bottom,
            });
        Window {
            bounds,
            visible: true,
            minimized: IsIconic(hwnd) != 0,
            maximized: IsZoomed(hwnd) != 0,
            cloaked,
            see_through,
            desktop,
        }
    }
}
