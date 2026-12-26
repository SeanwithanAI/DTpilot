//! Measurements on darktable's scene-linear render of a photo (as-shot white balance, no exposure
//! change, no presets, linear values in sRGB primaries): brightness, dynamic range, clipping, the color
//! cast left in neutral areas, and simple content cues.

use pe_core::color::{linear_srgb_to_oklab, linear_srgb_to_xyz, xy_to_temperature_tint, xyz_to_xy};
use pe_core::image::RgbImage;
use serde::{Deserialize, Serialize};

/// What dtpilot measures on a photo. Luminance is linear (Y of linear sRGB).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measurements {
    pub width: usize,
    pub height: usize,
    /// Luminance at the 1st, 5th, 25th, 50th, 75th, 95th and 99th percentile.
    pub luminance_percentiles: [f64; 7],
    /// Geometric mean luminance, each pixel at least [`NOISE_FLOOR`]: the scene's "key".
    pub log_mean_luminance: f64,
    /// log2(p99.5 / p0.5) of luminance, in EV, with both at least [`NOISE_FLOOR`] (so at most 14).
    pub dynamic_range_ev: f64,
    /// Share of pixels at the sensor's clipping plateau.
    pub clipped: f64,
    /// Correlated color temperature (K) and tint (Adobe's scale, positive is green) of the average
    /// near-neutral midtone, after the camera's white balance. Neutral grey is D65: about 6500 K and
    /// tint +10; a lower temperature is a warm cast. `None` if
    /// too few near-neutral pixels.
    pub neutral_cast: Option<(f64, f64)>,
    /// Share of near-neutral midtone pixels the cast was measured on.
    pub neutral_share: f64,
    /// Mean Oklab chroma (colorfulness), about 0.02 for muted and 0.1 for very colorful scenes.
    pub mean_chroma: f64,
    /// Share of the top third that is blue (Oklab hue 230 to 300°) and at least 1.5 times the median
    /// brightness: sky.
    pub sky_share: f64,
    /// Share of the frame that is saturated green (foliage).
    pub green_share: f64,
    /// Share of the frame that is warm and saturated (orange/red: tungsten, neon, sunset, skin).
    pub warm_share: f64,
}

/// Luminance below this is sensor noise: 14 EV under white (1.0), about the cameras' range.
/// darktable's render has pixels at or below zero in deep shadows (black level subtracted from
/// noise); without a floor they would make the range of every night photo look endless.
pub const NOISE_FLOOR: f64 = 1.0 / 16384.0;

fn luminance(p: [f32; 3]) -> f64 {
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    let index = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[index]
}

/// Measures a scene-linear render (linear sRGB values).
pub fn measure(image: &RgbImage) -> Measurements {
    let count = image.pixels.len().max(1);
    let mut lum: Vec<f64> = image
        .pixels
        .iter()
        .map(|p| luminance(*p).max(0.0))
        .collect();
    lum.sort_by(f64::total_cmp);
    let percentiles = [0.01, 0.05, 0.25, 0.5, 0.75, 0.95, 0.99].map(|q| percentile(&lum, q));
    let floor = NOISE_FLOOR;
    let log_mean = (lum.iter().map(|y| y.max(floor).ln()).sum::<f64>() / count as f64).exp();
    let dynamic_range =
        (percentile(&lum, 0.995).max(floor) / percentile(&lum, 0.005).max(floor)).log2();

    // Clipping plateau: pixels whose brightest channel is within 2 % of the image's maximum, when
    // that maximum looks like a sensor limit (darktable's highlight handling flattens it).
    let peak = image
        .pixels
        .iter()
        .map(|p| p[0].max(p[1]).max(p[2]))
        .fold(0.0f32, f32::max);
    let clipped = if peak > 0.0 {
        image
            .pixels
            .iter()
            .filter(|p| p[0].max(p[1]).max(p[2]) >= peak * 0.98)
            .count() as f64
            / count as f64
    } else {
        0.0
    };
    // A plateau of a single pixel is just the brightest pixel, not clipping.
    let clipped = if clipped * count as f64 <= 1.0 {
        0.0
    } else {
        clipped
    };

    let (low, high) = (percentiles[2], percentiles[5]);
    let mut neutral_xyz = [0.0f64; 3];
    let mut neutral = 0usize;
    let (mut chroma_sum, mut sky, mut green, mut warm) = (0.0f64, 0usize, 0usize, 0usize);
    let top_rows = image.height / 3;
    for (i, p) in image.pixels.iter().enumerate() {
        let y = luminance(*p);
        let positive = p.map(|v| v.max(0.0));
        let lab = linear_srgb_to_oklab(positive);
        let (a, b) = (f64::from(lab[1]), f64::from(lab[2]));
        let chroma = a.hypot(b);
        let hue = b.atan2(a).to_degrees().rem_euclid(360.0);
        chroma_sum += chroma;
        if y >= low && y <= high && chroma < 0.04 {
            let xyz = linear_srgb_to_xyz(positive);
            for c in 0..3 {
                neutral_xyz[c] += f64::from(xyz[c]);
            }
            neutral += 1;
        }
        if i / image.width.max(1) < top_rows
            && y >= percentiles[3] * 1.5
            && chroma > 0.02
            && (230.0..=300.0).contains(&hue)
        {
            sky += 1;
        }
        if chroma > 0.04 && (110.0..=170.0).contains(&hue) {
            green += 1;
        }
        if chroma > 0.06 && (20.0..=90.0).contains(&hue) {
            warm += 1;
        }
    }
    let neutral_share = neutral as f64 / count as f64;
    let neutral_cast = (neutral_share >= 0.02).then(|| {
        let (t, tint) = xy_to_temperature_tint(xyz_to_xy(neutral_xyz));
        (t, tint)
    });
    Measurements {
        width: image.width,
        height: image.height,
        luminance_percentiles: percentiles,
        log_mean_luminance: log_mean,
        dynamic_range_ev: dynamic_range,
        clipped,
        neutral_cast,
        neutral_share,
        mean_chroma: chroma_sum / count as f64,
        sky_share: sky as f64 / (top_rows * image.width).max(1) as f64,
        green_share: green as f64 / count as f64,
        warm_share: warm as f64 / count as f64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grey_card_is_neutral_and_has_no_range() {
        let image = RgbImage::filled(64, 48, [0.18, 0.18, 0.18]);
        let m = measure(&image);
        assert!((m.log_mean_luminance - 0.18).abs() < 1e-4);
        assert!(m.dynamic_range_ev.abs() < 1e-6);
        let (t, tint) = m.neutral_cast.unwrap();
        assert!((t - 6504.0).abs() < 60.0, "{t}");
        assert!((tint - 9.8).abs() < 1.0, "{tint}");
        assert!(m.sky_share == 0.0 && m.green_share == 0.0);
    }

    #[test]
    fn a_warm_cast_and_a_blue_sky_are_seen() {
        let mut image = RgbImage::filled(60, 60, [0.20, 0.17, 0.12]);
        for p in &mut image.pixels[..60 * 20] {
            *p = [0.25, 0.45, 0.9];
        }
        let m = measure(&image);
        assert!(m.sky_share > 0.9, "{m:?}");
        assert!(m.neutral_cast.unwrap().0 < 5000.0, "{m:?}");
    }

    #[test]
    fn black_and_negative_pixels_stop_at_the_noise_floor() {
        let mut image = RgbImage::filled(10, 10, [0.5, 0.5, 0.5]);
        for p in &mut image.pixels[..50] {
            *p = [-0.001, 0.0, 0.0];
        }
        let m = measure(&image);
        let range = (0.5 / NOISE_FLOOR).log2();
        assert!((m.dynamic_range_ev - range).abs() < 1e-9, "{m:?}");
        let key = (0.5f64.log2() + NOISE_FLOOR.log2()) / 2.0;
        assert!((m.log_mean_luminance.log2() - key).abs() < 1e-9, "{m:?}");
    }
}
