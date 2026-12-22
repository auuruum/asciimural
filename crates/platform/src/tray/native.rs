//! The Win32 notification-area icon. It owns a hidden top-level window (not
//! a message-only one: those never receive Explorer's `TaskbarCreated`
//! broadcast) on its own thread, so it keeps working while the wallpaper
//! listener recovers and while the manager is closed.
//!
//! References: Shell_NotifyIconW and NOTIFYICON_VERSION_4 callbacks, and
//! TaskbarCreated, in Microsoft's notification area documentation.

use std::collections::VecDeque;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use asciimural_render_cpu::Font;
use windows_sys::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_REALTIME, NIF_SHOWTIP, NIF_TIP, NIIF_NOSOUND,
    NIIF_RESPECT_QUIET_TIME, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS,
    NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
    QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreateIcon, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, EndMenu,
    GWLP_USERDATA, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, HICON, IsWindow, KillTimer,
    MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MSGFLT_ALLOW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SendNotifyMessageW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, TPM_BOTTOMALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, UnregisterClassW, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_NULL, WM_TIMER, WM_USER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows_sys::core::w;

use super::{Action, Handler, Registration};
use crate::notify::Notification;

/// Our icon's identity under this window. One window, one icon.
const ICON_ID: u32 = 1;
/// Notification-area events arrive as this message.
const CALLBACK: u32 = WM_USER + 1;
/// `NIN_SELECT | NINF_KEY`: Enter or Space on the focused icon.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const RETRY_TIMER: usize = 1;
/// Private stop message so a stale HWND can't close another window.
const STOP: u32 = WM_APP + 1;
const NOTICE: u32 = WM_APP + 2;
const NOTICE_LIMIT: usize = 8;

fn low_word(value: usize) -> u32 {
    (value & 0xffff) as u32
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

struct State {
    handler: Box<dyn Handler>,
    notices: Arc<Mutex<VecDeque<Notification>>>,
    registration: Registration,
    icon: HICON,
    taskbar_created: u32,
    menu_open: bool,
    stopping: bool,
}

/// A running icon. Dropping it removes the icon and stops its thread.
pub struct Tray {
    hwnd: usize,
    notices: Arc<Mutex<VecDeque<Notification>>>,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    /// Queues a notification for this already-running icon. Never adds an
    /// icon or registers a notification identity on the caller's behalf.
    pub fn notify(&self, notification: Notification) -> io::Result<()> {
        if !self.is_alive() {
            return Err(io::Error::other("notification area unavailable"));
        }
        let mut notices = self.notices.lock().unwrap();
        if notices.len() >= NOTICE_LIMIT {
            return Err(io::Error::other("notification queue full"));
        }
        // SAFETY: this is our tray window; no pointer is carried in the message.
        // The window handler cannot drain the queue before we release the lock.
        if unsafe { PostMessageW(self.hwnd as HWND, NOTICE, 0, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        notices.push_back(notification);
        Ok(())
    }

    /// Whether the icon's thread is still running.
    pub fn is_alive(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if self.is_alive() {
            // SAFETY: delivered asynchronously to the icon thread, even in
            // the menu loop. Its STOP handler dismisses the menu first.
            unsafe { SendNotifyMessageW(self.hwnd as HWND, STOP, 0, 0) };
        }
        // Do not leave an old icon behind if the setting is re-enabled.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Starts the icon. It is added to the notification area now and again after
/// every Explorer restart, until the returned handle is dropped.
pub fn start(handler: impl Handler) -> io::Result<Tray> {
    let (ready, started) = mpsc::channel();
    let notices = Arc::new(Mutex::new(VecDeque::new()));
    let inbox = notices.clone();
    let thread = std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || run(Box::new(handler), inbox, &ready))?;
    match started.recv() {
        Ok(Ok(hwnd)) => Ok(Tray {
            hwnd,
            notices,
            thread: Some(thread),
        }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err(io::Error::other("the tray thread stopped while starting"))
        }
    }
}

fn run(
    handler: Box<dyn Handler>,
    notices: Arc<Mutex<VecDeque<Notification>>>,
    ready: &mpsc::Sender<io::Result<usize>>,
) {
    // SAFETY: plain Win32 calls on this thread. The class name and window
    // procedure outlive the window, which is destroyed before the class.
    unsafe {
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let class = WNDCLASSW {
            hInstance: GetModuleHandleW(null()),
            lpfnWndProc: Some(window_proc),
            lpszClassName: w!("asciimural.Tray"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            let _ = ready.send(Err(io::Error::last_os_error()));
            return;
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("asciimural"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            let error = io::Error::last_os_error();
            UnregisterClassW(class.lpszClassName, class.hInstance);
            let _ = ready.send(Err(error));
            return;
        }
        // An elevated copy would otherwise never hear about the shell.
        if taskbar_created != 0 {
            ChangeWindowMessageFilterEx(hwnd, taskbar_created, MSGFLT_ALLOW, null_mut());
        }
        let state = Box::into_raw(Box::new(State {
            handler,
            notices,
            registration: Registration::default(),
            icon: make_icon(),
            taskbar_created,
            menu_open: false,
            stopping: false,
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
        let _ = ready.send(Ok(hwnd as usize));
        // The first registration: the shell may not be up yet, so a failure
        // retries on a timer instead of blocking here.
        if (*state).registration.shell_started() {
            add(hwnd);
        }
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        // Also remove the icon on a message-loop error.
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
        // The window procedure detached the state on WM_DESTROY.
        let state = Box::from_raw(state);
        if !state.icon.is_null() {
            DestroyIcon(state.icon);
        }
        UnregisterClassW(class.lpszClassName, class.hInstance);
    }
}

/// The state behind `hwnd`, or `None` before it is attached and after
/// teardown. Never hold the borrow across a call that can dispatch messages.
///
/// # Safety
/// Call only from the window's own thread.
unsafe fn state<'a>(hwnd: HWND) -> Option<&'a mut State> {
    // SAFETY: the pointer is either zero or the live box set in `run`.
    unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State).as_mut() }
}

/// Runs the user's handler without letting a panic cross into Win32.
fn guarded<T>(what: &str, body: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(value) => Some(value),
        Err(_) => {
            log::error!("tray {what} panicked");
            None
        }
    }
}

fn data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: CALLBACK,
        hIcon: icon,
        ..Default::default()
    };
    for (slot, unit) in data.szTip.iter_mut().zip("asciimural".encode_utf16()) {
        *slot = unit;
    }
    data
}

/// Adds the icon, or finds it already there, and arms the retry timer when
/// the shell refuses.
///
/// # Safety
/// Call only from the window's own thread.
unsafe fn add(hwnd: HWND) {
    // SAFETY: copied out so no borrow spans the shell calls below.
    let Some(icon) = (unsafe { state(hwnd) }).map(|s| s.icon) else {
        return;
    };
    let mut icon_data = data(hwnd, icon);
    // SAFETY: valid, initialized NOTIFYICONDATAW.
    let ok = unsafe {
        // A duplicate announcement finds the icon present: modify instead.
        let present = Shell_NotifyIconW(NIM_ADD, &icon_data) != 0
            || Shell_NotifyIconW(NIM_MODIFY, &icon_data) != 0;
        if present {
            icon_data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if Shell_NotifyIconW(NIM_SETVERSION, &icon_data) == 0 {
                // Without version 4 the callbacks mean something else.
                Shell_NotifyIconW(NIM_DELETE, &icon_data);
                false
            } else {
                true
            }
        } else {
            false
        }
    };
    // SAFETY: own thread, no other borrow is live.
    let retry = unsafe { state(hwnd) }.and_then(|s| s.registration.added(ok));
    if let Some(delay) = retry {
        // SAFETY: a timer on our own window, delivered as WM_TIMER.
        unsafe { SetTimer(hwnd, RETRY_TIMER, delay.as_millis() as u32, None) };
    } else if !ok {
        log::warn!("the tray icon could not be added; waiting for the shell to restart");
    }
}

fn copy_text(text: &str, buffer: &mut [u16]) {
    let mut length = 0;
    for c in text.chars() {
        let end = length + c.len_utf16();
        if c == '\0' || end >= buffer.len() {
            break;
        }
        c.encode_utf16(&mut buffer[length..end]);
        length = end;
    }
    buffer[length] = 0;
}

/// Delivers only via an existing icon; suppression and a vanished Explorer
/// are both best effort, with no replay when the shell becomes available.
///
/// # Safety
/// Call only from the window's own thread.
unsafe fn show_notice(hwnd: HWND) {
    // Drop the state borrow before calling the shell, which can dispatch messages.
    let Some((notification, present)) =
        (unsafe { state(hwnd) })
            .filter(|s| !s.stopping)
            .and_then(|s| {
                Some((
                    s.notices.lock().unwrap().pop_front()?,
                    s.registration.is_present(),
                ))
            })
    else {
        return;
    };
    let mut availability = 0;
    // SAFETY: the shell writes a notification state to a valid local.
    if !present
        || unsafe { SHQueryUserNotificationState(&mut availability) } < 0
        || availability != QUNS_ACCEPTS_NOTIFICATIONS
    {
        log::debug!("desktop wallpaper notification suppressed or unavailable");
        return;
    }
    let mut data = data(hwnd, null_mut());
    data.uFlags = NIF_INFO | NIF_REALTIME;
    data.dwInfoFlags = NIIF_WARNING | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
    copy_text(&notification.summary, &mut data.szInfoTitle);
    copy_text(&notification.body, &mut data.szInfo);
    // SAFETY: valid NOTIFYICONDATAW for this window's icon. Windows can still
    // suppress a successful submission (e.g. system notification settings).
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
        log::debug!("Explorer refused a desktop wallpaper notification");
    }
}

/// Shows the menu at `(x, y)` and runs the chosen entry.
///
/// # Safety
/// Call only from the window's own thread.
unsafe fn show_menu(hwnd: HWND, x: i32, y: i32) {
    // SAFETY: the borrow ends before the menu loop below can re-enter us.
    let Some(items) = (unsafe { state(hwnd) })
        .filter(|s| !s.menu_open && !s.stopping)
        .and_then(|s| guarded("menu", || s.handler.menu()))
    else {
        return;
    };
    // SAFETY: standard popup menu use; the menu is destroyed before return.
    let choice = unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        for (index, item) in items.iter().enumerate() {
            if item.action.is_none() {
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                continue;
            }
            let mut flags = MF_STRING;
            if !item.enabled {
                flags |= MF_GRAYED;
            }
            if item.checked {
                flags |= MF_CHECKED;
            }
            AppendMenuW(menu, flags, index + 1, wide(&item.label).as_ptr());
        }
        // Without this the menu does not close when the user clicks away.
        SetForegroundWindow(hwnd);
        // The foreground change can dispatch a stop message. Only enter the
        // modal loop if the window survived, and mark the menu active now.
        let Some(s) = state(hwnd) else {
            DestroyMenu(menu);
            return;
        };
        s.menu_open = true;
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            x,
            y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
        let Some(s) = state(hwnd) else { return };
        s.menu_open = false;
        if s.stopping {
            DestroyWindow(hwnd);
            return;
        }
        PostMessageW(hwnd, WM_NULL, 0, 0);
        if choice == 0 {
            Shell_NotifyIconW(NIM_SETFOCUS, &data(hwnd, null_mut()));
        }
        choice
    };
    let action = usize::try_from(choice)
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| items.get(n))
        .filter(|item| item.enabled)
        .and_then(|item| item.action);
    if let Some(action) = action {
        // SAFETY: own thread, nothing else borrowed.
        unsafe { run_action(hwnd, action) };
    }
}

/// # Safety
/// Call only from the window's own thread.
unsafe fn run_action(hwnd: HWND, action: Action) {
    // SAFETY: the handler is quick by contract and nothing re-enters.
    if let Some(state) = (unsafe { state(hwnd) }).filter(|s| !s.stopping) {
        guarded("action", || state.handler.run(action));
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Win32 calls on the thread that owns the window.
    unsafe {
        match message {
            CALLBACK if ((lparam as usize >> 16) & 0xffff) == ICON_ID as usize => {
                match low_word(lparam as usize) {
                    // Primary activation: a click, or Enter/Space.
                    NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => {
                        run_action(hwnd, Action::Open);
                    }
                    WM_CONTEXTMENU => {
                        // Version 4 packs the anchor point into wParam.
                        let x = (wparam & 0xffff) as u16 as i16 as i32;
                        let y = ((wparam >> 16) & 0xffff) as u16 as i16 as i32;
                        show_menu(hwnd, x, y);
                    }
                    _ => {}
                }
                0
            }
            NOTICE => {
                show_notice(hwnd);
                0
            }
            WM_TIMER if wparam == RETRY_TIMER => {
                KillTimer(hwnd, RETRY_TIMER);
                if state(hwnd).is_some_and(|s| s.registration.retry()) {
                    add(hwnd);
                }
                0
            }
            WM_CLOSE | STOP => {
                let in_menu = state(hwnd).is_some_and(|s| {
                    s.stopping = true;
                    s.menu_open
                });
                if in_menu {
                    EndMenu();
                } else {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, RETRY_TIMER);
                let icon = state(hwnd).and_then(|s| s.registration.closing().then_some(s.icon));
                if let Some(icon) = icon {
                    Shell_NotifyIconW(NIM_DELETE, &data(hwnd, icon));
                }
                // Detach: the thread frees the state after its loop ends.
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
                0
            }
            _ if message != 0 && state(hwnd).is_some_and(|s| s.taskbar_created == message) => {
                // Explorer restarted and its icons are gone: add ours again.
                if state(hwnd).is_some_and(|s| s.registration.shell_started()) {
                    KillTimer(hwnd, RETRY_TIMER);
                    add(hwnd);
                }
                0
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

/// An `@` in JetBrains Mono, light on a dark rounded tile so it reads on
/// light and dark taskbars alike, at the notification area's icon size.
fn make_icon() -> HICON {
    // SAFETY: a plain metrics query.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as usize;
    let pixels = icon_pixels(size);
    // The monochrome AND bitmap uses word-aligned rows.
    let mask = vec![0u8; size.div_ceil(16) * 2 * size];
    // SAFETY: `pixels` is size×size 32-bit BGRA and `mask` a 1-bit mask of
    // the same size; CreateIcon copies both.
    unsafe {
        CreateIcon(
            GetModuleHandleW(null()),
            size as i32,
            size as i32,
            1,
            32,
            mask.as_ptr(),
            pixels.as_ptr(),
        )
    }
}

fn icon_pixels(size: usize) -> Vec<u8> {
    let font = Font::bundled();
    let (metrics, coverage) = font.rasterize('@', size as f32 * 0.9);
    let radius = size as f32 * 0.22;
    let mut bgra = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            // Distance outside the rounded square, in pixels.
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let half = size as f32 / 2.0;
            let (dx, dy) = (
                (cx - half).abs() - (half - radius),
                (cy - half).abs() - (half - radius),
            );
            let outside = dx.max(0.0).hypot(dy.max(0.0)) - radius;
            let tile = (0.5 - outside).clamp(0.0, 1.0);
            let ox = (size as i32 - metrics.width as i32) / 2;
            let oy = (size as i32 - metrics.height as i32) / 2;
            let (gx, gy) = (x as i32 - ox, y as i32 - oy);
            let glyph = if (0..metrics.width as i32).contains(&gx)
                && (0..metrics.height as i32).contains(&gy)
            {
                coverage[gy as usize * metrics.width + gx as usize] as f32 / 255.0
            } else {
                0.0
            };
            let tone = 0x24 as f32 * (1.0 - glyph) + 0xed as f32 * glyph;
            let i = (y * size + x) * 4;
            let value = (tone * tile) as u8;
            bgra[i..i + 4].copy_from_slice(&[value, value, value, (tile * 255.0) as u8]);
        }
    }
    bgra
}
