//! The headset window's check of which way up the app's depth is: every so
//! often it samples both eyes' colour and depth on a small grid, reads the
//! grid back, and lets xrmimic_core::depthcheck vote; enough votes in a row
//! for "upside down" turn the depth over (Shared::depth_flip), which the
//! runtime applies from the next frame.

use crate::xlog;
use xrmimic_core::depthcheck::{scores, Decider, Vote};

// crate::canvas draws the check with compushady.

/// Grid cells per eye, a side.
const G: u32 = 64;
/// Window frames between checks while the orientation is not settled, and
/// once it is (three upright votes in a row).
const EVERY: u32 = 8;
const EVERY_SETTLED: u32 = 90;

/// The checks' timing and their votes, whatever draws the grid.
pub struct Watch {
    decider: Decider,
    upright_in_a_row: u32,
    countdown: u32,
    /// Checks made (the first few are logged with their scores).
    checks: u32,
    /// The app's frame (Slot::latest_value) last checked.
    frame: u64,
}

impl Default for Watch {
    fn default() -> Watch {
        Watch { decider: Decider::new(3), upright_in_a_row: 0, countdown: EVERY, checks: 0, frame: 0 }
    }
}

/// The grid's cells per eye, a side; the grid is 2G x G texels of (luminance, log distance).
pub const GRID: u32 = G;

impl Watch {
    /// Once per window frame, with the app's frame it shows: is a check due
    /// now? A frame votes once (while frames are held the window keeps
    /// drawing the same one).
    pub fn due(&mut self, frame: u64) -> bool {
        if self.countdown > 0 {
            self.countdown -= 1;
            return false;
        }
        if frame == self.frame {
            return false;
        }
        self.frame = frame;
        let settled = self.upright_in_a_row >= 3;
        self.countdown = if settled { EVERY_SETTLED } else { EVERY };
        true
    }

    /// The check's constants: per eye its depth rectangle, then per eye its
    /// range, then the grid's size.
    pub fn constants(eyes: [&crate::gfx::DepthSlot; 2]) -> Vec<f32> {
        let mut v = Vec::with_capacity(20);
        for e in &eyes {
            let r = e.rect;
            v.extend([r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32]);
        }
        for e in &eyes {
            let i = e.info;
            v.extend([i.min, i.max, i.near, i.far]);
        }
        v.extend([G as f32, 0.0, 0.0, 0.0]);
        v
    }

    /// The grid read back (`row(y)`: row y's 2G texels of two floats): true
    /// when the depth should be turned over.
    pub fn judge(&mut self, row: impl Fn(usize) -> Vec<f32>) -> bool {
        let g = G as usize;
        let (mut lum, mut depth) = ([vec![0f32; g * g], vec![0f32; g * g]], [vec![0f32; g * g], vec![0f32; g * g]]);
        for y in 0..g {
            let row = row(y);
            for x in 0..g * 2 {
                let (e, cx) = (x / g, x % g);
                lum[e][y * g + cx] = row[x * 2];
                depth[e][y * g + cx] = row[x * 2 + 1];
            }
        }
        // XRMIMIC_DEPTH_CHECK_DUMP=<file>: the first check's grids, for study
        // (per eye: G x G luminance, then G x G log distance, f32 little-endian).
        if self.checks == 0 {
            if let Some(path) = std::env::var_os("XRMIMIC_DEPTH_CHECK_DUMP") {
                let bytes: Vec<u8> = [&lum[0], &depth[0], &lum[1], &depth[1]]
                    .iter()
                    .flat_map(|v| v.iter().flat_map(|f| f.to_le_bytes()))
                    .collect();
                let _ = std::fs::write(path, bytes);
            }
        }
        let s = scores(&[(&lum[0], &depth[0]), (&lum[1], &depth[1])], g);
        let vote = s.vote();
        self.checks += 1;
        if self.checks <= 5 {
            xlog!("depth check {}: scores {:.2} as shown, {:.2} upside down: {vote:?}", self.checks, s.upright, s.flipped);
        }
        if vote == Vote::Upright {
            if self.upright_in_a_row == 2 {
                xlog!("depth check: the depth matches the colour (scores {:.2} as shown, {:.2} upside down)", s.upright, s.flipped);
            }
            self.upright_in_a_row += 1;
        } else if vote == Vote::Flipped {
            self.upright_in_a_row = 0;
        }
        let turn = self.decider.feed(vote);
        if turn {
            self.upright_in_a_row = 0;
            xlog!(
                "depth check: the depth is upside down against the colour (scores {:.2} as shown, {:.2} upside down): turning it over",
                s.upright,
                s.flipped
            );
        }
        turn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_frame_votes_once() {
        let mut w = Watch::default();
        assert_eq!((0..100).filter(|_| w.due(7)).count(), 1, "one frame, held for 100 window frames");
        assert!((0..100).filter(|i| w.due(8 + i)).count() > 1, "running frames vote again and again");
    }
}
