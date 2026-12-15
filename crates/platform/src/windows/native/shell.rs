//! The Explorer tree is private, not a Win32 contract. See
//! docs/research/windows/desktop.md. Never reposition a shell window.

mod displays;

use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::time::{Duration, Instant};

use asciimural_render_cpu::Canvas;
use windows_sys::Win32::Devices::Display::GUID_DEVINTERFACE_MONITOR;
use windows_sys::Win32::Foundation::{
    GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SetLastError, WAIT_FAILED, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use super::super::layout::{self, Kind, Slot, Window};
use super::{DisplayPath, Event, Outputs, Pump};
use crate::Area;

const LOST: &str = "Can't verify desktop stacking. Restart Explorer and the daemon.";
const UNSUPPORTED: &str =
    "No safe Explorer desktop. Use the standard Windows shell and restart the daemon.";
const PAINT_FAILED: &str =
    "Can't draw the wallpaper. Check display settings and restart the daemon.";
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

#[derive(Clone, Copy)]
struct Explorer {
    pid: u32,
    progman: HWND,
}

impl Explorer {
    fn probe() -> Result<Self> {
        // SAFETY: static class string, no payload pointers in the private
        // WorkerW request. Never send to a missing or foreign shell window.
        unsafe {
            let pid = owner(GetShellWindow());
            let progman = FindWindowW(w!("Progman"), null());
            if pid == 0 || owner(progman) != pid {
                return Err(UNSUPPORTED);
            }
            if SendMessageTimeoutW(
                progman,
                SPAWN_WORKER,
                0xD,
                1,
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                1000,
                null_mut(),
            ) == 0
            {
                return Err(UNSUPPORTED);
            }
            Ok(Self { pid, progman })
        }
    }

    fn tree(&self, surface: HWND) -> Result<Vec<Window>> {
        let mut tree = Vec::new();
        // SAFETY: read-only window queries. Only Explorer's own visible
        // hosts count; DefViews in folder windows are not desktop icons.
        unsafe {
            if owner(GetShellWindow()) != self.pid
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

thread_local! {
    static RESCAN: Cell<bool> = const { Cell::new(false) };
    static RECHECK: Cell<bool> = const { Cell::new(false) };
}

// A hidden top-level window receives broadcasts even with no wallpaper
// children or tray. Keep the callback nonblocking; rescan on the pump.
unsafe extern "system" fn listen(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(
        msg,
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DEVICECHANGE | WM_DPICHANGED
    ) {
        RESCAN.set(true);
    }
    // SAFETY: forward unchanged USER32 arguments.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

struct Listener(HWND, HDEVNOTIFY);

impl Listener {
    fn new() -> Result<Self> {
        // SAFETY: the class and callback live for the process. USER32
        // copies the device-interface filter during registration.
        unsafe {
            let class = WNDCLASSW {
                hInstance: GetModuleHandleW(null()),
                lpfnWndProc: Some(listen),
                lpszClassName: w!("asciimural.Listener"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(UNSUPPORTED);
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
                return Err(UNSUPPORTED);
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
            Ok(Self(hwnd, subscription))
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: the pump owns both handles.
        unsafe {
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
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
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
    explorer: Explorer,
    slot: Slot,
    visible: bool,
}

impl Surface {
    fn attach(explorer: Explorer) -> Result<Self> {
        let slot = layout::select(&explorer.tree(null_mut())?).ok_or(UNSUPPORTED)?;
        let parent = slot.parent as HWND;
        // SAFETY: create a hidden child directly in its final parent. Class
        // and procedure live for the process; no borrowed creation data.
        unsafe {
            if slot.after == 0
                && GetWindowLongW(explorer.progman, GWL_EXSTYLE) as u32 & WS_EX_NOREDIRECTIONBITMAP
                    != 0
            {
                return Err(UNSUPPORTED);
            }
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
            let surface = Self {
                hwnd,
                explorer,
                slot,
                visible: false,
            };
            if SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0 {
                return Err(UNSUPPORTED);
            }
            log::info!(
                "Explorer: {} desktop",
                if slot.after == 0 { "classic" } else { "raised" }
            );
            Ok(surface)
        }
    }

    fn place(&self, pixels: Area) -> Result<()> {
        let parent = self.slot.parent as HWND;
        // SAFETY: map both signed corners to the verified shell parent's
        // client space. Only move our own child, never a shell window.
        unsafe {
            if !self.owned() || GetAncestor(self.hwnd, GA_PARENT) != parent {
                return Err(LOST);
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
        // SAFETY: this class stores a one-bit WM_PAINT flag, not a pointer.
        unsafe { self.owned() && SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0) != 0 }
    }

    fn owned(&self) -> bool {
        // SAFETY: compare IDs without dereferencing a potentially stale handle.
        unsafe { GetWindowThreadProcessId(self.hwnd, null_mut()) == GetCurrentThreadId() }
    }

    fn verify(&self) -> Result<()> {
        // SAFETY: reject destroyed or recycled windows before presentation.
        unsafe {
            if !self.owned()
                || GetAncestor(self.hwnd, GA_PARENT) != self.slot.parent as HWND
                || (self.visible && IsWindowVisible(self.hwnd) == 0)
                || !self
                    .slot
                    .verified(&self.explorer.tree(self.hwnd)?, self.hwnd as usize)
            {
                return Err(LOST);
            }
        }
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

pub(super) fn run(events: &Sender<Event>) -> Result<()> {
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
    let _listener = Listener::new()?;
    let explorer = Explorer::probe()?;
    let mut outputs = Outputs::default();
    let (send, frames) = mpsc::channel();
    let pump = Pump {
        frames: send,
        // SAFETY: this thread already has a queue. Only a wake-up, no pointers.
        wake: Box::new(move || unsafe { PostThreadMessageW(thread_id, WM_APP, 0, 0) != 0 }),
    };
    events.send(Event::Ready(pump)).map_err(|_| LOST)?;
    let mut scan = Some(Instant::now());
    let mut attempts = 0;
    let mut checked = Instant::now();
    loop {
        // SAFETY: MSG is writable, and only messages from this thread's
        // queue are dispatched. A periodic check catches sibling reorders
        // that don't send WM_WINDOWPOSCHANGED to the wallpaper itself.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return Ok(());
                }
                DispatchMessageW(&msg);
            }
        }
        if RESCAN.replace(false) {
            scan.get_or_insert_with(|| Instant::now() + Duration::from_millis(150));
        }
        if scan.is_some_and(|deadline| Instant::now() >= deadline) {
            // DisplayConfig and Explorer can settle at different times.
            // Never turn a failed query into an empty topology.
            let result = displays::query().and_then(|paths| {
                outputs.sync(paths, events, || Surface::attach(explorer), Surface::place)
            });
            match result {
                Ok(()) => {
                    scan = None;
                    attempts = 0;
                }
                Err(reason) if attempts < 4 => {
                    log::warn!("{reason} Retrying display scan.");
                    scan = Some(Instant::now() + Duration::from_millis(200 << attempts));
                    attempts += 1;
                }
                Err(reason) => return Err(reason),
            }
        }
        if scan.is_none() && (RECHECK.replace(false) || checked.elapsed() >= Duration::from_secs(1))
        {
            for (_, _, surface) in outputs.surfaces.values() {
                surface.verify()?;
            }
            checked = Instant::now();
        }
        for (id, (_, _, surface)) in &outputs.surfaces {
            if surface.damaged() {
                events.send(Event::Invalidate(*id)).map_err(|_| LOST)?;
            }
        }
        loop {
            match frames.try_recv() {
                Ok(Some((id, canvas))) => {
                    if let Some((_, pixels, surface)) = outputs.surfaces.get_mut(&id) {
                        if (pixels.width, pixels.height) == (canvas.width(), canvas.height()) {
                            surface.present(&canvas)?;
                        }
                        events
                            .send(Event::Presented(id, canvas))
                            .map_err(|_| LOST)?;
                    }
                }
                Ok(None) | Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => break,
            }
        }
        let wait = scan.map_or(1000, |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .clamp(1, 1000) as u32
        });
        // SAFETY: no kernel handles; wait for queue input or the safety check.
        if unsafe { MsgWaitForMultipleObjectsEx(0, null(), wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
            == WAIT_FAILED
        {
            return Err(LOST);
        }
    }
}
