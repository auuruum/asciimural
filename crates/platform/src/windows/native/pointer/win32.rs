//! Only the lightweight hook pump receives button/wheel notifications. It
//! never awaits Explorer, UI Automation, the renderer or the script host.

use std::cell::RefCell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::POINT as UiaPoint;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use super::{Desktop, Input, MAX_AGE, Point, Sample, locate};
use crate::{Area, Button, MouseMode, ScreenId};

const ACTIVE: Duration = Duration::from_millis(16);
const IDLE: Duration = Duration::from_millis(96);

impl Input {
    pub(in super::super) fn desktop(
        &self,
        pid: u32,
        icons: usize,
        host: usize,
        worker: usize,
        screens: Vec<(ScreenId, Area)>,
    ) {
        self.set_desktop(Some((
            Desktop {
                pid,
                icons,
                host,
                worker,
            },
            screens,
        )));
    }

    pub(in super::super) fn unavailable(&self) {
        self.set_desktop(None);
    }
}

pub(in super::super) fn start(input: Arc<Input>) {
    if let Err(e) = thread::Builder::new()
        .name("Wallpaper pointer".into())
        .spawn(move || sample(input))
    {
        log::warn!("Can't start Windows wallpaper pointer: {e}");
    }
}

#[derive(Clone, Copy)]
struct Hit {
    hwnd: usize,
    foreground: usize,
}

impl Hit {
    fn at(point: Point) -> Self {
        // SAFETY: query only; no messages to other threads or HWND ownership.
        unsafe {
            Self {
                hwnd: WindowFromPhysicalPoint(POINT {
                    x: point.0,
                    y: point.1,
                }) as usize,
                foreground: GetForegroundWindow() as usize,
            }
        }
    }

    fn same(self, other: Self) -> bool {
        (self.hwnd, self.foreground) == (other.hwnd, other.foreground)
    }
}

impl Desktop {
    fn list(self) -> Option<HWND> {
        let icons = self.icons as HWND;
        // SAFETY: identify only our current shell's unique desktop list. A
        // DefView in an ordinary Explorer window doesn't count.
        unsafe {
            if !self.owns(icons) || GetAncestor(icons, GA_ROOT) != self.host as HWND {
                return None;
            }
            let list = FindWindowExW(icons, null_mut(), w!("SysListView32"), null());
            (self.owns(list)
                && GetAncestor(list, GA_PARENT) == icons
                && FindWindowExW(icons, list, w!("SysListView32"), null()).is_null())
            .then_some(list)
        }
    }

    fn owns(self, hwnd: HWND) -> bool {
        let mut pid = 0;
        // SAFETY: writable PID; invalid HWNDs leave it zero.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        pid != 0 && pid == self.pid
    }

    fn candidate(self, hit: usize) -> bool {
        // Only these exact shell windows can yield a bare hit. Taskbars,
        // popups, icon editors, menus, widgets and other DefViews cannot.
        if [self.icons, self.host, self.worker].contains(&hit) {
            return true;
        }
        // SAFETY: when the root is unrelated, don't even query Explorer's
        // icon-list HWND. This is the common path over other apps.
        (unsafe { GetAncestor(hit as HWND, GA_ROOT) } as usize == self.host)
            && self.list().is_some_and(|list| list as usize == hit)
    }

    fn action_target(self, hit: Hit) -> bool {
        // In particular, do not report wheel input intended for a foreground
        // app even if the user's Windows scroll routing uses focus, not hover.
        if hit.foreground != self.host
            || !self.owns(hit.foreground as HWND)
            || !self.candidate(hit.hwnd)
        {
            return false;
        }
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: writable struct; zero requests foreground thread state.
        (unsafe { GetGUIThreadInfo(0, &mut gui) != 0 })
            && gui.hwndActive as usize == hit.foreground
            && gui.flags
                & (GUI_INMENUMODE | GUI_SYSTEMMENUMODE | GUI_POPUPMENUMODE | GUI_INMOVESIZE)
                == 0
            && (gui.hwndCapture.is_null() || self.list() == Some(gui.hwndCapture))
    }
}

struct Automation {
    uia: IUIAutomation2,
    cache: IUIAutomationCacheRequest,
}

impl Automation {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: called in the sampler's MTA; the interfaces stay there.
        unsafe {
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            // Provider timeouts cap the sampler's stall, not input age. In
            // particular Windows 10 rejects very low timeout values.
            uia.SetConnectionTimeout(250)?;
            uia.SetTransactionTimeout(250)?;
            let cache = uia.CreateCacheRequest()?;
            cache.SetAutomationElementMode(AutomationElementMode_None)?;
            cache.AddProperty(UIA_ControlTypePropertyId)?;
            cache.AddProperty(UIA_NativeWindowHandlePropertyId)?;
            Ok(Self { uia, cache })
        }
    }

    fn bare(&self, desktop: Desktop, point: Point, hit: Hit) -> bool {
        if !desktop.candidate(hit.hwnd) || !desktop.owns(hit.hwnd as HWND) {
            return false;
        }
        let Some(list) = desktop.list() else {
            return false;
        };
        // SAFETY: read-only hit testing; all interfaces belong to this MTA.
        // A visible list's background is the list itself, NOT a list item,
        // child element, a generic Pane, or a provider we can't identify.
        unsafe {
            if IsWindowVisible(list) == 0 {
                return hit.hwnd != list as usize;
            }
            self.uia
                .ElementFromPointBuildCache(
                    UiaPoint {
                        x: point.0,
                        y: point.1,
                    },
                    &self.cache,
                )
                .is_ok_and(|element| {
                    element.CachedControlType().ok() == Some(UIA_ListControlTypeId)
                        && element
                            .CachedNativeWindowHandle()
                            .is_ok_and(|hwnd| hwnd.0 == list)
                })
        }
    }
}

fn interactive_desktop() -> bool {
    // SAFETY: query the current input desktop without switching or attaching.
    // Fail closed on the lock/UAC desktop, access denial or an unknown name.
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return false;
        }
        let mut name = [0u16; 8];
        let ok =
            GetUserObjectInformationW(desktop, UOI_NAME, name.as_mut_ptr().cast(), 16, null_mut())
                != 0;
        CloseDesktop(desktop);
        ok && name[..7].iter().copied().eq("Default".encode_utf16()) && name[7] == 0
    }
}

fn screen_at(screens: &[(ScreenId, Area)], point: Point, bare: bool) -> Option<super::Location> {
    let located = locate(screens, point, bare)?;
    let (_, area) = screens.iter().find(|(id, _)| *id == located.id)?;
    // Reject an old geometry snapshot during the gap between a native display
    // change and Explorer's/topology's rescan. The sampler is PMv2-aware.
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: monitor handles are opaque and info is writable.
    let live = unsafe {
        let monitor = MonitorFromPoint(
            POINT {
                x: point.0,
                y: point.1,
            },
            MONITOR_DEFAULTTONULL,
        );
        !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0
    };
    let r = info.rcMonitor;
    (live
        && (r.left, r.top) == (area.x, area.y)
        && i64::from(r.right) - i64::from(r.left) == i64::from(area.width)
        && i64::from(r.bottom) - i64::from(r.top) == i64::from(area.height))
    .then_some(located)
}

#[derive(Clone, Copy)]
enum Action {
    Button(Button, bool),
    Wheel(f32, f32),
}

struct Press {
    action: Action,
    point: Point,
    hit: Hit,
    generation: u64,
    at: Instant,
}

struct HookState {
    bridge: Arc<Input>,
    // None is a coalesced wake-up, not a queued global cursor position.
    actions: mpsc::SyncSender<Option<Press>>,
    motion_pending: Arc<AtomicBool>,
    overflow: Arc<AtomicBool>,
}

thread_local! {
    static HOOK: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

unsafe extern "system" fn mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let msg = wp as u32;
    if code == HC_ACTION as i32 && msg == WM_MOUSEMOVE {
        HOOK.with_borrow(|hook| {
            if let Some(hook) = hook
                && !hook.motion_pending.swap(true, Ordering::AcqRel)
                && hook.actions.try_send(None).is_err()
            {
                hook.motion_pending.store(false, Ordering::Release);
            }
        });
    } else if code == HC_ACTION as i32
        && matches!(
            msg,
            WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_MBUTTONDOWN
                | WM_MBUTTONUP
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
        )
    {
        HOOK.with_borrow(|hook| {
            let Some(hook) = hook else { return };
            let Ok(s) = hook.bridge.state.try_lock() else {
                return;
            };
            if s.mode == MouseMode::Off || s.stopped {
                return;
            }
            let Some((desktop, _)) = &s.desktop else {
                return;
            };
            let (desktop, generation) = (*desktop, s.generation);
            drop(s);
            // SAFETY: USER32 supplies this record for HC_ACTION only. The
            // bridge gate is checked before reading any of it, even while
            // the sampler is still tearing down the hook.
            let record = unsafe { &*(lp as *const MSLLHOOKSTRUCT) };
            if record.flags & LLMHF_INJECTED != 0 {
                return;
            }
            // App positions never enter the action queue. Do not decode their
            // button/wheel data, or make accessibility calls in the hook.
            let point = (record.pt.x, record.pt.y);
            let hit = Hit::at(point);
            if !desktop.action_target(hit) {
                return;
            }
            // SAFETY: use the native timestamp, including u32 wrap, to reject
            // messages already delayed before this hook got to run.
            let age = Duration::from_millis(u64::from(
                (unsafe { GetTickCount64() } as u32).wrapping_sub(record.time),
            ));
            let Some(at) = Instant::now().checked_sub(age).filter(|_| age <= MAX_AGE) else {
                return;
            };
            let delta = || f32::from((record.mouseData >> 16) as i16) / 120.0;
            let action = match msg {
                WM_LBUTTONDOWN | WM_LBUTTONUP => {
                    Action::Button(Button::Left, msg == WM_LBUTTONDOWN)
                }
                WM_RBUTTONDOWN | WM_RBUTTONUP => {
                    Action::Button(Button::Right, msg == WM_RBUTTONDOWN)
                }
                WM_MBUTTONDOWN | WM_MBUTTONUP => {
                    Action::Button(Button::Middle, msg == WM_MBUTTONDOWN)
                }
                WM_MOUSEWHEEL => Action::Wheel(0.0, -delta()),
                WM_MOUSEHWHEEL => Action::Wheel(delta(), 0.0),
                _ => return,
            };
            if hook
                .actions
                .try_send(Some(Press {
                    action,
                    point,
                    hit,
                    generation,
                    at,
                }))
                .is_err()
            {
                hook.overflow.store(true, Ordering::Release);
            }
        });
    }
    // SAFETY: always forward the exact notification. Never consume a click,
    // acquire mouse capture, synthesize or replay input, or install a key hook.
    unsafe { CallNextHookEx(null_mut(), code, wp, lp) }
}

unsafe extern "system" fn foreground(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    HOOK.with_borrow(|hook| {
        if let Some(hook) = hook {
            hook.bridge.invalidate();
        }
    });
}

struct Hook(Arc<OwnedHandle>);

impl Hook {
    fn start(state: HookState) -> Option<Self> {
        // SAFETY: create and take sole ownership of a fresh, unnamed event.
        let stop = unsafe {
            let handle = CreateEventW(null(), 1, 0, null());
            if handle.is_null() {
                return None;
            }
            Arc::new(OwnedHandle::from_raw_handle(handle))
        };
        let waiter = Arc::clone(&stop);
        let (ready, pump) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("Wallpaper mouse hook".into())
            .spawn(move || {
                HOOK.replace(Some(state));
                // SAFETY: both callbacks and their state live on this thread.
                // No foreign window handlers are installed by this pump.
                unsafe {
                    PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE);
                    let events = SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        null_mut(),
                        Some(foreground),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    );
                    let mouse = if events.is_null() {
                        null_mut()
                    } else {
                        SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), GetModuleHandleW(null()), 0)
                    };
                    if ready.send(!mouse.is_null()).is_ok() && !mouse.is_null() {
                        pump_until(&waiter);
                    }
                    if !mouse.is_null() {
                        UnhookWindowsHookEx(mouse);
                    }
                    if !events.is_null() {
                        UnhookWinEvent(events);
                    }
                }
            })
            .ok()?;
        pump.recv().ok()?.then_some(Self(stop))
    }
}

fn pump_until(stop: &OwnedHandle) {
    let handle = stop.as_raw_handle();
    // SAFETY: stop is live until this function returns; only this thread's
    // queue is read. Bound the drain so mouse floods don't delay teardown.
    unsafe {
        let mut msg = MSG::default();
        while MsgWaitForMultipleObjectsEx(1, &handle, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            == WAIT_OBJECT_0 + 1
        {
            for _ in 0..64 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    return;
                }
                DispatchMessageW(&msg);
            }
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: signal only our event (never a possibly recycled thread ID).
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

fn sample(bridge: Arc<Input>) {
    // SAFETY: this dedicated thread has no COM apartment yet and creates no
    // windows. Drop the automation interfaces before calling CoUninitialize.
    unsafe {
        if SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null()
            || CoInitializeEx(None, COINIT_MULTITHREADED).is_err()
        {
            log::warn!("Can't initialize Windows desktop hit testing.");
            return;
        }
        match Automation::new() {
            Ok(uia) => track(&bridge, &uia),
            Err(e) => log::warn!("Can't initialize Windows desktop hit testing: {e}"),
        }
        CoUninitialize();
    }
}

#[cfg(test)]
#[test]
fn desktop_hit_tester_initializes_on_windows() {
    // SAFETY: this test initializes its own COM apartment and drops the
    // interfaces before uninitializing. No live desktop access is needed.
    let result = unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let result = Automation::new().map(drop);
        CoUninitialize();
        result
    };
    result.unwrap();
}

#[cfg(test)]
#[test]
#[ignore = "needs an unlocked Explorer desktop with icons and bare space visible"]
fn native_explorer_distinguishes_icons_from_bare_space() {
    let (pid, icons, host) = super::super::shell::probe_icons().unwrap();
    let desktop = Desktop {
        pid,
        icons,
        host,
        worker: host,
    };
    // SAFETY: this test thread owns its COM apartment; all operations are
    // read-only. Query only positions and control types, not icon names.
    let (bare, icon_rejected) = unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let uia = Automation::new().unwrap();
        let list = desktop.list().expect("desktop icon list");
        let mut r = windows_sys::Win32::Foundation::RECT::default();
        assert_ne!(GetWindowRect(list, &mut r), 0);
        let bare = (1..=10).any(|x| {
            (1..=6).any(|y| {
                let p = (
                    r.left + (r.right - r.left) * x / 11,
                    r.top + (r.bottom - r.top) * y / 7,
                );
                uia.bare(desktop, p, Hit::at(p))
            })
        });
        let list_hwnd = windows::Win32::Foundation::HWND(list);
        let list_element = uia.uia.ElementFromHandle(list_hwnd).unwrap();
        let walker = uia.uia.ControlViewWalker().unwrap();
        let mut child = walker.GetFirstChildElement(&list_element).ok();
        let mut icon_rejected = false;
        for _ in 0..32 {
            let Some(element) = child.take() else { break };
            if element.CurrentControlType().ok() == Some(UIA_ListItemControlTypeId)
                && let Ok(rect) = element.CurrentBoundingRectangle()
            {
                let p = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
                let hit = Hit::at(p);
                if hit.hwnd == list as usize {
                    icon_rejected = !uia.bare(desktop, p, hit);
                    if icon_rejected {
                        break;
                    }
                }
            }
            child = walker.GetNextSiblingElement(&element).ok();
        }
        drop((walker, list_element, child, uia));
        CoUninitialize();
        (bare, icon_rejected)
    };
    assert!(
        bare,
        "couldn't confirm exposed bare space; show the desktop first"
    );
    assert!(icon_rejected, "couldn't confirm an exposed desktop icon");
}

fn track(bridge: &Arc<Input>, uia: &Automation) {
    let mut previous = None;
    loop {
        let state = bridge.state.lock().unwrap();
        let state = bridge
            .changed
            .wait_while(state, |s| {
                !s.stopped && (s.mode == MouseMode::Off || s.desktop.is_none())
            })
            .unwrap();
        if state.stopped {
            return;
        }
        drop(state);
        let (send, actions) = mpsc::sync_channel(16);
        let overflow = Arc::new(AtomicBool::new(false));
        let motion_pending = Arc::new(AtomicBool::new(false));
        let mut hook = Hook::start(HookState {
            bridge: Arc::clone(bridge),
            actions: send,
            motion_pending: Arc::clone(&motion_pending),
            overflow: Arc::clone(&overflow),
        });
        if hook.is_some() {
            log::debug!("Watching Windows desktop mouse; no wallpaper keyboard input.");
        } else {
            log::warn!("Can't observe Windows desktop mouse buttons and wheel.");
        }
        let mut action = None;
        let mut proof: Option<(u64, Point, Hit, Instant)> = None;
        loop {
            let (mode, generation, desktop, screens) = {
                let s = bridge.state.lock().unwrap();
                let Some((desktop, screens)) = &s.desktop else {
                    break;
                };
                if s.stopped || s.mode == MouseMode::Off {
                    break;
                }
                (s.mode, s.generation, *desktop, screens.clone())
            };
            if overflow.swap(false, Ordering::AcqRel) {
                bridge.invalidate();
                continue;
            }
            let at = Instant::now();
            let allowed = interactive_desktop();
            for notice in action.take().into_iter().chain(actions.try_iter()).take(16) {
                let Some(press) = notice else {
                    motion_pending.store(false, Ordering::Release);
                    continue;
                };
                if !allowed || press.generation != generation || press.at.elapsed() > MAX_AGE {
                    continue;
                }
                // A delayed query alone cannot prove the point was bare at
                // capture (e.g. an icon disappeared after being clicked).
                // Require a recent exact-point observation from before it.
                if proof.is_some_and(|(stamp, point, hit, verified)| {
                    stamp == generation
                        && point == press.point
                        && hit.same(press.hit)
                        && verified <= press.at
                        && press.at - verified <= MAX_AGE * 2
                }) && press.hit.same(Hit::at(press.point))
                    && uia.bare(desktop, press.point, press.hit)
                    && press.hit.same(Hit::at(press.point))
                    && desktop.action_target(press.hit)
                    && interactive_desktop()
                    && let Some(p) = screen_at(&screens, press.point, true)
                {
                    let event = match press.action {
                        Action::Button(b, down) => Sample::Button(p, b, down),
                        Action::Wheel(dx, dy) => Sample::Wheel(p, dx, dy),
                    };
                    bridge.submit(generation, event, press.at);
                } else {
                    // A change under a queued action also ends any desktop drag.
                    bridge.submit(generation, Sample::Hover(None), at);
                    previous = None;
                }
            }
            let mut next_proof = None;
            let mut cursor = POINT::default();
            // SAFETY: write the full signed physical coordinates, not DIPs or
            // the truncated 16-bit coordinates of a packed mouse message.
            let location = if allowed && unsafe { GetPhysicalCursorPos(&mut cursor) } != 0 {
                let point = (cursor.x, cursor.y);
                let hit = Hit::at(point);
                let bare = uia.bare(desktop, point, hit) && hit.same(Hit::at(point));
                if bare {
                    next_proof = Some((generation, point, hit, Instant::now()));
                }
                screen_at(&screens, point, bare).filter(|p| p.bare || mode == MouseMode::Everywhere)
            } else {
                None
            };
            // Revalidate after an out-of-process call; don't publish across a
            // desktop switch even if the poll began on the ordinary desktop.
            let location = location.filter(|_| interactive_desktop());
            proof = location.filter(|p| p.bare).and(next_proof);
            let changed = previous != Some((generation, location));
            if changed {
                bridge.submit(generation, Sample::Hover(location), Instant::now());
                previous = Some((generation, location));
            }
            let delay = if changed { ACTIVE } else { IDLE };
            if hook.is_some() {
                let sampled = Instant::now();
                action = match actions.recv_timeout(delay) {
                    Ok(notice) => Some(notice),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        hook.take();
                        bridge.invalidate();
                        log::warn!(
                            "Windows mouse hook stopped; buttons and wheel are unavailable."
                        );
                        None
                    }
                };
                if matches!(action, Some(None)) {
                    // Wake quickly when the cursor starts moving from rest,
                    // without calling UI Automation at the device report rate.
                    thread::sleep(ACTIVE.saturating_sub(sampled.elapsed()));
                }
            } else {
                thread::sleep(delay);
            }
        }
    }
}
