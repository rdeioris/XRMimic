//! The interface in a window of compushady's (winit): its input as the
//! interface reads it, and the pointer it asks for. The headset window and
//! the selector are such windows, on Windows and Linux.

use crate::ui::{Cursor, Input, Key, Mods};
use compushady::utils::window::{CursorIcon, Event, EventKind, Input as WinInput, Key as K, MouseButton};
use std::time::{Duration, Instant};

/// Folds a window's input, frame by frame, into the interface's.
#[derive(Default)]
pub struct Events {
    pub input: Input,
    last: Option<(Instant, f32, f32)>,
}

const KEYS: [(K, Key); 17] = [
    (K::TAB, Key::Tab),
    (K::ENTER, Key::Enter),
    (K::NUMPAD_ENTER, Key::Enter),
    (K::SPACE, Key::Space),
    (K::ESCAPE, Key::Escape),
    (K::LEFT, Key::Left),
    (K::RIGHT, Key::Right),
    (K::UP, Key::Up),
    (K::DOWN, Key::Down),
    (K::HOME, Key::Home),
    (K::END, Key::End),
    (K::BACKSPACE, Key::Backspace),
    (K::DELETE, Key::Delete),
    (K::A, Key::A),
    (K::C, Key::C),
    (K::V, Key::V),
    (K::X, Key::X),
];

impl Events {
    /// What happened since the last frame; `scale`: pixels in a logical one.
    pub fn frame(&mut self, w: &WinInput, scale: f32) -> Input {
        let i = &mut self.input;
        i.mouse = w.mouse_position().map(|(x, y)| (x / scale, y / scale));
        if w.button_pressed(MouseButton::LEFT) {
            let now = Instant::now();
            let p = i.mouse.unwrap_or_default();
            let again = self.last.is_some_and(|(t, x, y)| {
                now - t < Duration::from_millis(500) && (x - p.0).abs() < 4.0 && (y - p.1).abs() < 4.0
            });
            self.last = if again { None } else { Some((now, p.0, p.1)) };
            i.pressed = true;
            i.double = again;
        }
        i.down = w.button_down(MouseButton::LEFT);
        i.released |= w.button_released(MouseButton::LEFT);
        i.right |= w.button_pressed(MouseButton::RIGHT);
        // Notches: a line is 20 pixels.
        i.wheel += w.wheel().1 / 20.0;
        let mods = Mods {
            shift: w.key_down(K::SHIFT_LEFT) || w.key_down(K::SHIFT_RIGHT),
            ctrl: w.key_down(K::CONTROL_LEFT) || w.key_down(K::CONTROL_RIGHT),
        };
        for (k, key) in KEYS {
            if w.key_pressed(k) {
                i.keys.push((key, mods));
            }
        }
        if w.key_pressed(K::F6) {
            i.keys.push((Key::F6, mods));
        }
        i.typed.extend(w.text().chars().filter(|c| !c.is_control()));
        let out = i.clone();
        i.next();
        out
    }

    /// As `frame`, with the keys held down repeating (the window's events of
    /// this frame, `events`; those of the window `w` count).
    pub fn frame_repeating<'a>(&mut self, w: &WinInput, events: impl IntoIterator<Item = &'a Event>, scale: f32) -> Input {
        let mut out = self.frame(w, scale);
        let mods = Mods {
            shift: w.key_down(K::SHIFT_LEFT) || w.key_down(K::SHIFT_RIGHT),
            ctrl: w.key_down(K::CONTROL_LEFT) || w.key_down(K::CONTROL_RIGHT),
        };
        for e in events {
            if e.kind == EventKind::KEY && e.pressed() && e.repeat() {
                if let Some(k) = e.key().and_then(key) {
                    out.keys.push((k, mods));
                }
            }
        }
        out
    }
}

/// The interface's key for a window's.
pub fn key(k: K) -> Option<Key> {
    if k == K::F6 {
        return Some(Key::F6);
    }
    KEYS.iter().find(|(w, _)| *w == k).map(|(_, key)| *key)
}

/// The window's pointer for the interface's.
pub fn cursor(c: Cursor) -> CursorIcon {
    match c {
        Cursor::Arrow => CursorIcon::Default,
        Cursor::Hand => CursorIcon::Pointer,
        Cursor::Text => CursorIcon::Text,
    }
}
