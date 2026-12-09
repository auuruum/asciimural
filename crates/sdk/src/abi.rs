//! How events travel from the host to `am_event`: an event kind and three
//! numbers. The host encodes with [`encode`], the script decodes with
//! [`decode`]. Specified in `docs/script-abi.md`.

use crate::{Button, Event, Key};

/// Event kinds passed to `am_event`.
pub mod kind {
    pub const MOUSE_MOVE: u32 = 1;
    pub const MOUSE_LEAVE: u32 = 2;
    pub const MOUSE_DOWN: u32 = 3;
    pub const MOUSE_UP: u32 = 4;
    pub const SCROLL: u32 = 5;
    pub const KEY_DOWN: u32 = 6;
    pub const KEY_UP: u32 = 7;
    pub const TEXT: u32 = 8;
    pub const KEYBOARD_LEAVE: u32 = 9;
}

/// Key codes above the Unicode range name keys that don't type a character.
pub const NAMED_KEY: u32 = 0x11_0000;
/// `NAMED_KEY + FUNCTION_KEY + n` is F*n*.
pub const FUNCTION_KEY: u32 = 0x100;
const NAMED: [Key; 15] = [
    Key::Other,
    Key::Escape,
    Key::Enter,
    Key::Tab,
    Key::Backspace,
    Key::Delete,
    Key::Insert,
    Key::Left,
    Key::Right,
    Key::Up,
    Key::Down,
    Key::Home,
    Key::End,
    Key::PageUp,
    Key::PageDown,
];

pub fn decode_key(code: u32) -> Key {
    if code < NAMED_KEY {
        return char::from_u32(code).map_or(Key::Other, Key::Char);
    }
    let n = code - NAMED_KEY;
    if (FUNCTION_KEY + 1..=FUNCTION_KEY + 12).contains(&n) {
        return Key::F((n - FUNCTION_KEY) as u8);
    }
    NAMED.get(n as usize).copied().unwrap_or(Key::Other)
}

fn decode_button(code: u32) -> Button {
    match code {
        1 => Button::Right,
        2 => Button::Middle,
        _ => Button::Left,
    }
}

pub fn decode(kind: u32, a: f32, b: f32, code: u32) -> Option<Event> {
    Some(match kind {
        kind::MOUSE_MOVE => Event::MouseMove { col: a, row: b },
        kind::MOUSE_LEAVE => Event::MouseLeave,
        kind::MOUSE_DOWN => Event::MouseDown {
            button: decode_button(code),
            col: a,
            row: b,
        },
        kind::MOUSE_UP => Event::MouseUp {
            button: decode_button(code),
            col: a,
            row: b,
        },
        kind::SCROLL => Event::Scroll { dx: a, dy: b },
        kind::KEY_DOWN => Event::KeyDown(decode_key(code)),
        kind::KEY_UP => Event::KeyUp(decode_key(code)),
        kind::TEXT => Event::Text(char::from_u32(code)?),
        kind::KEYBOARD_LEAVE => Event::KeyboardLeave,
        _ => return None,
    })
}

fn encode_button(b: Button) -> u32 {
    match b {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
    }
}

pub fn encode_key(key: Key) -> u32 {
    match key {
        Key::Char(c) => c as u32,
        Key::F(n) if (1..=12).contains(&n) => NAMED_KEY + FUNCTION_KEY + u32::from(n),
        other => NAMED_KEY + NAMED.iter().position(|k| *k == other).unwrap_or(0) as u32,
    }
}

/// The arguments of `am_event` for `event`: kind, a, b, code.
pub fn encode(event: Event) -> (u32, f32, f32, u32) {
    match event {
        Event::MouseMove { col, row } => (kind::MOUSE_MOVE, col, row, 0),
        Event::MouseLeave => (kind::MOUSE_LEAVE, 0.0, 0.0, 0),
        Event::MouseDown { button, col, row } => {
            (kind::MOUSE_DOWN, col, row, encode_button(button))
        }
        Event::MouseUp { button, col, row } => (kind::MOUSE_UP, col, row, encode_button(button)),
        Event::Scroll { dx, dy } => (kind::SCROLL, dx, dy, 0),
        Event::KeyDown(k) => (kind::KEY_DOWN, 0.0, 0.0, encode_key(k)),
        Event::KeyUp(k) => (kind::KEY_UP, 0.0, 0.0, encode_key(k)),
        Event::Text(c) => (kind::TEXT, 0.0, 0.0, c as u32),
        Event::KeyboardLeave => (kind::KEYBOARD_LEAVE, 0.0, 0.0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_events() {
        assert_eq!(
            decode(kind::MOUSE_DOWN, 1.0, 2.0, 1),
            Some(Event::MouseDown {
                button: Button::Right,
                col: 1.0,
                row: 2.0
            })
        );
        assert_eq!(
            decode(kind::KEY_DOWN, 0.0, 0.0, 'q' as u32),
            Some(Event::KeyDown(Key::Char('q')))
        );
        assert_eq!(
            decode(kind::KEY_UP, 0.0, 0.0, NAMED_KEY + 9),
            Some(Event::KeyUp(Key::Up))
        );
        assert_eq!(decode_key(NAMED_KEY + FUNCTION_KEY + 12), Key::F(12));
        assert_eq!(decode_key(NAMED_KEY + 999), Key::Other);
        assert_eq!(decode(kind::TEXT, 0.0, 0.0, 0xD800), None);
        assert_eq!(decode(77, 0.0, 0.0, 0), None);
    }

    #[test]
    fn encode_then_decode_is_identity() {
        let events = [
            Event::MouseMove { col: 1.5, row: 2.0 },
            Event::MouseLeave,
            Event::MouseDown {
                button: Button::Middle,
                col: 0.0,
                row: 3.0,
            },
            Event::MouseUp {
                button: Button::Left,
                col: 0.0,
                row: 3.0,
            },
            Event::Scroll { dx: 0.0, dy: -2.0 },
            Event::KeyDown(Key::Char('z')),
            Event::KeyUp(Key::PageDown),
            Event::KeyDown(Key::F(5)),
            Event::KeyDown(Key::Other),
            Event::Text('ж'),
            Event::KeyboardLeave,
        ];
        for e in events {
            let (k, a, b, c) = encode(e);
            assert_eq!(decode(k, a, b, c), Some(e));
        }
    }
}
