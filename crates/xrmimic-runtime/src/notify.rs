//! What the headset window tells its user as it happens: a recording saved,
//! a runtime switch that failed. Said from any thread, shown as notices.

use std::path::PathBuf;
use std::sync::Mutex;

/// Something a notice offers to do.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Act {
    /// Run this recording.
    Replay(PathBuf),
    /// Show it in its folder.
    Show(PathBuf),
    /// Open the log file.
    Log,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Note {
    pub error: bool,
    pub title: String,
    pub text: String,
    pub acts: Vec<Act>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Note {
    pub fn new(title: &str, text: impl Into<String>) -> Note {
        Note { error: false, title: title.into(), text: text.into(), acts: Vec::new() }
    }
    /// Something that went wrong: it offers the log file.
    pub fn error(title: &str, text: impl Into<String>) -> Note {
        Note { error: true, ..Note::new(title, text) }.act(Act::Log)
    }
    pub fn act(mut self, a: Act) -> Note {
        self.acts.push(a);
        self
    }
}

static NOTES: Mutex<Vec<Note>> = Mutex::new(Vec::new());

/// No window may be there to show them: only the newest few wait.
const KEPT: usize = 8;

pub fn post(n: Note) {
    let mut notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    if notes.len() >= KEPT {
        notes.remove(0);
    }
    notes.push(n);
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn take() -> Vec<Note> {
    std::mem::take(&mut *NOTES.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_wait_until_taken_and_do_not_pile_up() {
        for i in 0..20 {
            post(Note::new("n", i.to_string()));
        }
        let notes = take();
        assert_eq!(notes.len(), KEPT);
        assert_eq!(notes.last().unwrap().text, "19");
        assert!(take().is_empty());
        assert_eq!(Note::error("e", "").acts, [Act::Log]);
    }
}
