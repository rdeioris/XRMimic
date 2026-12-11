//! The headset window's keys, mouse and gamepad, as its help and the
//! selector show them.

/// By group: what it does, and the key.
pub const KEYS: [(&str, &[(&str, &str)]); 3] = [
    (
        "Move and look",
        &[
            ("Look", "Left drag"),
            ("Pan", "Right drag"),
            ("Zoom", "Wheel"),
            ("Move", "W A S D"),
            ("Down, up", "Q E"),
            ("Faster", "Shift"),
            ("Turn", "Left Right"),
        ],
    ),
    (
        "Controllers",
        &[
            ("Switch hand", "Tab"),
            ("Trigger", "F"),
            ("Grip", "G"),
            ("Thumbstick", "I J K L"),
            ("Buttons, stick click", "1 2 3"),
            ("Menu", "M"),
            ("Move the controller", "Ctrl drag"),
            ("Return it to the head", "R"),
            ("Tracked hands", "H"),
        ],
    ),
    (
        "Session",
        &[
            ("Headset on or off", "P"),
            ("Record", "F9"),
            ("Keys to the interface", "F6"),
            ("Shortcuts", "F1"),
            ("Gamepad sticks", "Thumbsticks"),
            ("Gamepad triggers", "Triggers"),
            ("Gamepad LB, RB", "Grips"),
        ],
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shortcut_has_a_key_and_a_name() {
        for (title, keys) in KEYS {
            assert!(!title.is_empty());
            assert!(keys.iter().all(|(a, k)| !a.is_empty() && !k.is_empty()));
        }
    }
}
