//! SVG path data, as much of it as the icons use.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move([f32; 2]),
    Line([f32; 2]),
    Cubic([f32; 2], [f32; 2], [f32; 2]),
    Arc { r: [f32; 2], turn: f32, large: bool, sweep: bool, to: [f32; 2] },
    Close,
}

struct Scan<'a> {
    s: &'a [u8],
    i: usize,
}

impl Scan<'_> {
    fn skip(&mut self) {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
    }
    /// A command letter, if one comes next.
    fn command(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        c.is_ascii_alphabetic().then(|| {
            self.i += 1;
            c
        })
    }
    fn number(&mut self) -> Option<f32> {
        self.skip();
        let from = self.i;
        let mut dot = false;
        while let Some(c) = self.s.get(self.i) {
            match c {
                b'-' | b'+' if self.i == from => {}
                b'.' if !dot => dot = true,
                b'0'..=b'9' => {}
                _ => break,
            }
            self.i += 1;
        }
        std::str::from_utf8(&self.s[from..self.i]).ok()?.parse().ok()
    }
}

/// The path's segments, in absolute coordinates; up to the first mistake.
pub fn parse(d: &str) -> Vec<Seg> {
    let mut s = Scan { s: d.as_bytes(), i: 0 };
    let mut out = Vec::new();
    let (mut at, mut start, mut cmd) = ([0f32; 2], [0f32; 2], b'M');
    loop {
        match s.command() {
            Some(b'Z') | Some(b'z') => {
                out.push(Seg::Close);
                at = start;
                continue;
            }
            Some(c) => cmd = c,
            None => {}
        }
        let o = if cmd.is_ascii_lowercase() { at } else { [0.0; 2] };
        let seg = (|| {
            Some(match cmd.to_ascii_uppercase() {
                b'M' => Seg::Move([o[0] + s.number()?, o[1] + s.number()?]),
                b'L' => Seg::Line([o[0] + s.number()?, o[1] + s.number()?]),
                b'H' => Seg::Line([o[0] + s.number()?, at[1]]),
                b'V' => Seg::Line([at[0], o[1] + s.number()?]),
                b'C' => Seg::Cubic(
                    [o[0] + s.number()?, o[1] + s.number()?],
                    [o[0] + s.number()?, o[1] + s.number()?],
                    [o[0] + s.number()?, o[1] + s.number()?],
                ),
                b'A' => Seg::Arc {
                    r: [s.number()?, s.number()?],
                    turn: s.number()?,
                    large: s.number()? != 0.0,
                    sweep: s.number()? != 0.0,
                    to: [o[0] + s.number()?, o[1] + s.number()?],
                },
                _ => return None,
            })
        })();
        let Some(seg) = seg else { return out };
        match seg {
            Seg::Move(p) => {
                start = p;
                at = p;
                // What follows without a letter is lines.
                cmd = if cmd == b'm' { b'l' } else { b'L' };
            }
            Seg::Line(p) | Seg::Cubic(_, _, p) | Seg::Arc { to: p, .. } => at = p,
            Seg::Close => {}
        }
        out.push(seg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::Icon;

    #[test]
    fn relative_and_run_together() {
        assert_eq!(parse("M6 9l6 6 6-6"), [
            Seg::Move([6.0, 9.0]),
            Seg::Line([12.0, 15.0]),
            Seg::Line([18.0, 9.0])
        ]);
        assert_eq!(parse("M1 1c-.5.25-1.5 1-1.5 1.5")[1], Seg::Cubic([0.5, 1.25], [-0.5, 2.0], [-0.5, 2.5]));
        assert_eq!(parse("M4 4h2zv3")[3], Seg::Line([4.0, 7.0]));
    }

    #[test]
    fn every_icon_reads_to_its_end() {
        use Icon::*;
        for i in [
            ChevronDown, ChevronRight, Reproject, Lens, Headset, Sidebar, Help, Close, Check, Warning, Copy, Folder, Play,
            Stop, Rename, Trash, Search, Globe, Keyboard, Mark, MarkEyes,
        ] {
            let (d, _) = i.path();
            let mut s = Scan { s: d.as_bytes(), i: 0 };
            let mut letters = 0;
            while s.i < s.s.len() {
                if s.command().is_some() {
                    letters += 1;
                } else if s.number().is_none() {
                    panic!("{i:?}: at {}", s.i);
                }
                s.skip();
            }
            assert!(parse(d).len() >= letters, "{i:?}");
        }
    }
}
