//! The Explorer tree is private, not a Win32 contract. See
//! docs/research/windows/desktop.md. Never reposition a shell window.

use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::time::{Duration, Instant};

use asciimural_render_cpu::Canvas;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WAIT_FAILED, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use super::super::layout::{self, Kind, Slot, Window};
use super::{Event, PRIMARY, Pump, Screen};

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
    static INVALID: Cell<bool> = const { Cell::new(false) };
    static RECHECK: Cell<bool> = const { Cell::new(false) };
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
                INVALID.set(true);
                0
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
    fn attach(screen: &Screen) -> Result<Self> {
        let explorer = Explorer::probe()?;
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
            let class = WNDCLASSW {
                hInstance: instance,
                lpfnWndProc: Some(procedure),
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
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
            let mut origin = POINT::default();
            let mut bounds = RECT::default();
            let (width, height) = (screen.width as i32, screen.height as i32);
            if ScreenToClient(parent, &mut origin) == 0
                || GetClientRect(parent, &mut bounds) == 0
                || origin.x < 0
                || origin.y < 0
                || bounds.right - origin.x < width
                || bounds.bottom - origin.y < height
                || SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0
                || SetWindowPos(
                    hwnd,
                    slot.after as HWND,
                    origin.x,
                    origin.y,
                    width,
                    height,
                    SWP_NOACTIVATE,
                ) == 0
            {
                return Err(UNSUPPORTED);
            }
            surface.verify()?;
            log::info!(
                "Explorer: {} desktop",
                if slot.after == 0 { "classic" } else { "raised" }
            );
            Ok(surface)
        }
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
    let (width, height, thread_id) = unsafe {
        if SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null() {
            return Err(UNSUPPORTED);
        }
        (
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
            GetCurrentThreadId(),
        )
    };
    if width <= 0 || height <= 0 {
        return Err(UNSUPPORTED);
    }
    let screen = Screen {
        id: PRIMARY,
        name: "primary".into(),
        description: "Windows primary display".into(),
        width: width as u32,
        height: height as u32,
        area: None,
        refresh_mhz: None,
    };
    let mut surface = Surface::attach(&screen)?;
    let (send, frames) = mpsc::channel();
    let pump = Pump {
        frames: send,
        // SAFETY: this thread already has a queue. Only a wake-up, no pointers.
        wake: Box::new(move || unsafe { PostThreadMessageW(thread_id, WM_APP, 0, 0) != 0 }),
    };
    events
        .send(Event::Attached(screen, pump))
        .map_err(|_| LOST)?;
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
        if RECHECK.replace(false) || checked.elapsed() >= Duration::from_secs(1) {
            surface.verify()?;
            checked = Instant::now();
        }
        if INVALID.replace(false) {
            events.send(Event::Invalidate).map_err(|_| LOST)?;
        }
        match frames.try_recv() {
            Ok(Some(canvas)) => {
                surface.present(&canvas)?;
                events.send(Event::Presented(canvas)).map_err(|_| LOST)?;
            }
            Ok(None) | Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) => {}
        }
        // SAFETY: no kernel handles; wait for queue input or the safety check.
        if unsafe { MsgWaitForMultipleObjectsEx(0, null(), 1000, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
            == WAIT_FAILED
        {
            return Err(LOST);
        }
    }
}
