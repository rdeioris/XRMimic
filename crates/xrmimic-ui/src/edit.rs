//! A line of text being edited: its characters, the caret and the selection.

use crate::ui::{Key, Mods};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    chars: Vec<char>,
    caret: usize,
    /// The other end of the selection (the caret when nothing is selected).
    anchor: usize,
}

/// What a key did to the text.
#[derive(Clone, Debug, PartialEq)]
pub enum Did {
    Nothing,
    Moved,
    Changed,
    /// Put this on the clipboard (and whether the text changed: a cut).
    Copy(String, bool),
    /// Paste: the caller calls [`Edit::insert`].
    Paste,
}

impl Edit {
    pub fn new(text: &str) -> Edit {
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        Edit { chars, caret: n, anchor: n }
    }
    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }
    /// The first `i` characters.
    pub fn before(&self, i: usize) -> String {
        self.chars[..i.min(self.chars.len())].iter().collect()
    }
    pub fn len(&self) -> usize {
        self.chars.len()
    }
    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }
    pub fn caret(&self) -> usize {
        self.caret
    }
    /// The selection, start to end.
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.chars.len();
    }
    pub fn place(&mut self, i: usize, extend: bool) {
        self.caret = i.min(self.chars.len());
        if !extend {
            self.anchor = self.caret;
        }
    }
    fn remove_selection(&mut self) -> bool {
        let (a, b) = self.selection();
        self.chars.drain(a..b);
        self.caret = a;
        self.anchor = a;
        a != b
    }
    /// Type or paste (control characters and line ends are dropped).
    pub fn insert(&mut self, text: &str) -> bool {
        let new: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        let removed = self.remove_selection();
        for (i, c) in new.iter().enumerate() {
            self.chars.insert(self.caret + i, *c);
        }
        self.caret += new.len();
        self.anchor = self.caret;
        removed || !new.is_empty()
    }
    /// The start of the word before `i`, or the end of the one after.
    fn word(&self, i: usize, forward: bool) -> usize {
        let mut i = i;
        if forward {
            while i < self.chars.len() && !self.chars[i].is_alphanumeric() {
                i += 1;
            }
            while i < self.chars.len() && self.chars[i].is_alphanumeric() {
                i += 1;
            }
        } else {
            while i > 0 && !self.chars[i - 1].is_alphanumeric() {
                i -= 1;
            }
            while i > 0 && self.chars[i - 1].is_alphanumeric() {
                i -= 1;
            }
        }
        i
    }
    pub fn key(&mut self, k: Key, m: Mods) -> Did {
        let (a, b) = self.selection();
        match k {
            Key::Left | Key::Right => {
                let fwd = k == Key::Right;
                let to = if !m.shift && a != b && !m.ctrl {
                    if fwd {
                        b
                    } else {
                        a
                    }
                } else if m.ctrl {
                    self.word(self.caret, fwd)
                } else if fwd {
                    self.caret + 1
                } else {
                    self.caret.saturating_sub(1)
                };
                self.place(to, m.shift);
                Did::Moved
            }
            Key::Home => {
                self.place(0, m.shift);
                Did::Moved
            }
            Key::End => {
                self.place(self.chars.len(), m.shift);
                Did::Moved
            }
            Key::Backspace | Key::Delete => {
                if a == b {
                    let to = match (k == Key::Delete, m.ctrl) {
                        (true, true) => self.word(self.caret, true),
                        (true, false) => (self.caret + 1).min(self.chars.len()),
                        (false, true) => self.word(self.caret, false),
                        (false, false) => self.caret.saturating_sub(1),
                    };
                    self.anchor = to;
                }
                if self.remove_selection() {
                    Did::Changed
                } else {
                    Did::Nothing
                }
            }
            Key::A if m.ctrl => {
                self.select_all();
                Did::Moved
            }
            Key::C | Key::X if m.ctrl && a != b => {
                let text: String = self.chars[a..b].iter().collect();
                let cut = k == Key::X && self.remove_selection();
                Did::Copy(text, cut)
            }
            Key::V if m.ctrl => Did::Paste,
            _ => Did::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods { shift: false, ctrl: false };
    const SHIFT: Mods = Mods { shift: true, ctrl: false };
    const CTRL: Mods = Mods { shift: false, ctrl: true };

    #[test]
    fn typing_replaces_the_selection() {
        let mut e = Edit::new("2064");
        assert_eq!(e.key(Key::A, CTRL), Did::Moved);
        assert!(e.insert("18\r\n32"));
        assert_eq!(e.text(), "1832");
        assert_eq!(e.key(Key::Backspace, NONE), Did::Changed);
        assert_eq!(e.text(), "183");
        e.key(Key::Left, SHIFT);
        e.insert("é");
        assert_eq!((e.text().as_str(), e.caret()), ("18é", 3));
    }

    #[test]
    fn words_and_the_clipboard() {
        let mut e = Edit::new("palm pose");
        e.key(Key::Backspace, CTRL);
        assert_eq!(e.text(), "palm ");
        e.key(Key::A, CTRL);
        assert_eq!(e.key(Key::X, CTRL), Did::Copy("palm ".into(), true));
        assert_eq!(e.key(Key::Delete, NONE), Did::Nothing);
        assert!(e.is_empty());
        // Past either end.
        e.key(Key::Left, NONE);
        e.key(Key::Right, NONE);
        assert_eq!(e.caret(), 0);
    }
}
