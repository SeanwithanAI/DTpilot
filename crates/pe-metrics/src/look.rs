//! Look statistics: what a style changes in a picture, measured so that two different scenes can be
//! compared (Phase 3, style mimic). All in OKLab on the display-referred (sRGB) image:
//!
//! - tone: lightness percentiles;
//! - highlights: the lightness of the brightest 1 % and 0.2 % (a blown sign, a lamp);
//! - vignette: how much darker the edges are than the center;
//! - grain: the fine texture of the midtones, measured separately on a larger image
//!   ([`grain_of`]), as grain is finer than a pixel of the small images the rest is measured on;
//! - color amount: chroma percentiles;
//! - split toning: the mean tint (a, b) of the near-neutral shadows, midtones and highlights;
//! - saturation by hue: the mean chroma of colored pixels in six hue sectors.
//!
//! How much of each hue a scene contains is content, not look: it is kept (`hue_share`) to weigh
//! the hue terms, but not compared itself.

use pe_core::color::linear_srgb_to_oklab;
use serde::{Deserialize, Serialize};

use crate::LinearImage;

/// Lightness percentiles measured, in percent.
pub const LIGHTNESS_PERCENTILES: [f64; 5] = [5.0, 25.0, 50.0, 75.0, 95.0];
/// Chroma percentiles measured, in percent.
pub const CHROMA_PERCENTILES: [f64; 3] = [50.0, 75.0, 90.0];
/// Lightness percentiles of the brightest pixels, in percent.
pub const HIGHLIGHT_PERCENTILES: [f64; 2] = [99.0, 99.8];
/// Weight of the highlights term in the distance. A blown light is easy to see, but the term spans
/// a wide range (25 to 38 between the owner's references, against 3 to 23 for tone), so it weighs
/// a tenth.
const HIGHLIGHT_WEIGHT: f32 = 0.1;
/// Weight of the vignette term (it depends on the scene's composition too).
const VIGNETTE_WEIGHT: f32 = 0.25;
/// Weight of the grain term. In darktable, grain at strength 30 raises [`grain_of`] by about 0.007
/// (0.7 distance units); at weight 4 it costs as much as 1.4 units of tone.
const GRAIN_WEIGHT: f32 = 4.0;
/// The edge ring and the center of the vignette statistic, in normalized radius (0 at the center,
/// 1 at a corner, the image's aspect ratio taken out).
const VIGNETTE_EDGE: f32 = 0.8;
const VIGNETTE_CENTER: f32 = 0.4;
/// Midtones whose texture counts as grain, in OKLab lightness.
const GRAIN_BAND: [f32; 2] = [0.15, 0.7];
/// Tone bands for the tints: shadows below 0.4 OKLab lightness, highlights above 0.7.
const BANDS: [f32; 2] = [0.4, 0.7];
/// The tints are measured on pixels below this OKLab chroma (clouds, stone, roads, skin in shade).
const NEAR_NEUTRAL: f32 = 0.06;
/// A pixel counts as colored above this OKLab chroma.
const COLORED: f32 = 0.03;
/// A band or hue sector needs this share of the pixels, in both images, to be compared.
const MIN_SHARE: f32 = 0.02;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LookStats {
    pub lightness: [f32; 5],
    /// Lightness at [`HIGHLIGHT_PERCENTILES`].
    #[serde(default)]
    pub highlights: [f32; 2],
    /// Mean lightness of the edge ring minus that of the center: negative when the edges are
    /// darker.
    #[serde(default)]
    pub vignette: f32,
    /// The grain, [`grain_of`] a larger image, when measured ([`LookStats::with_grain`]).
    #[serde(default)]
    pub grain: Option<f32>,
    pub chroma: [f32; 3],
    /// Mean (a, b) of the near-neutral pixels of the shadows, midtones and highlights: the cast a
    /// grade gives them.
    pub tint: [[f32; 2]; 3],
    /// Share of the pixels that are near-neutral and in each tone band.
    pub band_share: [f32; 3],
    /// Mean chroma of the colored pixels in each 60° hue sector, starting at red (0°).
    pub hue_chroma: [f32; 6],
    /// Share of the pixels that are colored and in each sector.
    pub hue_share: [f32; 6],
    /// Mean (a, b) of the colored warm and cool pixels: which way they lean (blue or teal, red or
    /// orange), which neither the near-neutral tints nor the chroma by hue can tell.
    #[serde(default)]
    pub cast: [[f32; 2]; 2],
    /// Share of the pixels that are colored and warm, and colored and cool.
    #[serde(default)]
    pub cast_share: [f32; 2],
}

/// The hues, in OKLab degrees, that count as cool in [`LookStats::cast`]: green-cyan to violet.
const COOL_HUES: std::ops::Range<f32> = 150.0..330.0;

/// How far apart two looks are, and its parts (each a root mean square, in OKLab units × 100).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LookDistance {
    pub total: f32,
    pub tone: f32,
    pub color_amount: f32,
    pub tint: f32,
    pub hue: f32,
    #[serde(default)]
    pub highlights: f32,
    #[serde(default)]
    pub vignette: f32,
    /// 0 unless both looks have their grain measured.
    #[serde(default)]
    pub grain: f32,
    /// How differently the warm and the cool colors lean. Not in `total`.
    #[serde(default)]
    pub cast: f32,
}

/// The grain of a picture: the median, over its midtones, of how far each pixel's OKLab lightness
/// is from the mean of its 3×3 neighborhood. Measure both looks at the same size, about 1200
/// pixels (darktable's grain is finer than a pixel at the 400 pixels of the other statistics).
pub fn grain_of(image: &LinearImage) -> f32 {
    let (w, h) = (image.width, image.height);
    if w < 3 || h < 3 {
        return 0.0;
    }
    let lightness: Vec<f32> = image
        .pixels
        .iter()
        .map(|p| linear_srgb_to_oklab(p.map(|v| v.clamp(0.0, 1.0)))[0])
        .collect();
    let mut texture = Vec::new();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let l = lightness[y * w + x];
            if l < GRAIN_BAND[0] || l > GRAIN_BAND[1] {
                continue;
            }
            let mut sum = 0.0;
            for dy in 0..3 {
                for dx in 0..3 {
                    sum += lightness[(y + dy - 1) * w + x + dx - 1];
                }
            }
            texture.push((l - sum / 9.0).abs());
        }
    }
    texture.sort_unstable_by(f32::total_cmp);
    percentile(&texture, 50.0)
}

impl LookStats {
    /// These measurements plus what `full` differs from `fast` by: two renders of another edit of
    /// the same photo, in full quality and as fast as this one. The grain is kept as it is.
    pub fn corrected(&self, full: &Self, fast: &Self) -> Self {
        fn add<const N: usize>(now: [f32; N], full: [f32; N], fast: [f32; N]) -> [f32; N] {
            std::array::from_fn(|i| now[i] + full[i] - fast[i])
        }
        let amount = |v: f32| v.max(0.0);
        Self {
            lightness: add(self.lightness, full.lightness, fast.lightness).map(amount),
            highlights: add(self.highlights, full.highlights, fast.highlights).map(amount),
            vignette: self.vignette + full.vignette - fast.vignette,
            grain: self.grain,
            chroma: add(self.chroma, full.chroma, fast.chroma).map(amount),
            tint: std::array::from_fn(|i| add(self.tint[i], full.tint[i], fast.tint[i])),
            band_share: add(self.band_share, full.band_share, fast.band_share).map(amount),
            hue_chroma: add(self.hue_chroma, full.hue_chroma, fast.hue_chroma).map(amount),
            hue_share: add(self.hue_share, full.hue_share, fast.hue_share).map(amount),
            cast: std::array::from_fn(|i| add(self.cast[i], full.cast[i], fast.cast[i])),
            cast_share: add(self.cast_share, full.cast_share, fast.cast_share).map(amount),
        }
    }

    /// These statistics with the grain of `larger`, the same picture at about 1200 pixels.
    pub fn with_grain(self, larger: &LinearImage) -> Self {
        Self {
            grain: Some(grain_of(larger)),
            ..self
        }
    }

    /// The look `strength` of the way from this one to `other` (0: this, 1: `other`): every
    /// statistic moved in a straight line, the shares that weigh them too. Look matching's
    /// target for a photo (Phase 3).
    pub fn toward(&self, other: &LookStats, strength: f32) -> LookStats {
        let t = strength.clamp(0.0, 1.0);
        if t == 0.0 {
            return self.clone();
        }
        if t == 1.0 {
            return other.clone();
        }
        let mix = |a: f32, b: f32| a + (b - a) * t;
        fn each<const N: usize>(
            a: &[f32; N],
            b: &[f32; N],
            mix: impl Fn(f32, f32) -> f32,
        ) -> [f32; N] {
            std::array::from_fn(|i| mix(a[i], b[i]))
        }
        LookStats {
            lightness: each(&self.lightness, &other.lightness, mix),
            highlights: each(&self.highlights, &other.highlights, mix),
            vignette: mix(self.vignette, other.vignette),
            grain: match (self.grain, other.grain) {
                (Some(a), Some(b)) => Some(mix(a, b)),
                _ => None,
            },
            chroma: each(&self.chroma, &other.chroma, mix),
            tint: std::array::from_fn(|i| each(&self.tint[i], &other.tint[i], mix)),
            band_share: each(&self.band_share, &other.band_share, mix),
            hue_chroma: each(&self.hue_chroma, &other.hue_chroma, mix),
            hue_share: each(&self.hue_share, &other.hue_share, mix),
            cast: std::array::from_fn(|i| each(&self.cast[i], &other.cast[i], mix)),
            cast_share: each(&self.cast_share, &other.cast_share, mix),
        }
    }
}

impl LookDistance {
    /// The total of tone, color amount, tint and saturation by hue only: what tone and tint are
    /// fitted to in style mimic, so that they cannot lower the brightest pixels' lightness by
    /// tinting them; vignette and grain have their own stages.
    pub fn tone_and_color(&self) -> f32 {
        ((self.tone.powi(2)
            + self.color_amount.powi(2)
            + self.tint.powi(2)
            + 0.25 * self.hue.powi(2))
            / 3.25)
            .sqrt()
    }

    /// [`LookDistance::tone_and_color`] with the lean of the warm and cool colors, weighed as
    /// much as tone: what `autopilot --look-closest` fits.
    pub fn closeness(&self) -> f32 {
        ((3.25 * self.tone_and_color().powi(2) + self.cast.powi(2)) / 4.25).sqrt()
    }
}

fn percentile(sorted: &[f32], p: f64) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * p / 100.0).round() as usize]
}

impl LookStats {
    pub fn of(image: &LinearImage) -> Self {
        let mut lightness = Vec::with_capacity(image.pixels.len());
        let mut chroma = Vec::with_capacity(image.pixels.len());
        let mut tint_sum = [[0.0f64; 2]; 3];
        let mut band_count = [0usize; 3];
        let mut hue_sum = [0.0f64; 6];
        let mut hue_count = [0usize; 6];
        let mut cast_sum = [[0.0f64; 2]; 2];
        let mut cast_count = [0usize; 2];
        let (mut edge, mut center) = ((0.0f64, 0usize), (0.0f64, 0usize));
        let (w, h) = (image.width.max(1) as f32, image.height.max(1) as f32);
        for (i, p) in image.pixels.iter().enumerate() {
            let lab = linear_srgb_to_oklab(p.map(|v| v.clamp(0.0, 1.0)));
            let (x, y) = (
                (i % image.width.max(1)) as f32,
                (i / image.width.max(1)) as f32,
            );
            let r = ((x + 0.5) / w - 0.5).hypot((y + 0.5) / h - 0.5) / 0.5f32.hypot(0.5);
            if r > VIGNETTE_EDGE {
                edge.0 += lab[0] as f64;
                edge.1 += 1;
            } else if r < VIGNETTE_CENTER {
                center.0 += lab[0] as f64;
                center.1 += 1;
            }
            let c = lab[1].hypot(lab[2]);
            lightness.push(lab[0]);
            chroma.push(c);
            let band = if lab[0] < BANDS[0] {
                0
            } else if lab[0] < BANDS[1] {
                1
            } else {
                2
            };
            // A grade shows in the near-neutral areas; a blue sky or a red wall is the scene.
            if c < NEAR_NEUTRAL {
                tint_sum[band][0] += lab[1] as f64;
                tint_sum[band][1] += lab[2] as f64;
                band_count[band] += 1;
            }
            if c > COLORED {
                let hue = lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0);
                let sector = ((hue / 60.0) as usize).min(5);
                hue_sum[sector] += c as f64;
                hue_count[sector] += 1;
                let side = usize::from(COOL_HUES.contains(&hue));
                cast_sum[side][0] += lab[1] as f64;
                cast_sum[side][1] += lab[2] as f64;
                cast_count[side] += 1;
            }
        }
        lightness.sort_unstable_by(f32::total_cmp);
        chroma.sort_unstable_by(f32::total_cmp);
        let n = image.pixels.len().max(1) as f32;
        Self {
            lightness: LIGHTNESS_PERCENTILES.map(|p| percentile(&lightness, p)),
            highlights: HIGHLIGHT_PERCENTILES.map(|p| percentile(&lightness, p)),
            vignette: (edge.0 / edge.1.max(1) as f64 - center.0 / center.1.max(1) as f64) as f32,
            grain: None,
            chroma: CHROMA_PERCENTILES.map(|p| percentile(&chroma, p)),
            tint: [0, 1, 2].map(|b| {
                let k = band_count[b].max(1) as f64;
                [(tint_sum[b][0] / k) as f32, (tint_sum[b][1] / k) as f32]
            }),
            band_share: band_count.map(|c| c as f32 / n),
            hue_chroma: [0, 1, 2, 3, 4, 5]
                .map(|s| (hue_sum[s] / hue_count[s].max(1) as f64) as f32),
            hue_share: hue_count.map(|c| c as f32 / n),
            cast: [0, 1].map(|s| cast_sum[s].map(|v| (v / cast_count[s].max(1) as f64) as f32)),
            cast_share: cast_count.map(|c| c as f32 / n),
        }
    }

    /// The distance to a reference look. Tone and color amount weigh most, then the tints (a cast
    /// is easy to see), then saturation by hue (a quarter weight: it also depends on what is
    /// shown), the vignette (a quarter: composition darkens edges too), the highlights (a tenth,
    /// [`HIGHLIGHT_WEIGHT`]) and, when both looks have it measured, the grain.
    /// Tint and hue terms count only where both images have at least 2 % of their pixels; each tone
    /// band's tint weighs by the reference's share of near-neutral pixels in it.
    pub fn distance(&self, reference: &Self) -> LookDistance {
        let rms = |pairs: &[(f32, f32)]| {
            if pairs.is_empty() {
                0.0
            } else {
                (pairs.iter().map(|(a, b)| (a - b).powi(2)).sum::<f32>() / pairs.len() as f32)
                    .sqrt()
                    * 100.0
            }
        };
        let tone = rms(&self
            .lightness
            .iter()
            .zip(&reference.lightness)
            .map(|(a, b)| (*a, *b))
            .collect::<Vec<_>>());
        let color_amount = rms(&self
            .chroma
            .iter()
            .zip(&reference.chroma)
            .map(|(a, b)| (*a, *b))
            .collect::<Vec<_>>());
        // Each band weighs as much as the reference's near-neutral pixels in it: the cast of the
        // shadows that fill a night scene is what the eye sees, not that of a few midtones.
        let (mut tint_sum, mut tint_weight) = (0.0f32, 0.0f32);
        for b in 0..3 {
            if self.band_share[b] >= MIN_SHARE && reference.band_share[b] >= MIN_SHARE {
                let w = reference.band_share[b];
                let da = self.tint[b][0] - reference.tint[b][0];
                let db = self.tint[b][1] - reference.tint[b][1];
                tint_sum += w * (da * da + db * db) / 2.0;
                tint_weight += w;
            }
        }
        let tint = if tint_weight > 0.0 {
            (tint_sum / tint_weight).sqrt() * 100.0
        } else {
            0.0
        };
        let hues: Vec<(f32, f32)> = (0..6)
            .filter(|&s| self.hue_share[s] >= MIN_SHARE && reference.hue_share[s] >= MIN_SHARE)
            .map(|s| (self.hue_chroma[s], reference.hue_chroma[s]))
            .collect();
        let hue = rms(&hues);
        let highlights = rms(&self
            .highlights
            .iter()
            .zip(&reference.highlights)
            .map(|(a, b)| (*a, *b))
            .collect::<Vec<_>>());
        let casts: Vec<(f32, f32)> = (0..2)
            .filter(|&s| self.cast_share[s] >= MIN_SHARE && reference.cast_share[s] >= MIN_SHARE)
            .flat_map(|s| [0, 1].map(|c| (self.cast[s][c], reference.cast[s][c])))
            .collect();
        let cast = rms(&casts);
        let vignette = (self.vignette - reference.vignette).abs() * 100.0;
        let grain = match (self.grain, reference.grain) {
            (Some(a), Some(b)) => (a - b).abs() * 100.0,
            _ => 0.0,
        };
        let grain_weight = if self.grain.is_some() && reference.grain.is_some() {
            GRAIN_WEIGHT
        } else {
            0.0
        };
        let total = ((tone.powi(2)
            + color_amount.powi(2)
            + tint.powi(2)
            + 0.25 * hue.powi(2)
            + HIGHLIGHT_WEIGHT * highlights.powi(2)
            + VIGNETTE_WEIGHT * vignette.powi(2)
            + grain_weight * grain.powi(2))
            / (3.25 + HIGHLIGHT_WEIGHT + VIGNETTE_WEIGHT + grain_weight))
            .sqrt();
        LookDistance {
            cast,
            total,
            tone,
            color_amount,
            tint,
            hue,
            highlights,
            vignette,
            grain,
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_correction_takes_a_fast_render_to_the_full_one() {
        let full = LookStats::of(&scene(1.0, [1.0, 1.0, 1.0]));
        let fast = LookStats::of(&scene(1.1, [1.1, 1.0, 0.9]));
        // The edit the difference was measured on comes out as in full quality.
        assert!(fast.corrected(&full, &fast).distance(&full).total < 1e-3);
        // Without a difference nothing changes, and no amount gets negative.
        assert!(fast.corrected(&full, &full).distance(&fast).total < 1e-3);
        let dark = LookStats::of(&scene(0.0, [1.0, 1.0, 1.0]));
        let low = dark.corrected(&dark, &full);
        assert!(low.lightness.iter().chain(&low.chroma).all(|v| *v >= 0.0));
    }

    #[test]
    fn a_look_partway_to_another_is_between_them() {
        let dark = LookStats::of(&scene(0.3, [1.0, 1.0, 1.0]));
        let bright = LookStats::of(&scene(2.0, [1.2, 1.0, 0.8]));
        let half = dark.toward(&bright, 0.5);
        assert_eq!(dark.toward(&bright, 0.0), dark);
        assert_eq!(dark.toward(&bright, 1.0), bright);
        assert_eq!(dark.toward(&bright, 2.0), bright);
        let (a, b) = (half.distance(&dark).total, half.distance(&bright).total);
        assert!(a > 0.0 && b > 0.0, "{a} {b}");
        assert!(a < dark.distance(&bright).total && b < dark.distance(&bright).total);
        assert!((half.lightness[2] - (dark.lightness[2] + bright.lightness[2]) / 2.0).abs() < 1e-6);
    }

    use super::*;

    /// A gradient from dark to light with a color that depends on the position.
    fn scene(gain: f32, tint: [f32; 3]) -> LinearImage {
        LinearImage::from_fn(64, 64, |x, y| {
            let v = (x + 64 * y) as f32 / 4096.0 * gain;
            let hue = [(x % 3 == 0) as u8, (y % 3 == 0) as u8, 1];
            [0, 1, 2].map(|c| v * (0.6 + 0.4 * hue[c] as f32) * tint[c])
        })
    }

    #[test]
    fn the_same_look_is_at_zero_and_changes_are_seen() {
        let base = LookStats::of(&scene(1.0, [1.0, 1.0, 1.0]));
        assert_eq!(base.distance(&base).total, 0.0);
        let brighter = LookStats::of(&scene(2.0, [1.0, 1.0, 1.0]));
        let d = brighter.distance(&base);
        assert!(d.tone > 3.0, "{d:?}");
        let warm = LookStats::of(&scene(1.0, [1.2, 1.0, 0.8]));
        let d = warm.distance(&base);
        assert!(d.tint > 1.0 && d.tint > d.tone, "{d:?}");
        // Warmer means a higher b (yellow) in the midtones.
        assert!(warm.tint[1][1] > base.tint[1][1]);
        let shares: f32 = base.band_share.iter().sum();
        assert!(shares > 0.2 && shares <= 1.0 + 1e-5, "{shares}");
    }

    #[test]
    fn the_tint_of_the_band_that_fills_the_picture_weighs_most() {
        let mut reference = LookStats::of(&scene(1.0, [1.0, 1.0, 1.0]));
        reference.band_share = [0.9, 0.05, 0.05];
        reference.tint = [[0.0, 0.0]; 3];
        let mut shadows_off = reference.clone();
        shadows_off.tint[0] = [0.0, 0.02];
        let mut midtones_off = reference.clone();
        midtones_off.tint[1] = [0.0, 0.02];
        let (s, m) = (
            shadows_off.distance(&reference).tint,
            midtones_off.distance(&reference).tint,
        );
        assert!(s > 3.0 * m, "{s} vs {m}");
        // A cast over every band is its full size, as before.
        let mut all_off = reference.clone();
        all_off.tint = [[0.0, 0.02]; 3];
        let d = all_off.distance(&reference).tint;
        assert!((d - 0.02 / 2f32.sqrt() * 100.0).abs() < 1e-4, "{d}");
    }

    #[test]
    fn a_blown_light_is_seen_in_the_highlights() {
        let base = LookStats::of(&scene(0.3, [1.0, 1.0, 1.0]));
        // The same scene with its brightest 0.5 % pushed to white.
        let mut image = scene(0.3, [1.0, 1.0, 1.0]);
        let n = image.pixels.len();
        for p in &mut image.pixels[n - n / 200..] {
            *p = [1.0; 3];
        }
        let blown = LookStats::of(&image);
        let d = blown.distance(&base);
        assert!(d.highlights > 1.0 && d.highlights > 3.0 * d.tone, "{d:?}");
        assert!(d.total > d.tone_and_color() && blown.highlights[1] > base.highlights[1]);
        let same = base.distance(&base);
        assert_eq!((same.total, same.tone_and_color()), (0.0, 0.0));
    }

    #[test]
    fn dark_edges_and_grain_are_seen() {
        let flat = |x: usize, y: usize, edge_gain: f32, noise: f32| {
            let r = ((x as f32 + 0.5) / 64.0 - 0.5).hypot((y as f32 + 0.5) / 64.0 - 0.5)
                / std::f32::consts::FRAC_1_SQRT_2;
            let n = if (x * 7 + y * 13).is_multiple_of(2) {
                noise
            } else {
                -noise
            };
            let v = 0.2 * (1.0 - (1.0 - edge_gain) * r * r) * (1.0 + n);
            [v; 3]
        };
        let plain = LookStats::of(&LinearImage::from_fn(64, 64, |x, y| flat(x, y, 1.0, 0.0)));
        let dark = LookStats::of(&LinearImage::from_fn(64, 64, |x, y| flat(x, y, 0.5, 0.0)));
        assert!(plain.vignette.abs() < 1e-3, "{}", plain.vignette);
        assert!(dark.vignette < -0.05, "{}", dark.vignette);
        assert!(dark.distance(&plain).vignette > 5.0);
        // Grain counts only when both looks have it.
        let smooth = LinearImage::from_fn(64, 64, |x, y| flat(x, y, 1.0, 0.0));
        let grainy = LinearImage::from_fn(64, 64, |x, y| flat(x, y, 1.0, 0.1));
        assert!(grain_of(&grainy) > grain_of(&smooth) + 0.01);
        let a = plain.clone().with_grain(&smooth);
        let b = plain.clone().with_grain(&grainy);
        assert!(b.distance(&a).grain > 1.0 && b.distance(&a).total > 0.0);
        assert_eq!(b.distance(&plain).grain, 0.0);
        assert_eq!(b.distance(&plain).total, 0.0);
    }

    #[test]
    fn a_grey_image_has_no_color_terms() {
        let grey = LookStats::of(&LinearImage::from_fn(32, 32, |x, _| [x as f32 / 32.0; 3]));
        assert!(grey.hue_share.iter().all(|&s| s == 0.0));
        assert!(grey.chroma[2] < 1e-3);
        let d = grey.distance(&grey);
        assert_eq!((d.hue, d.tint), (0.0, 0.0));
    }
}

#[cfg(test)]
mod reference_tests {
    use super::*;

    #[test]
    fn the_same_photo_is_closer_than_every_other_look() {
        let load = |rel: &str| {
            let path = pe_testkit::reference_file(rel)?;
            Some(LookStats::of(
                &LinearImage::load_srgb(&path).unwrap().downscale(8),
            ))
        };
        // The owner's export of a photo and darktable's render of the same edit.
        let (Some(export), Some(render)) = (
            load("look-references/photo-25.jpg"),
            load("edited-examples/photo-24_current.jpg"),
        ) else {
            return;
        };
        let same = render.distance(&export).total;
        // Without the highlights, which differ: in the owner's export the sign is darkened (a
        // drawn mask), in darktable's render of the sidecar it is blown.
        let d = render.distance(&export);
        assert!(d.tone_and_color() < 2.5, "{d:?}");
        assert!(d.highlights > 10.0, "{d:?}");
        for other in [
            "look-references/photo-01.jpg",
            "look-references/photo-13.jpg",
            "look-references/photo-31.jpg",
            "look-references/photo-10.jpg",
        ] {
            let Some(look) = load(other) else { return };
            let d = render.distance(&look).total;
            assert!(d > same, "{other}: {d} vs {same}");
        }
    }
}
