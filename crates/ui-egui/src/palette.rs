//! The UI's colour palette: the Tailwind CSS `gray` and `cyan` scales, and the steps between.
//!
//! The whole steps (50, 100, 200 … 900, 950) are Tailwind CSS v3.4's published sRGB values
//! (`src/public/colors.js` at tag v3.4.17), MIT licence, Copyright (c) Tailwind Labs, Inc.; see
//! `ATTRIBUTION.md` and `NOTICE`. The steps ending in 25 or 75 (150, 250 … 850, 925, and 75) are
//! the midpoint of the two neighbouring whole steps (and 675 that of 650 and 700), mixed in OKLab (the perceptual space of
//! `reissbrett_color::Oklch`) and rounded to sRGB; the tests below recompute them. Every colour of
//! [`crate::theme::Tokens`] that is not a status or component hue is one of these names.

use egui::Color32;

/// Tailwind `gray`, light to dark.
pub const GRAY_50: Color32 = Color32::from_rgb(0xf9, 0xfa, 0xfb);
pub const GRAY_75: Color32 = Color32::from_rgb(0xf6, 0xf7, 0xf8); // OKLab midpoint of its neighbours
pub const GRAY_100: Color32 = Color32::from_rgb(0xf3, 0xf4, 0xf6);
pub const GRAY_150: Color32 = Color32::from_rgb(0xec, 0xed, 0xf0); // OKLab midpoint of its neighbours
pub const GRAY_200: Color32 = Color32::from_rgb(0xe5, 0xe7, 0xeb);
pub const GRAY_250: Color32 = Color32::from_rgb(0xdb, 0xde, 0xe3); // OKLab midpoint of its neighbours
pub const GRAY_300: Color32 = Color32::from_rgb(0xd1, 0xd5, 0xdb);
pub const GRAY_350: Color32 = Color32::from_rgb(0xb6, 0xbc, 0xc5); // OKLab midpoint of its neighbours
pub const GRAY_400: Color32 = Color32::from_rgb(0x9c, 0xa3, 0xaf);
pub const GRAY_450: Color32 = Color32::from_rgb(0x83, 0x8a, 0x97); // OKLab midpoint of its neighbours
pub const GRAY_500: Color32 = Color32::from_rgb(0x6b, 0x72, 0x80);
pub const GRAY_550: Color32 = Color32::from_rgb(0x5b, 0x63, 0x71); // OKLab midpoint of its neighbours
pub const GRAY_600: Color32 = Color32::from_rgb(0x4b, 0x55, 0x63);
pub const GRAY_650: Color32 = Color32::from_rgb(0x41, 0x4b, 0x5a); // OKLab midpoint of its neighbours
pub const GRAY_700: Color32 = Color32::from_rgb(0x37, 0x41, 0x51);
pub const GRAY_750: Color32 = Color32::from_rgb(0x2b, 0x35, 0x44); // OKLab midpoint of its neighbours
pub const GRAY_800: Color32 = Color32::from_rgb(0x1f, 0x29, 0x37);
pub const GRAY_850: Color32 = Color32::from_rgb(0x18, 0x20, 0x2f); // OKLab midpoint of its neighbours
pub const GRAY_900: Color32 = Color32::from_rgb(0x11, 0x18, 0x27);
pub const GRAY_925: Color32 = Color32::from_rgb(0x09, 0x0f, 0x1c); // OKLab midpoint of its neighbours
pub const GRAY_950: Color32 = Color32::from_rgb(0x03, 0x07, 0x12);

/// Tailwind `cyan`, light to dark: Reißbrett's signature colour.
pub const CYAN_50: Color32 = Color32::from_rgb(0xec, 0xfe, 0xff);
pub const CYAN_75: Color32 = Color32::from_rgb(0xde, 0xfc, 0xff); // OKLab midpoint of its neighbours
pub const CYAN_100: Color32 = Color32::from_rgb(0xcf, 0xfa, 0xfe);
pub const CYAN_150: Color32 = Color32::from_rgb(0xbb, 0xf7, 0xfd); // OKLab midpoint of its neighbours
pub const CYAN_200: Color32 = Color32::from_rgb(0xa5, 0xf3, 0xfc);
pub const CYAN_250: Color32 = Color32::from_rgb(0x89, 0xee, 0xfb); // OKLab midpoint of its neighbours
pub const CYAN_300: Color32 = Color32::from_rgb(0x67, 0xe8, 0xf9);
pub const CYAN_350: Color32 = Color32::from_rgb(0x4b, 0xde, 0xf4); // OKLab midpoint of its neighbours
pub const CYAN_400: Color32 = Color32::from_rgb(0x22, 0xd3, 0xee);
pub const CYAN_450: Color32 = Color32::from_rgb(0x16, 0xc4, 0xe1); // OKLab midpoint of its neighbours
pub const CYAN_500: Color32 = Color32::from_rgb(0x06, 0xb6, 0xd4);
pub const CYAN_550: Color32 = Color32::from_rgb(0x07, 0xa3, 0xc3); // OKLab midpoint of its neighbours
pub const CYAN_600: Color32 = Color32::from_rgb(0x08, 0x91, 0xb2);
pub const CYAN_650: Color32 = Color32::from_rgb(0x0c, 0x82, 0xa1); // OKLab midpoint of its neighbours
/// The OKLab midpoint of 650 and 700: the one colour that reads at 4.5:1 under white text and at
/// 3:1 on the dark theme's panels ([`crate::theme::ACCENT`]); neither neighbour does both.
pub const CYAN_675: Color32 = Color32::from_rgb(0x0d, 0x7b, 0x98);
pub const CYAN_700: Color32 = Color32::from_rgb(0x0e, 0x74, 0x90);
pub const CYAN_750: Color32 = Color32::from_rgb(0x12, 0x69, 0x82); // OKLab midpoint of its neighbours
pub const CYAN_800: Color32 = Color32::from_rgb(0x15, 0x5e, 0x75);
pub const CYAN_850: Color32 = Color32::from_rgb(0x16, 0x56, 0x6c); // OKLab midpoint of its neighbours
pub const CYAN_900: Color32 = Color32::from_rgb(0x16, 0x4e, 0x63);
pub const CYAN_925: Color32 = Color32::from_rgb(0x0f, 0x40, 0x53); // OKLab midpoint of its neighbours
pub const CYAN_950: Color32 = Color32::from_rgb(0x08, 0x33, 0x44);

#[cfg(test)]
mod tests {
    use super::*;
    use reissbrett_color::{Color, Oklch, oklab_cones, srgb_from_oklab_cones};

    macro_rules! scale {
        ($($step:literal => $c:ident),* $(,)?) => {
            [$(($step, $c)),*]
        };
    }

    /// Every step of each scale in order, light to dark, as (Tailwind step, colour); the odd
    /// entries lie between two whole steps.
    fn scales() -> [(&'static str, [(u16, Color32); 21]); 2] {
        [
            (
                "gray",
                scale![50 => GRAY_50, 75 => GRAY_75, 100 => GRAY_100, 150 => GRAY_150, 200 => GRAY_200, 250 => GRAY_250, 300 => GRAY_300,
                    350 => GRAY_350, 400 => GRAY_400, 450 => GRAY_450, 500 => GRAY_500, 550 => GRAY_550, 600 => GRAY_600, 650 => GRAY_650,
                    700 => GRAY_700, 750 => GRAY_750, 800 => GRAY_800, 850 => GRAY_850, 900 => GRAY_900, 925 => GRAY_925, 950 => GRAY_950],
            ),
            (
                "cyan",
                scale![50 => CYAN_50, 75 => CYAN_75, 100 => CYAN_100, 150 => CYAN_150, 200 => CYAN_200, 250 => CYAN_250, 300 => CYAN_300,
                    350 => CYAN_350, 400 => CYAN_400, 450 => CYAN_450, 500 => CYAN_500, 550 => CYAN_550, 600 => CYAN_600, 650 => CYAN_650,
                    700 => CYAN_700, 750 => CYAN_750, 800 => CYAN_800, 850 => CYAN_850, 900 => CYAN_900, 925 => CYAN_925, 950 => CYAN_950],
            ),
        ]
    }

    fn color(x: Color32) -> Color {
        Color::new(f32::from(x.r()) / 255.0, f32::from(x.g()) / 255.0, f32::from(x.b()) / 255.0, 1.0)
    }

    fn lightness(x: Color32) -> f32 {
        Oklch::from_color(color(x)).l
    }

    #[test]
    fn each_scale_darkens_step_by_step() {
        for (name, steps) in scales() {
            for pair in steps.windows(2) {
                assert!(pair[0].0 < pair[1].0, "{name}: steps in order");
                assert!(lightness(pair[0].1) > lightness(pair[1].1), "{name} {} is lighter than {}", pair[0].0, pair[1].0);
            }
        }
    }

    /// The sRGB channels (0 to 255) of the OKLab midpoint of `lo` and `hi`.
    fn midpoint(lo: Color32, hi: Color32) -> [f32; 3] {
        let cones = |c: Color32| oklab_cones([c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0));
        let (a, b) = (cones(lo), cones(hi));
        srgb_from_oklab_cones(std::array::from_fn(|k| (a[k] + b[k]) / 2.0)).map(|v| (v * 255.0).round())
    }

    #[test]
    fn the_steps_between_are_the_oklab_midpoint_of_their_neighbours() {
        for (name, steps) in scales() {
            for i in (1..steps.len()).step_by(2) {
                let ((step, c), lo, hi) = (steps[i], steps[i - 1].1, steps[i + 1].1);
                for (got, want) in [c.r(), c.g(), c.b()].into_iter().zip(midpoint(lo, hi)) {
                    assert!((f32::from(got) - want).abs() <= 1.0, "{name} {step}: {c:?} is not the OKLab midpoint of {lo:?} and {hi:?}");
                }
                assert!(lightness(lo) > lightness(c) && lightness(c) > lightness(hi), "{name} {step} lies between its neighbours");
            }
        }
    }

    #[test]
    fn cyan_675_is_the_oklab_midpoint_of_650_and_700() {
        for (got, want) in [CYAN_675.r(), CYAN_675.g(), CYAN_675.b()].into_iter().zip(midpoint(CYAN_650, CYAN_700)) {
            assert!((f32::from(got) - want).abs() <= 1.0, "{CYAN_675:?} is not the OKLab midpoint of {CYAN_650:?} and {CYAN_700:?}");
        }
        assert!(lightness(CYAN_650) > lightness(CYAN_675) && lightness(CYAN_675) > lightness(CYAN_700));
    }
}
