// Adapted from skuza-oss/vodka PR #3040 (pitxyqq, 49491ddb125c7ea1094779f1eb7ef0aac4dc394c)
// and sazory28/vodka-nomesh-lowspec f36ee5c9100918a3d016486db09252be87bb2627.
/// The streaming pressure: how far the streamed textures are thinned below
/// the title's choice, by distance ([`super::adaptive_drop`]), so the title's
/// streamed pool and the card hold what is near and needed now.
///
/// The title's streaming is sized for a console's memory. On a small card
/// its pool fills, and the title then retries the loads refused at the
/// pool's budget without end: tens of millions of refusals a minute, each
/// under its pager's lock, the CPU spent on them and the refused models
/// (roads, faces) and their lighting left out (#3080). Thinning far textures
/// gives that room back to what is near, which the title then streams by its
/// own jobs; its own priorities and prefetch by motion stay its own.
///
/// A full pool requires confirmed GPU headroom before restoring detail.
/// An early reversal doubles the next recovery interval. Each sustained
/// 300-frame reduction removes one doubling, even above level zero.
/// (LarpCity PR #5691.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pressure {
    pub(crate) level: u32,
    /// Frames in a row under pressure, and calm.
    hot: u32,
    calm: u32,
    /// Lowerings undone soon after, which lengthen the calm asked for.
    pub(super) bounces: u32,
    /// Frames since the last lowering (saturating).
    since_lower: u32,
}

/// One frame's figures for [`Pressure::step`].
/// (LarpCity PR #5691.)
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    /// Refusals remaining after accounting for an increase in the pool budget.
    pub(crate) refused: u64,
    /// The pool's use in thousandths of its budget.
    pub(crate) pool_milli: u64,
    /// The minimum pressure level requested by the card, absent without telemetry.
    pub(crate) card_floor: Option<u32>,
}

pub(crate) const MOST_PRESSURE: u32 = 4;
pub(super) const RAISE_FRAMES: u32 = 8;
pub(super) const LOWER_FRAMES: u32 = 150;
pub(super) const BOUNCE_FRAMES: u32 = 300;
pub(super) const MOST_BOUNCES: u32 = 3;

impl Default for Pressure {
    fn default() -> Self {
        Self::NEW
    }
}

impl Pressure {
    /// At level 0, with no lowering behind it.
    pub(super) const NEW: Pressure = Pressure {
        level: 0,
        hot: 0,
        calm: 0,
        bounces: 0,
        since_lower: u32::MAX,
    };

    /// Steps by one frame's figures; the new level if it changed.
    pub(crate) fn step(&mut self, s: Sample) -> Option<u32> {
        self.since_lower = self.since_lower.saturating_add(1);
        if self.since_lower != u32::MAX && self.since_lower.is_multiple_of(BOUNCE_FRAMES) {
            self.bounces = self.bounces.saturating_sub(1);
        }
        // Use the same floor for raising and recovery. A return to the
        // margin allows levels 4 and 3 to unwind while still holding 2.
        let floor = if s.refused > 0 {
            MOST_PRESSURE
        } else {
            s.card_floor.unwrap_or(0).min(MOST_PRESSURE)
        };
        if self.level < floor {
            self.calm = 0;
            self.hot += 1;
            if self.hot >= RAISE_FRAMES {
                self.hot = 0;
                if self.since_lower < BOUNCE_FRAMES {
                    // Further raises cannot reverse the same reduction twice.
                    self.since_lower = u32::MAX;
                    self.bounces = (self.bounces + 1).min(MOST_BOUNCES);
                }
                self.level += 1;
                return Some(self.level);
            }
            return None;
        }
        self.hot = 0;
        if self.level == floor || (s.pool_milli >= 900 && s.card_floor != Some(0)) {
            self.calm = 0;
            return None;
        }
        self.calm += 1;
        if self.level > 0 && self.calm >= LOWER_FRAMES << self.bounces {
            self.calm = 0;
            self.level -= 1;
            self.since_lower = 0;
            return Some(self.level);
        }
        None
    }
}
