//! Session notifications belong to the hidden listener, not Explorer's HWNDs.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, POWERBROADCAST_SETTING,
    PowerSettingRegisterNotification, PowerSettingUnregisterNotification,
};
use windows_sys::Win32::System::RemoteDesktop::*;
use windows_sys::Win32::System::SystemServices::GUID_SESSION_DISPLAY_STATUS;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::super::session::Session;

thread_local! {
    static STATE: Cell<Session> = Cell::new(Session::default());
    static QUERY: Cell<bool> = const { Cell::new(true) };
    static INTERRUPTED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn suspended() -> bool {
    STATE.get().suspended()
}

/// Don't miss a whole suspend/resume pair in one batch of messages.
pub(super) fn interrupted() -> bool {
    INTERRUPTED.replace(false)
}

fn update(state: Session) {
    if state.suspended() {
        INTERRUPTED.set(true);
    }
    STATE.set(state);
}

pub(super) fn broadcast(msg: u32, kind: u32) {
    let mut state = STATE.get();
    match (msg, kind) {
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => state.locked = Some(true),
        (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => {
            state.locked = Some(false);
            if state.disconnected {
                QUERY.set(true);
            }
        }
        (
            WM_WTSSESSION_CHANGE,
            WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT | WTS_SESSION_LOGOFF,
        ) => {
            state.disconnected = true;
        }
        (WM_WTSSESSION_CHANGE, WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT) => {
            // Reconnection alone is not evidence that the desktop is unlocked.
            QUERY.set(true);
        }
        (WM_POWERBROADCAST, PBT_APMSUSPEND) => state.sleeping = true,
        (
            WM_POWERBROADCAST,
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_APMRESUMECRITICAL,
        ) => {
            state.sleeping = false;
            QUERY.set(true);
        }
        _ => return,
    }
    update(state);
}

const DISPLAY: u32 = WM_APP + 1;

pub(super) fn message(msg: &MSG) {
    if msg.hwnd.is_null() && msg.message == DISPLAY {
        let mut state = STATE.get();
        state.display(msg.wParam as u32);
        update(state);
    }
}

unsafe extern "system" fn display_changed(
    context: *const c_void,
    kind: u32,
    data: *const c_void,
) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !data.is_null() {
        // SAFETY: PowrProf supplies the registered display setting for the
        // duration of this callback. Copy only its DWORD, never queue a pointer.
        unsafe {
            let setting = data.cast::<POWERBROADCAST_SETTING>();
            if (*setting).DataLength == size_of::<u32>() as u32 {
                let value = (&raw const (*setting).Data).cast::<u32>().read_unaligned();
                PostThreadMessageW(context as usize as u32, DISPLAY, value as usize, 0);
            }
        }
    }
    0
}

pub(super) struct Notifications {
    hwnd: HWND,
    registered: bool,
    display: HPOWERNOTIFY,
    retry: Option<Instant>,
}

impl Notifications {
    pub fn new(hwnd: HWND) -> Self {
        let mut this = Self {
            hwnd,
            registered: false,
            display: 0,
            retry: None,
        };
        this.refresh_if_due(Instant::now());
        if this.retry.is_some() {
            log::warn!("Can't confirm Windows session state or power notifications; retrying.");
        }
        this
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.retry
    }

    pub fn refresh_if_due(&mut self, now: Instant) {
        if !QUERY.get() && self.retry.is_none_or(|t| t > now) {
            return;
        }
        self.retry = None;
        // SAFETY: the listener outlives both registrations. PowrProf copies
        // the callback and its context (a thread ID, not a Rust reference).
        unsafe {
            if !self.registered {
                self.registered =
                    WTSRegisterSessionNotification(self.hwnd, NOTIFY_FOR_THIS_SESSION) != 0;
                QUERY.set(true);
            }
            if self.display == 0 {
                let mut handle = null_mut();
                let mut recipient = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
                    Callback: Some(display_changed),
                    Context: GetCurrentThreadId() as usize as *mut c_void,
                };
                if PowerSettingRegisterNotification(
                    &GUID_SESSION_DISPLAY_STATUS,
                    DEVICE_NOTIFY_CALLBACK,
                    (&raw mut recipient).cast(),
                    &mut handle,
                ) == 0
                {
                    self.display = handle as HPOWERNOTIFY;
                }
            }
        }
        if QUERY.replace(false) || STATE.get().locked.is_none() || STATE.get().disconnected {
            let mut state = STATE.get();
            state.monitoring = self.registered;
            if let Some(snapshot) = query() {
                state.locked = Some(snapshot.locked);
                state.disconnected = snapshot.disconnected;
            } else {
                state.locked = None;
            }
            update(state);
        }
        if !self.registered
            || self.display == 0
            || STATE.get().locked.is_none()
            || STATE.get().disconnected
        {
            self.retry = Some(now + Duration::from_secs(2));
        }
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        // SAFETY: each successful registration is released exactly once.
        unsafe {
            if self.registered {
                WTSUnRegisterSessionNotification(self.hwnd);
            }
            if self.display != 0 {
                PowerSettingUnregisterNotification(self.display);
            }
        }
    }
}

pub(super) struct Snapshot {
    pub(super) locked: bool,
    pub(super) disconnected: bool,
}

pub(super) fn query() -> Option<Snapshot> {
    let mut buffer = null_mut();
    let mut bytes = 0;
    // SAFETY: WTS allocates the requested structure. Check its size and
    // discriminant before accessing level 1; free on every successful query.
    unsafe {
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        ) == 0
            || buffer.is_null()
        {
            return None;
        }
        let info = buffer.cast::<WTSINFOEXW>();
        let result = if bytes as usize >= size_of::<WTSINFOEXW>() && (*info).Level == 1 {
            let level = &(*info).Data.WTSInfoExLevel1;
            match level.SessionFlags as u32 {
                WTS_SESSIONSTATE_LOCK | WTS_SESSIONSTATE_UNLOCK => Some(Snapshot {
                    locked: level.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK,
                    disconnected: level.SessionState != WTSActive,
                }),
                _ => None,
            }
        } else {
            None
        };
        WTSFreeMemory(buffer.cast());
        result
    }
}
