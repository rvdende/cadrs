//! How finely a part is drawn: the quality of the mesh made from its exact geometry
//! ([`DisplayQuality`], from the coarsest that still reads as the part to the one Part Studios
//! show), which of them a part is drawn at for its size on screen ([`level_for`]: a part a few
//! pixels across is a box, one that fills the view is drawn in full), and how that follows the
//! frame rate ([`Governor`]: a view that falls behind draws coarser until it keeps up).
//!
//! Only what is drawn changes. A part's solid ([`crate::solid::Solid`]), which picks, mates,
//! measurements and exports read, is always the full one.

use cadrs_kernel::Tessellation;
use serde::{Deserialize, Serialize};

/// How finely a part's faces are meshed for drawing, coarsest first.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub enum DisplayQuality {
    /// The coarsest: a circle is a hexagon, the mesh within a fiftieth of the part's size.
    Draft,
    /// A circle of twelve sides, within a two-hundredth of the part's size.
    Low,
    /// A circle of twenty-four sides, within a thousandth of the part's size.
    Medium,
    /// What a Part Studio shows ([`crate::brep::tessellation_for`]).
    #[default]
    Full,
}

impl DisplayQuality {
    pub const ALL: [Self; 4] = [Self::Draft, Self::Low, Self::Medium, Self::Full];
    /// Those below [`Self::Full`], which a part's solid is: made when a scene asks for them.
    pub const COARSER: [Self; 3] = [Self::Draft, Self::Low, Self::Medium];

    /// How a body `across` (its box's diagonal, mm) is meshed at this quality. A coarser
    /// quality is never finer than the full one.
    pub fn tessellation(self, across: f64) -> Tessellation {
        let full = crate::brep::tessellation_for(across);
        let (within, angle) = match self {
            Self::Draft => (2e-2, 60.0f64),
            Self::Low => (5e-3, 30.0),
            Self::Medium => (1e-3, 15.0),
            Self::Full => return full,
        };
        Tessellation {
            deflection: full.deflection.max(within * across),
            angle: full.angle.max(angle.to_radians()),
        }
    }

    /// The size on screen (px across) from which a part is drawn at this quality rather than
    /// the one below: where the coarser mesh would stray about a pixel from the part.
    pub fn from_px(self) -> f32 {
        match self {
            Self::Draft => BOX_BELOW_PX,
            Self::Low => 48.0,
            Self::Medium => 160.0,
            Self::Full => 640.0,
        }
    }

    /// Its name in settings files and scripts.
    pub fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::Full => "full",
        }
    }
}

/// A part smaller than this on screen (px across) is drawn as its box.
pub const BOX_BELOW_PX: f32 = 6.0;

/// What a part is drawn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DisplayLevel {
    /// Its box: no mesh of its own, twelve triangles.
    Box,
    Mesh(DisplayQuality),
}

impl DisplayLevel {
    pub const ALL: [Self; 5] = [
        Self::Box,
        Self::Mesh(DisplayQuality::Draft),
        Self::Mesh(DisplayQuality::Low),
        Self::Mesh(DisplayQuality::Medium),
        Self::Mesh(DisplayQuality::Full),
    ];

    /// Its place in [`Self::ALL`].
    pub fn index(self) -> usize {
        match self {
            Self::Box => 0,
            Self::Mesh(q) => 1 + q as usize,
        }
    }
}

/// The display quality a person asks for (Preferences › Interface).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DisplaySetting {
    /// By each part's size on screen and the frame rate ([`level_for`], [`Governor`]).
    #[default]
    Automatic,
    /// Every part at this quality, whatever its size and the frame rate.
    Fixed(DisplayQuality),
}

impl DisplaySetting {
    pub const ALL: [Self; 5] = [
        Self::Automatic,
        Self::Fixed(DisplayQuality::Draft),
        Self::Fixed(DisplayQuality::Low),
        Self::Fixed(DisplayQuality::Medium),
        Self::Fixed(DisplayQuality::Full),
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Fixed(q) => q.key(),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }
}

/// What a part `px` across on screen is drawn as. `coarser` (1 and up, [`Governor::coarser`])
/// moves every step up by that factor: at 2 a part is drawn as one half its size would be.
pub fn level_for(px: f32, setting: DisplaySetting, coarser: f32) -> DisplayLevel {
    match setting {
        DisplaySetting::Fixed(q) => DisplayLevel::Mesh(q),
        DisplaySetting::Automatic => {
            let px = px / coarser.max(1.0);
            DisplayQuality::ALL
                .into_iter()
                .rev()
                .find(|q| px >= q.from_px())
                .map_or(DisplayLevel::Box, DisplayLevel::Mesh)
        }
    }
}

/// Of the levels a part has (`has`, by [`DisplayLevel::index`]), the one drawn when `want` is
/// asked for: that one, else the nearest finer one it has (a coarser mesh that isn't made yet
/// is drawn finer meanwhile), else the nearest coarser.
pub fn nearest_level(want: DisplayLevel, has: [bool; 5]) -> Option<DisplayLevel> {
    let at = want.index();
    (at..5)
        .chain((0..at).rev())
        .find(|i| has[*i])
        .map(|i| DisplayLevel::ALL[i])
}

/// Keeps a view at a frame rate by drawing coarser: fed each frame's time, it gives how much
/// coarser to draw ([`level_for`]'s `coarser`). Frames slower than [`Governor::SLOW_MS`] raise
/// it, frames faster than [`Governor::FAST_MS`] let it down again, slowly, so a view doesn't
/// go back and forth between two levels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Governor {
    coarser: f32,
    /// The frame time, smoothed (ms).
    smoothed: f32,
    /// Since it last changed (ms).
    since: f32,
    /// The frames in a row slower than [`Governor::SLOW_MS`], and faster than
    /// [`Governor::FAST_MS`].
    slow: u32,
    fast: u32,
}

impl Default for Governor {
    fn default() -> Self {
        Self {
            coarser: 1.0,
            smoothed: 0.0,
            since: 0.0,
            slow: 0,
            fast: 0,
        }
    }
}

impl Governor {
    /// A frame slower than this (25 a second) is too slow: under a 30 Hz display's own
    /// frames, which are no slower for being drawn finer.
    pub const SLOW_MS: f32 = 40.0;
    /// A frame faster than this leaves room to draw finer (a 50 Hz display's are).
    pub const FAST_MS: f32 = 22.0;
    /// A frame longer than this is a pause, not the view's speed: an app that draws only
    /// when something happens waits a quarter of a second between frames at rest, and a view
    /// left alone must not turn to boxes for it.
    pub const PAUSE_MS: f32 = 180.0;
    /// The most it coarsens by: a part is drawn as one a sixteenth its size would be.
    pub const MOST: f32 = 16.0;
    /// How long it waits between changes (ms): the frames after a change tell what it did.
    const SETTLE_MS: f32 = 250.0;
    /// How many frames in a row have to say so: one slow frame (a rebuild, a file read) is
    /// not the view's speed.
    const IN_A_ROW: u32 = 6;

    /// How much coarser to draw now.
    pub fn coarser(&self) -> f32 {
        self.coarser
    }

    /// Takes a frame's time (ms) and gives [`Self::coarser`] for the next.
    pub fn frame(&mut self, ms: f32) -> f32 {
        // (A frame after a pause, a window that was hidden, an app at rest: not the view's
        // speed, and what was counted before it is no longer in a row.)
        if !(0.0..=Self::PAUSE_MS).contains(&ms) {
            self.slow = 0;
            self.fast = 0;
            return self.coarser;
        }
        self.smoothed = if self.smoothed == 0.0 {
            ms
        } else {
            self.smoothed + (ms - self.smoothed) * 0.2
        };
        self.since += ms.max(1.0);
        self.slow = if ms > Self::SLOW_MS { self.slow + 1 } else { 0 };
        self.fast = if ms < Self::FAST_MS { self.fast + 1 } else { 0 };
        if self.since < Self::SETTLE_MS {
            return self.coarser;
        }
        if self.slow >= Self::IN_A_ROW && self.coarser < Self::MOST {
            // The further behind, the larger the step.
            let step = (self.smoothed / Self::SLOW_MS).clamp(1.25, 2.0);
            self.coarser = (self.coarser * step).min(Self::MOST);
            self.since = 0.0;
        } else if self.fast >= Self::IN_A_ROW && self.coarser > 1.0 {
            self.coarser = (self.coarser / 1.12).max(1.0);
            self.since = 0.0;
        }
        self.coarser
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coarser_quality_is_a_coarser_mesh() {
        for across in [1.0, 40.0, 500.0, 80_000.0] {
            let all: Vec<Tessellation> = DisplayQuality::ALL
                .iter()
                .map(|q| q.tessellation(across))
                .collect();
            for pair in all.windows(2) {
                assert!(
                    pair[0].deflection >= pair[1].deflection,
                    "{across}: {all:?}"
                );
                assert!(pair[0].angle >= pair[1].angle, "{across}: {all:?}");
            }
            assert_eq!(all[3], crate::brep::tessellation_for(across));
        }
        // A 100 mm part: 2 mm, 0.5 mm, 0.1 mm, then the full 0.05 mm.
        let d: Vec<f64> = DisplayQuality::ALL
            .iter()
            .map(|q| q.tessellation(100.0).deflection)
            .collect();
        assert_eq!(d, vec![2.0, 0.5, 0.1, 0.05]);
    }

    #[test]
    fn a_part_is_drawn_by_its_size_on_screen() {
        use DisplayLevel::*;
        use DisplayQuality::*;
        let auto = |px| level_for(px, DisplaySetting::Automatic, 1.0);
        assert_eq!(auto(0.5), Box);
        assert_eq!(auto(5.9), Box);
        assert_eq!(auto(6.0), Mesh(Draft));
        assert_eq!(auto(47.0), Mesh(Draft));
        assert_eq!(auto(48.0), Mesh(Low));
        assert_eq!(auto(160.0), Mesh(Medium));
        assert_eq!(auto(639.0), Mesh(Medium));
        assert_eq!(auto(640.0), Mesh(Full));
        assert_eq!(auto(1e6), Mesh(Full));
        // A view that falls behind draws a part as one half its size.
        assert_eq!(
            level_for(640.0, DisplaySetting::Automatic, 2.0),
            Mesh(Medium)
        );
        assert_eq!(level_for(10.0, DisplaySetting::Automatic, 2.0), Box);
        // (Never finer than its size asks.)
        assert_eq!(level_for(100.0, DisplaySetting::Automatic, 0.1), Mesh(Low));
        // A quality asked for: that one at any size.
        for q in DisplayQuality::ALL {
            assert_eq!(level_for(1.0, DisplaySetting::Fixed(q), 8.0), Mesh(q));
            assert_eq!(level_for(5000.0, DisplaySetting::Fixed(q), 1.0), Mesh(q));
        }
    }

    #[test]
    fn a_level_not_made_yet_is_drawn_by_the_nearest() {
        use DisplayLevel::*;
        use DisplayQuality::*;
        let only_full = [true, false, false, false, true];
        assert_eq!(nearest_level(Box, only_full), Some(Box));
        assert_eq!(nearest_level(Mesh(Draft), only_full), Some(Mesh(Full)));
        assert_eq!(nearest_level(Mesh(Full), only_full), Some(Mesh(Full)));
        let all = [true; 5];
        for l in DisplayLevel::ALL {
            assert_eq!(nearest_level(l, all), Some(l));
        }
        // No finer one: the nearest coarser.
        let coarse = [true, true, false, false, false];
        assert_eq!(nearest_level(Mesh(Medium), coarse), Some(Mesh(Draft)));
        assert_eq!(nearest_level(Mesh(Low), [false; 5]), None);
        for (i, l) in DisplayLevel::ALL.into_iter().enumerate() {
            assert_eq!(l.index(), i);
        }
    }

    #[test]
    fn settings_have_names() {
        for s in DisplaySetting::ALL {
            assert_eq!(DisplaySetting::from_key(s.key()), Some(s));
        }
        assert_eq!(DisplaySetting::from_key("finest"), None);
        assert_eq!(DisplaySetting::default(), DisplaySetting::Automatic);
    }

    #[test]
    fn a_slow_view_is_drawn_coarser_and_a_fast_one_finer_again() {
        let mut g = Governor::default();
        // Fast frames: as fine as the sizes ask.
        for _ in 0..200 {
            assert_eq!(g.frame(8.0), 1.0);
        }
        // Slow frames: coarser, step by step, up to the most.
        let mut last = 1.0;
        let mut steps = 0;
        for _ in 0..400 {
            let c = g.frame(60.0);
            assert!(c >= last);
            if c > last {
                steps += 1;
            }
            last = c;
        }
        assert_eq!(last, Governor::MOST);
        assert!(steps >= 4, "{steps}");
        // In between: left as it is.
        for _ in 0..200 {
            assert_eq!(g.frame(26.0), Governor::MOST);
        }
        // Fast again: finer, more slowly than it coarsened.
        let mut down = 0;
        for _ in 0..2000 {
            let c = g.frame(10.0);
            assert!(c <= last);
            if c < last {
                down += 1;
            }
            last = c;
        }
        assert_eq!(last, 1.0);
        assert!(down > steps, "{down} {steps}");
        // One slow frame among fast ones changes nothing.
        let mut g = Governor::default();
        for i in 0..300 {
            let c = g.frame(if i % 60 == 0 { 150.0 } else { 9.0 });
            assert_eq!(c, 1.0, "frame {i}");
        }
        // An app at rest draws a frame every quarter of a second: that is no slow view.
        let mut g = Governor::default();
        for _ in 0..100 {
            assert_eq!(g.frame(250.0), 1.0);
        }
        // Nor do a 30 Hz display's frames coarsen it, and a 50 Hz display's let it refine.
        let mut g = Governor::default();
        for _ in 0..200 {
            assert_eq!(g.frame(33.4), 1.0);
        }
        for _ in 0..400 {
            g.frame(60.0);
        }
        assert!(g.coarser() > 1.0);
        for _ in 0..3000 {
            g.frame(20.0);
        }
        assert_eq!(g.coarser(), 1.0);
        // (A view coarsened stays so across a pause.)
        let mut g = Governor::default();
        for _ in 0..400 {
            g.frame(60.0);
        }
        let held = g.coarser();
        for _ in 0..20 {
            assert_eq!(g.frame(250.0), held);
        }
    }
}
