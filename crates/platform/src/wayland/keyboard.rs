//! Routes compositor keyboard focus to an opted-in wallpaper after a click.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keymap, Keysym, Modifiers, RawModifiers,
};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{KeyboardInteractivity, SurfaceKind};
use wayland_client::protocol::{wl_keyboard, wl_surface};
use wayland_client::{Connection, Proxy, QueueHandle};
use xkbcommon::xkb;

use super::State;
use crate::{Key, KeyboardEvent, MouseMode, ScreenId};

type Device = wl_keyboard::WlKeyboard;
const CLICK_FOCUS_WINDOW: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct Keyboard {
    device: Option<Device>,
    // The compositor can report focus before or after the click's pointer frame.
    focused: Option<ScreenId>,
    clicked: Option<(ScreenId, Instant)>,
    keymap: Option<xkb::Keymap>,
    layout: u32,
    pressed: HashMap<u32, Key>,
}

impl Keyboard {
    fn active(&self) -> Option<ScreenId> {
        self.focused
            .filter(|id| self.clicked.is_some_and(|(clicked, _)| clicked == *id))
    }

    fn leave(&mut self, id: ScreenId) {
        if self.focused == Some(id) {
            self.focused = None;
        }
        if self.clicked.is_some_and(|(clicked, _)| clicked == id) {
            self.clicked = None;
        }
    }
}

impl State {
    pub(super) fn disarm_keyboard(&mut self) {
        let active = self.keyboard.active();
        self.keyboard.clicked = None;
        self.keyboard.pressed.clear();
        if let Some(id) = active {
            self.host.keyboard(id, KeyboardEvent::Left);
        }
    }

    pub(super) fn drop_keyboard(&mut self) {
        self.disarm_keyboard();
        self.keyboard.focused = None;
        self.keyboard.keymap = None;
        self.keyboard.layout = 0;
        if let Some(device) = self.keyboard.device.take()
            && device.version() >= 3
        {
            device.release();
        }
    }

    pub(super) fn apply_keyboard_mode(&mut self) {
        let supported = |v: &super::View| matches!(v.layer.kind(), SurfaceKind::Wlr(layer) if layer.version() >= 4);
        let seat = self.pointer.as_ref().map(|(seat, _)| seat);
        let needed = self.mouse != MouseMode::Off
            && seat
                .and_then(|s| self.seats.info(s))
                .is_some_and(|s| s.has_keyboard)
            && self
                .views
                .iter()
                .any(|v| supported(v) && self.host.wants_keyboard(v.id));
        if !needed {
            self.drop_keyboard();
        } else if self.keyboard.device.is_none()
            && let Some(seat) = seat
        {
            match self.seats.get_keyboard(&self.qh, seat, None) {
                Ok(device) => self.keyboard.device = Some(device),
                Err(e) => log::warn!("keyboard unavailable: {e}"),
            }
        }
        for v in &mut self.views {
            let on =
                self.keyboard.device.is_some() && supported(v) && self.host.wants_keyboard(v.id);
            if on == v.keyboard_on {
                continue;
            }
            v.keyboard_on = on;
            v.layer.set_keyboard_interactivity(if on {
                KeyboardInteractivity::OnDemand
            } else {
                KeyboardInteractivity::None
            });
            v.layer.commit();
        }
        if self
            .keyboard
            .clicked
            .is_some_and(|(id, _)| !self.views.iter().any(|v| v.id == id && v.keyboard_on))
        {
            self.disarm_keyboard();
        }
    }

    pub(super) fn keyboard_click(&mut self, i: usize) {
        let v = &self.views[i];
        let clicked = (v.keyboard_on && self.host.wants_keyboard(v.id)).then_some(v.id);
        if self.keyboard.clicked.map(|(id, _)| id) != clicked {
            self.disarm_keyboard();
        }
        self.keyboard.clicked = clicked.map(|id| (id, Instant::now()));
    }

    fn keyboard_target(&self, device: &Device) -> Option<ScreenId> {
        if self.mouse == MouseMode::Off || self.keyboard.device.as_ref() != Some(device) {
            return None;
        }
        self.keyboard
            .active()
            .filter(|&id| self.host.wants_keyboard(id))
    }
}

impl KeyboardHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &Device,
        surface: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        if self.keyboard.device.as_ref() != Some(device) {
            return;
        }
        // Never forward the held keys supplied in an enter event. Those
        // presses could have happened before this wallpaper was focused.
        let focused = self
            .view_of(surface)
            .filter(|&i| self.views[i].keyboard_on)
            .map(|i| self.views[i].id);
        if let Some(old) = self.keyboard.focused.filter(|&old| Some(old) != focused) {
            self.keyboard_leave(old);
        }
        if self.keyboard.focused != focused
            && !self
                .keyboard
                .clicked
                .is_some_and(|(id, at)| Some(id) == focused && at.elapsed() <= CLICK_FOCUS_WINDOW)
        {
            self.keyboard.clicked = None;
        }
        self.keyboard.focused = focused;
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &Device,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if self.keyboard.device.as_ref() == Some(device)
            && let Some(i) = self.view_of(surface)
        {
            self.keyboard_leave(self.views[i].id);
        }
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &Device,
        _: u32,
        event: KeyEvent,
    ) {
        let Some(id) = self.keyboard_target(device) else {
            return;
        };
        if let std::collections::hash_map::Entry::Vacant(slot) =
            self.keyboard.pressed.entry(event.raw_code)
        {
            let code = xkb::Keycode::new(event.raw_code.saturating_add(8));
            let sym = self
                .keyboard
                .keymap
                .as_ref()
                .and_then(|map| {
                    map.key_get_syms_by_level(code, self.keyboard.layout, 0)
                        .first()
                })
                .copied()
                .unwrap_or(event.keysym);
            let key = key_from_sym(sym);
            slot.insert(key);
            self.host.keyboard(id, KeyboardEvent::Down(key));
        }
        if let Some(text) = event.utf8 {
            for ch in text.chars().filter(|ch| !ch.is_control()) {
                self.host.keyboard(id, KeyboardEvent::Text(ch));
            }
        }
    }

    fn repeat_key(
        &mut self,
        conn: &Connection,
        qh: &QueueHandle<Self>,
        device: &Device,
        serial: u32,
        event: KeyEvent,
    ) {
        if self.keyboard.pressed.contains_key(&event.raw_code) {
            self.press_key(conn, qh, device, serial, event);
        }
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &Device,
        _: u32,
        event: KeyEvent,
    ) {
        if let Some(id) = self.keyboard_target(device)
            && let Some(key) = self.keyboard.pressed.remove(&event.raw_code)
        {
            self.host.keyboard(id, KeyboardEvent::Up(key));
        }
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &Device,
        _: u32,
        _: Modifiers,
        _: RawModifiers,
        layout: u32,
    ) {
        if self.keyboard.device.as_ref() == Some(device) {
            self.keyboard.layout = layout;
        }
    }

    fn update_keymap(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &Device,
        keymap: Keymap<'_>,
    ) {
        if self.keyboard.device.as_ref() == Some(device) {
            self.keyboard.keymap = xkb::Keymap::new_from_string(
                &xkb::Context::new(xkb::CONTEXT_NO_FLAGS),
                keymap.as_string(),
                xkb::KEYMAP_FORMAT_TEXT_V1,
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            );
        }
    }
}

impl State {
    fn keyboard_leave(&mut self, id: ScreenId) {
        if self.keyboard.active() == Some(id) {
            self.keyboard.pressed.clear();
            self.host.keyboard(id, KeyboardEvent::Left);
        }
        self.keyboard.leave(id);
    }
}

fn key_from_sym(sym: Keysym) -> Key {
    match sym {
        Keysym::Escape => Key::Escape,
        Keysym::Return | Keysym::KP_Enter => Key::Enter,
        Keysym::Tab | Keysym::ISO_Left_Tab => Key::Tab,
        Keysym::BackSpace => Key::Backspace,
        Keysym::Delete => Key::Delete,
        Keysym::Insert => Key::Insert,
        Keysym::Left => Key::Left,
        Keysym::Right => Key::Right,
        Keysym::Up => Key::Up,
        Keysym::Down => Key::Down,
        Keysym::Home => Key::Home,
        Keysym::End => Key::End,
        Keysym::Page_Up => Key::PageUp,
        Keysym::Page_Down => Key::PageDown,
        _ if (Keysym::F1.raw()..=Keysym::F12.raw()).contains(&sym.raw()) => {
            Key::F((sym.raw() - Keysym::F1.raw() + 1) as u8)
        }
        _ => sym
            .key_char()
            .filter(|ch| !ch.is_control())
            .and_then(|ch| ch.to_lowercase().next())
            .map_or(Key::Other, Key::Char),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_and_compositor_focus_are_both_required_on_the_same_screen() {
        let mut keys = Keyboard {
            focused: Some(1),
            ..Keyboard::default()
        };
        assert_eq!(keys.active(), None);
        keys.clicked = Some((2, Instant::now()));
        assert_eq!(keys.active(), None);
        keys.leave(1);
        assert_eq!(keys.active(), None);
        keys.focused = Some(2);
        assert_eq!(keys.active(), Some(2));
        keys.leave(2);
        keys.focused = Some(2);
        assert_eq!(keys.active(), None, "refocusing requires another click");
    }
}
