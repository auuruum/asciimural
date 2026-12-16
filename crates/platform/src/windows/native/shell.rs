//! The Explorer tree is private, not a Win32 contract. See
//! docs/research/windows/desktop.md. Never reposition a shell window.

mod displays;

use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::time::{Duration, Instant};

use asciimural_render_cpu::Canvas;
use windows_sys::Win32::Devices::Display::GUID_DEVINTERFACE_MONITOR;
use windows_sys::Win32::Foundation::{
    GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SetLastError, WAIT_FAILED, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SESSION, WTSActive, WTSConnectState, WTSFreeMemory,
    WTSQuerySessionInformationW, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::System::Threading::{GetCurrentThreadId, INFINITE};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use super::super::layout::{self, Kind, Slot, Window};
use super::{DisplayPath, Event, Outputs, Pump, pointer, recovery::Retry};
use crate::Area;

const LOST: &str =
    "Can't verify desktop stacking. Restore Windows Explorer or check display settings.";
const NO_SHELL: &str =
    "Explorer's desktop is unavailable. Start Windows Explorer to restore wallpapers.";
const UNSUPPORTED: &str =
    "Can't attach safely to the desktop. Use the standard Windows Explorer shell.";
const PAINT_FAILED: &str = "Can't draw the wallpaper. Check Windows display settings.";
const LISTENER_FAILED: &str = "Can't listen for desktop changes. Restart the daemon.";
const CHECK_INTERVAL: Duration = Duration::from_secs(1);
// Explorer's undocumented request to prepare a separate wallpaper host.
const SPAWN_WORKER: u32 = 0x052C;
const CLASS: *const u16 = w!("asciimural.Wallpaper");

type Result<T> = std::result::Result<T, &'static str>;

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: the PID output is writable. An invalid HWND leaves it zero.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

/// Walk only direct siblings. Bound the walk in case Explorer is rebuilding
/// the tree while we read it (GetWindow can revisit a moved window).
fn siblings(parent: HWND, mut visit: impl FnMut(HWND) -> Result<()>) -> Result<()> {
    // SAFETY: these opaque handles are passed back only to USER32.
    unsafe {
        let mut current = GetTopWindow(parent);
        for _ in 0..4096 {
            if current.is_null() {
                return Ok(());
            }
            visit(current)?;
            current = GetWindow(current, GW_HWNDNEXT);
        }
    }
    Err(LOST)
}

fn class(window: HWND) -> Option<Kind> {
    let mut name = [0; 64];
    // SAFETY: capacity is given in UTF-16 code units, including the terminator.
    let n = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    match String::from_utf16_lossy(&name[..n as usize]).as_str() {
        "WorkerW" => Some(Kind::Worker),
        "Progman" => Some(Kind::Progman),
        "SHELLDLL_DefView" => Some(Kind::Icons),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Explorer {
    pid: u32,
    shell: HWND,
    progman: HWND,
}

impl Explorer {
    fn find() -> Result<Self> {
        // SAFETY: read-only queries with a static class name.
        unsafe {
            let shell = GetShellWindow();
            let pid = owner(shell);
            let progman = FindWindowW(w!("Progman"), null());
            if pid == 0 || owner(progman) != pid {
                return Err(NO_SHELL);
            }
            Ok(Self {
                pid,
                shell,
                progman,
            })
        }
    }

    fn prepare(&self) -> Result<()> {
        // SAFETY: no payload pointers in the private WorkerW request.
        // Don't send to a missing or foreign shell window.
        if Self::find()? != *self {
            return Err(LOST);
        }
        unsafe {
            if SendMessageTimeoutW(
                self.progman,
                SPAWN_WORKER,
                0xD,
                1,
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                1000,
                null_mut(),
            ) == 0
            {
                return Err(
                    "Explorer isn't responding. Restart Windows Explorer to restore wallpapers.",
                );
            }
            Ok(())
        }
    }

    fn select(&self, tree: &[Window]) -> Result<Slot> {
        let slot = layout::select(tree).ok_or(LOST)?;
        // SAFETY: read the style of the identified Progman. In a raised
        // desktop, a classic-looking fallback is not a safe parent.
        if slot.after == 0
            && unsafe { GetWindowLongW(self.progman, GWL_EXSTYLE) } as u32
                & WS_EX_NOREDIRECTIONBITMAP
                != 0
        {
            return Err(LOST);
        }
        Ok(slot)
    }

    fn slot(&self) -> Result<Slot> {
        self.select(&self.tree(null_mut())?)
    }

    fn tree(&self, surface: HWND) -> Result<Vec<Window>> {
        let mut tree = Vec::new();
        // SAFETY: read-only window queries. Only Explorer's own visible
        // hosts count; DefViews in folder windows are not desktop icons.
        unsafe {
            if GetShellWindow() != self.shell
                || owner(self.shell) != self.pid
                || owner(self.progman) != self.pid
                || class(self.progman) != Some(Kind::Progman)
            {
                return Err(LOST);
            }
            siblings(null_mut(), |top| {
                if owner(top) != self.pid || IsWindowVisible(top) == 0 {
                    return Ok(());
                }
                let Some(kind @ (Kind::Progman | Kind::Worker)) = class(top) else {
                    return Ok(());
                };
                if kind == Kind::Progman && top != self.progman {
                    return Err(LOST);
                }
                tree.push((top as usize, 0, kind));
                siblings(top, |child| {
                    let role = if child == surface {
                        Kind::Wallpaper
                    } else if let Some(role @ (Kind::Icons | Kind::Worker)) = class(child) {
                        if owner(child) != self.pid {
                            return Err(LOST);
                        }
                        role
                    } else {
                        return Ok(());
                    };
                    if GetAncestor(child, GA_PARENT) != top {
                        return Err(LOST);
                    }
                    tree.push((child as usize, top as usize, role));
                    Ok(())
                })
            })?;
        }
        Ok(tree)
    }
}

/// Read-only input probe: no WorkerW creation or wallpaper attachment.
#[cfg(test)]
pub(super) fn probe_icons() -> Result<(u32, usize, usize)> {
    let explorer = Explorer::find()?;
    let tree = explorer.tree(null_mut())?;
    let mut icons = tree.iter().filter(|w| w.2 == Kind::Icons);
    let &(icons_hwnd, host, _) = icons.next().ok_or(LOST)?;
    if icons.next().is_some() {
        return Err(LOST);
    }
    Ok((explorer.pid, icons_hwnd, host))
}

thread_local! {
    static RESCAN: Cell<bool> = const { Cell::new(false) };
    static RECHECK: Cell<bool> = const { Cell::new(false) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    static WATCHED: Cell<[usize; 5]> = const { Cell::new([0; 5]) };
    static WAITING_FOR_SLOT: Cell<bool> = const { Cell::new(false) };
    static SLOT_SHOWN: Cell<bool> = const { Cell::new(false) };
    static SURFACE_TOKEN: Cell<isize> = const { Cell::new(0) };
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static SLEEPING: Cell<bool> = const { Cell::new(false) };
}

// A hidden top-level window receives broadcasts even with no wallpaper
// children or tray. Keep the callback nonblocking; rescan on the pump.
unsafe extern "system" fn listen(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_WTSSESSION_CHANGE {
        match wp as u32 {
            WTS_SESSION_LOCK | WTS_SESSION_UNLOCK => LOCKED.set(wp as u32 == WTS_SESSION_LOCK),
            _ => (),
        }
    }
    if msg == WM_POWERBROADCAST {
        match wp as u32 {
            PBT_APMSUSPEND | PBT_APMRESUMEAUTOMATIC => SLEEPING.set(wp as u32 == PBT_APMSUSPEND),
            _ => (),
        }
    }
    if msg == TASKBAR_CREATED.get() && msg != 0
        || matches!(
            msg,
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DEVICECHANGE | WM_DPICHANGED
        )
        || msg == WM_WTSSESSION_CHANGE
            && matches!(
                wp as u32,
                WTS_SESSION_LOCK
                    | WTS_SESSION_UNLOCK
                    | WTS_CONSOLE_CONNECT
                    | WTS_REMOTE_CONNECT
                    | WTS_CONSOLE_DISCONNECT
                    | WTS_REMOTE_DISCONNECT
                    | WTS_SESSION_LOGOFF
            )
        || msg == WM_POWERBROADCAST && matches!(wp as u32, PBT_APMSUSPEND | PBT_APMRESUMEAUTOMATIC)
    {
        RECHECK.set(true);
        RESCAN.set(true);
    }
    // SAFETY: forward unchanged USER32 arguments.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn shell_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if hwnd.is_null() || object != OBJID_WINDOW || child != CHILDID_SELF as i32 {
        return;
    }
    if event == EVENT_OBJECT_DESTROY && WATCHED.get().contains(&(hwnd as usize)) {
        RECHECK.set(true);
        RESCAN.set(true);
    }
    // A WorkerW may reappear after the retry burst without recreating the
    // taskbar. Only a new candidate that passes a read-only probe re-arms it.
    if event == EVENT_OBJECT_SHOW && WAITING_FOR_SLOT.get() && class(hwnd).is_some() {
        SLOT_SHOWN.set(true);
    }
}

#[derive(Default)]
struct ShellWatch {
    pid: u32,
    hook: HWINEVENTHOOK,
}

impl ShellWatch {
    fn bind(&mut self, explorer: Explorer, slot: Option<Slot>) {
        let [parent, icons, worker] = slot.map_or([0; 3], Slot::watched);
        WATCHED.set([
            explorer.shell as usize,
            explorer.progman as usize,
            parent,
            icons,
            worker,
        ]);
        WAITING_FOR_SLOT.set(slot.is_none());
        if self.pid == explorer.pid {
            return;
        }
        self.unbind();
        self.pid = explorer.pid;
        // SAFETY: process-scoped out-of-context events are queued to this
        // pump thread. All callback state is thread-local and pointer-free.
        self.hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_DESTROY,
                EVENT_OBJECT_SHOW,
                null_mut(),
                Some(shell_event),
                explorer.pid,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if self.hook.is_null() {
            log::warn!("Can't watch Explorer window events; using broadcasts and stacking checks.");
        }
    }

    fn unbind(&mut self) {
        if !self.hook.is_null() {
            // SAFETY: unhook on the same thread that registered it.
            unsafe { UnhookWinEvent(self.hook) };
            self.hook = null_mut();
        }
        self.pid = 0;
    }
}

impl Drop for ShellWatch {
    fn drop(&mut self) {
        self.unbind();
    }
}

struct Listener(HWND, HDEVNOTIFY, bool);

impl Listener {
    fn new() -> Result<Self> {
        // SAFETY: the class and callback live for the process. USER32
        // copies the device-interface filter during registration.
        unsafe {
            let message = RegisterWindowMessageW(w!("TaskbarCreated"));
            if message == 0 {
                return Err(LISTENER_FAILED);
            }
            TASKBAR_CREATED.set(message);
            let class = WNDCLASSW {
                hInstance: GetModuleHandleW(null()),
                lpfnWndProc: Some(listen),
                lpszClassName: w!("asciimural.Listener"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(LISTENER_FAILED);
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.lpszClassName,
                null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            if hwnd.is_null() {
                return Err(LISTENER_FAILED);
            }
            let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
                dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
                dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
                dbcc_classguid: GUID_DEVINTERFACE_MONITOR,
                ..Default::default()
            };
            let subscription = RegisterDeviceNotificationW(
                hwnd,
                (&raw const filter).cast(),
                DEVICE_NOTIFY_WINDOW_HANDLE,
            );
            if subscription.is_null() {
                DestroyWindow(hwnd);
                return Err("Can't watch monitor changes. Restart the daemon.");
            }
            let mut listener = Self(hwnd, subscription, false);
            listener.subscribe_session();
            if !listener.2 {
                log::warn!(
                    "Can't watch session unlock; using shell, display and power notifications."
                );
            }
            Ok(listener)
        }
    }

    fn subscribe_session(&mut self) {
        if !self.2 {
            // SAFETY: the listener's HWND remains valid until Drop.
            self.2 =
                unsafe { WTSRegisterSessionNotification(self.0, NOTIFY_FOR_THIS_SESSION) } != 0;
        }
    }
}

fn active_session(listener: &Listener) -> bool {
    if !listener.2 || LOCKED.get() || SLEEPING.get() {
        return false;
    }
    // SAFETY: WTS allocates the response. Read only the documented session
    // connection-state enum (no usernames or other session metadata).
    unsafe {
        let mut data = null_mut();
        let mut size = 0;
        if WTSQuerySessionInformationW(
            null_mut(),
            WTS_CURRENT_SESSION,
            WTSConnectState,
            &mut data,
            &mut size,
        ) == 0
        {
            return false;
        }
        let active = !data.is_null()
            && size as usize == size_of::<i32>()
            && data.cast::<i32>().read() == WTSActive;
        WTSFreeMemory(data.cast());
        active
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: the pump owns both handles.
        unsafe {
            if self.2 {
                WTSUnRegisterSessionNotification(self.0);
            }
            UnregisterDeviceNotification(self.1);
            DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: USER32 supplies the window and message arguments. No pointers
    // to Rust state cross the reentrant callback boundary.
    unsafe {
        match msg {
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                ValidateRect(hwnd, null());
                let token = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, token | 1);
                0
            }
            WM_DPICHANGED_AFTERPARENT => {
                RESCAN.set(true);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_WINDOWPOSCHANGED | WM_NCDESTROY => {
                RECHECK.set(true);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

struct Surface {
    hwnd: HWND,
    token: isize,
    explorer: Explorer,
    slot: Slot,
    visible: bool,
}

impl Surface {
    fn attach(explorer: Explorer, slot: Slot) -> Result<Self> {
        let parent = slot.parent as HWND;
        // SAFETY: create a hidden child directly in its final parent. Class
        // and procedure live for the process; no borrowed creation data.
        unsafe {
            let instance = GetModuleHandleW(null());
            if GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(parent))
                != DPI_AWARENESS_PER_MONITOR_AWARE
            {
                return Err(UNSUPPORTED);
            }
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                CLASS,
                null(),
                WS_CHILD | WS_DISABLED,
                0,
                0,
                0,
                0,
                parent,
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err(UNSUPPORTED);
            }
            // Keep the low bit for WM_PAINT. The remaining bits distinguish
            // our child from a recycled HWND on the same thread.
            let token = SURFACE_TOKEN.get() + 2;
            SURFACE_TOKEN.set(token);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, token);
            let surface = Self {
                hwnd,
                token,
                explorer,
                slot,
                visible: false,
            };
            if SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0 {
                return Err(UNSUPPORTED);
            }
            Ok(surface)
        }
    }

    fn place(&mut self, pixels: Area) -> Result<()> {
        let parent = self.slot.parent as HWND;
        // SAFETY: map both signed corners to the verified shell parent's
        // client space. Only move our own child, never a shell window.
        unsafe {
            if !self.owned() || GetAncestor(self.hwnd, GA_PARENT) != parent {
                return Err(LOST);
            }
            let mut rect = RECT::default();
            if GetWindowRect(self.hwnd, &mut rect) != 0
                && (
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                ) == (
                    pixels.x,
                    pixels.y,
                    pixels.width as i32,
                    pixels.height as i32,
                )
                && self.verify().is_ok()
            {
                return Ok(());
            }
            let mut corners = [
                POINT {
                    x: pixels.x,
                    y: pixels.y,
                },
                POINT {
                    x: pixels.x + pixels.width as i32,
                    y: pixels.y + pixels.height as i32,
                },
            ];
            let mut bounds = RECT::default();
            SetLastError(0);
            if MapWindowPoints(null_mut(), parent, corners.as_mut_ptr(), 2) == 0
                && GetLastError() != 0
            {
                return Err(UNSUPPORTED);
            }
            let [origin, end] = corners;
            let (width, height) = (pixels.width as i32, pixels.height as i32);
            if GetClientRect(parent, &mut bounds) == 0
                || origin.x < 0
                || origin.y < 0
                || end.x > bounds.right
                || end.y > bounds.bottom
                || end.x - origin.x != width
                || end.y - origin.y != height
                || SetWindowPos(
                    self.hwnd,
                    self.slot.after as HWND,
                    origin.x,
                    origin.y,
                    width,
                    height,
                    SWP_NOACTIVATE,
                ) == 0
            {
                return Err(UNSUPPORTED);
            }
        }
        self.verify()
    }

    fn damaged(&self) -> bool {
        // SAFETY: read and clear the paint bit only on our own child.
        unsafe {
            if GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != (self.token | 1)
                || GetWindowThreadProcessId(self.hwnd, null_mut()) != GetCurrentThreadId()
            {
                return false;
            }
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, self.token);
            true
        }
    }

    fn owned(&self) -> bool {
        // SAFETY: compare IDs without dereferencing a potentially stale handle.
        unsafe {
            GetWindowThreadProcessId(self.hwnd, null_mut()) == GetCurrentThreadId()
                && GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) & !1 == self.token
        }
    }

    fn verify(&mut self) -> Result<()> {
        // SAFETY: reject destroyed or recycled windows before presentation.
        unsafe {
            if !self.owned()
                || GetAncestor(self.hwnd, GA_PARENT) != self.slot.parent as HWND
                || (self.visible && IsWindowVisible(self.hwnd) == 0)
            {
                return Err(LOST);
            }
        }
        let tree = self.explorer.tree(self.hwnd)?;
        let slot = self.explorer.select(&tree)?;
        if !slot.verified(&tree, self.hwnd as usize) {
            return Err(LOST);
        }
        // A raised WorkerW can change while our Progman child is still in
        // the right slot. Keep it if the new tree proves its ordering.
        self.slot = slot;
        Ok(())
    }

    fn present(&mut self, canvas: &Canvas) -> Result<()> {
        let (width, height) = (canvas.width(), canvas.height());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the worker owns the HWND. The canvas is contiguous BGRA
        // (DWORD-aligned rows) and lives through the synchronous GDI copy.
        unsafe {
            if !self.visible {
                self.verify()?;
                if SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                ) == 0
                {
                    return Err(LOST);
                }
                self.visible = true;
                self.verify()?;
            }
            let dc = GetDC(self.hwnd);
            if dc.is_null() {
                return Err(PAINT_FAILED);
            }
            let lines = SetDIBitsToDevice(
                dc,
                0,
                0,
                width,
                height,
                0,
                0,
                0,
                height,
                canvas.pixels().as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(self.hwnd, dc);
            if lines == 0 {
                return Err(PAINT_FAILED);
            }
            ValidateRect(self.hwnd, null());
        }
        Ok(())
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: only touch our own child, not a recycled foreign handle.
        unsafe {
            if self.owned() {
                ShowWindow(self.hwnd, SW_HIDE);
                DestroyWindow(self.hwnd);
            }
        }
    }
}

fn reconcile(
    outputs: &mut Outputs<Surface>,
    watch: &mut ShellWatch,
    events: &Sender<Event>,
) -> Result<(Explorer, Slot)> {
    WAITING_FOR_SLOT.set(true);
    let explorer = Explorer::find()?;
    watch.bind(explorer, None);
    let slot = explorer.slot().or_else(|_| {
        explorer.prepare()?;
        explorer.slot()
    })?;
    watch.bind(explorer, Some(slot));
    // DisplayConfig and Explorer can settle at different times. Never turn
    // a failed query into removal of every screen.
    let paths = displays::query()?;
    outputs.sync(
        paths,
        events,
        || Surface::attach(explorer, slot),
        |surface, pixels| {
            if surface.explorer != explorer || surface.slot.parent != slot.parent {
                return Err(LOST);
            }
            surface.slot = slot;
            surface.place(pixels)
        },
    )?;
    Ok((explorer, slot))
}

fn report_problem(
    events: &Sender<Event>,
    problem: &mut Option<&'static str>,
    reason: &'static str,
) -> Result<()> {
    if *problem != Some(reason) {
        events
            .send(Event::DesktopStatus(Some(reason)))
            .map_err(|_| LOST)?;
        *problem = Some(reason);
    }
    Ok(())
}

pub(super) fn run(events: &Sender<Event>, input: Arc<pointer::Input>) -> Result<()> {
    // SAFETY: this dedicated thread creates and pumps all of its own HWNDs.
    let thread_id = unsafe {
        if SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null() {
            return Err(UNSUPPORTED);
        }
        let class = WNDCLASSW {
            hInstance: GetModuleHandleW(null()),
            lpfnWndProc: Some(procedure),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(UNSUPPORTED);
        }
        GetCurrentThreadId()
    };
    let mut listener = Listener::new()?;
    pointer::win32::start(Arc::clone(&input));
    let mut watch = ShellWatch::default();
    let mut outputs = Outputs::<Surface>::default();
    let (send, frames) = mpsc::channel();
    let pump = Pump {
        frames: send,
        // SAFETY: this thread already has a queue. Only a wake-up, no pointers.
        wake: Box::new(move || unsafe { PostThreadMessageW(thread_id, WM_APP, 0, 0) != 0 }),
    };
    events.send(Event::Ready(pump)).map_err(|_| LOST)?;
    let mut retry = Retry::default();
    retry.request(Instant::now());
    let mut checked = Instant::now() + CHECK_INTERVAL;
    let mut problem = None;
    let mut last_layout = None;
    loop {
        // SAFETY: MSG is writable, and only messages from this thread's
        // queue are dispatched. A periodic check catches sibling reorders
        // that don't send WM_WINDOWPOSCHANGED to the wallpaper itself.
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..256 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    return Ok(());
                }
                DispatchMessageW(&msg);
            }
        }
        let now = Instant::now();
        if RESCAN.replace(false) {
            input.unavailable();
            retry.request(now + Duration::from_millis(150));
        }
        if SLOT_SHOWN.replace(false)
            && retry.deadline().is_none()
            && Explorer::find()
                .and_then(|explorer| explorer.slot())
                .is_ok()
        {
            retry.request(now);
        }
        // Hide an unsafe child immediately, even while the topology rescan
        // is debounced or backing off. Keep unaffected views running.
        if RECHECK.replace(false) || now >= checked {
            for view in outputs.views.values_mut() {
                let Some(surface) = view.surface.as_mut() else {
                    continue;
                };
                let old = surface.slot;
                match surface.verify() {
                    Ok(()) if surface.slot != old => {
                        input.unavailable();
                        watch.bind(surface.explorer, Some(surface.slot));
                        retry.request(now);
                    }
                    Ok(()) => (),
                    Err(reason) => {
                        input.unavailable();
                        view.detach(events)?;
                        report_problem(events, &mut problem, reason)?;
                        retry.request(now);
                    }
                }
            }
            checked = Instant::now() + CHECK_INTERVAL;
        }
        if retry
            .deadline()
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            listener.subscribe_session();
            match reconcile(&mut outputs, &mut watch, events) {
                Ok((explorer, slot)) => {
                    if active_session(&listener) {
                        let [_, icons, worker] = slot.watched();
                        // SAFETY: use the verified DefView's top-level host,
                        // distinct from the classic wallpaper WorkerW.
                        let host = unsafe { GetAncestor(icons as HWND, GA_ROOT) } as usize;
                        if host != 0 {
                            input.desktop(
                                explorer.pid,
                                icons,
                                host,
                                worker,
                                outputs
                                    .views
                                    .iter()
                                    .filter(|(_, view)| view.surface.is_some())
                                    .map(|(&id, view)| (id, view.pixels))
                                    .collect(),
                            );
                        }
                    }
                    retry.succeeded(|id| outputs.views.contains_key(&id));
                    let raised = slot.after != 0;
                    if problem.is_some() || last_layout != Some(raised) {
                        log::info!(
                            "Explorer: {} desktop",
                            if raised { "raised" } else { "classic" }
                        );
                        last_layout = Some(raised);
                    }
                    if !retry.awaiting_presentation() {
                        problem = None;
                        events.send(Event::DesktopStatus(None)).map_err(|_| LOST)?;
                    }
                }
                Err(reason) => {
                    retry.failed(Instant::now());
                    report_problem(events, &mut problem, reason)?;
                    if retry.deadline().is_none() {
                        log::warn!("{reason} Waiting for a desktop change before retrying.");
                    } else {
                        log::debug!("{reason} Retrying desktop attachment.");
                    }
                }
            }
        }
        for (id, view) in &outputs.views {
            if view.surface.as_ref().is_some_and(Surface::damaged) {
                events.send(Event::Invalidate(*id)).map_err(|_| LOST)?;
            }
        }
        loop {
            match frames.try_recv() {
                Ok(Some(frame)) => {
                    if let Some(view) = outputs.views.get_mut(&frame.id) {
                        let presented = match view.present(&frame, Surface::present) {
                            Ok(presented) => presented,
                            Err(reason) => {
                                input.unavailable();
                                view.detach(events)?;
                                report_problem(events, &mut problem, reason)?;
                                retry.presentation_failed(frame.id, Instant::now());
                                if retry.deadline().is_none() {
                                    log::warn!(
                                        "{reason} Waiting for a desktop change before retrying."
                                    );
                                }
                                false
                            }
                        };
                        if presented && retry.awaiting_presentation() && retry.presented(frame.id) {
                            problem = None;
                            events.send(Event::DesktopStatus(None)).map_err(|_| LOST)?;
                        }
                        events
                            .send(Event::Returned(frame, presented))
                            .map_err(|_| LOST)?;
                    }
                }
                Ok(None) | Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => break,
            }
        }
        let verify = outputs
            .views
            .values()
            .any(|view| view.surface.is_some())
            .then_some(checked);
        let wait = retry
            .deadline()
            .into_iter()
            .chain(verify)
            .min()
            .map_or(INFINITE, |deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_nanos()
                    .div_ceil(1_000_000)
                    .min(u128::from(INFINITE - 1)) as u32
            });
        // SAFETY: no kernel handles; wait for queue input or the safety check.
        if unsafe { MsgWaitForMultipleObjectsEx(0, null(), wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
            == WAIT_FAILED
        {
            return Err(LOST);
        }
    }
}
