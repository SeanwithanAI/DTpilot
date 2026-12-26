//! Image comparison: color difference statistics, SSIM and compact fingerprints.
//!
//! Limitation until `pe-color` exists (Phase 1): image files are decoded as sRGB and any embedded
//! ICC profile is ignored. The darktable reference renders are sRGB, so this is correct for them.

pub mod look;

use std::path::Path;

use anyhow::{Context, Result, ensure};
use pe_core::color::{
    REC2020_TO_XYZ, SRGB_TO_XYZ, delta_e_2000, linear_srgb_to_lab, linear_srgb_to_oklab,
    linear_to_srgb, srgb_to_linear,
};
use pe_core::image::RgbImage;
use pe_core::matrix;
use serde::{Deserialize, Serialize};

pub use look::{LookDistance, LookStats, grain_of};

/// Decodes an image file of any size. Full-resolution floating point renders exceed the `image`
/// crate's default memory limit, and these are our own files, so the limit is lifted.
fn decode_file(path: &Path) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?
        .with_guessed_format()
        .with_context(|| format!("cannot read {}", path.display()))?;
    reader.no_limits();
    reader
        .decode()
        .with_context(|| format!("cannot decode {}", path.display()))
}

/// An RGB image in linear sRGB, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct LinearImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[f32; 3]>,
}

impl LinearImage {
    /// Creates an image filled with one color.
    pub fn filled(width: usize, height: usize, color: [f32; 3]) -> Self {
        Self {
            width,
            height,
            pixels: vec![color; width * height],
        }
    }

    /// Creates an image from a function of pixel coordinates.
    pub fn from_fn(width: usize, height: usize, f: impl Fn(usize, usize) -> [f32; 3]) -> Self {
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                pixels.push(f(x, y));
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Builds an image from 8-bit sRGB bytes (`width * height * 3`, row-major).
    pub fn from_srgb8(width: usize, height: usize, rgb8: &[u8]) -> Result<Self> {
        ensure!(
            rgb8.len() == width * height * 3,
            "byte count does not match the dimensions"
        );
        let table: Vec<f32> = (0..=255u8)
            .map(|v| srgb_to_linear(f32::from(v) / 255.0))
            .collect();
        let pixels = rgb8
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| p.map(|v| table[usize::from(v)]))
            .collect();
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Loads a JPEG, PNG or TIFF, interpreting pixel values as sRGB.
    pub fn load_srgb(path: &Path) -> Result<Self> {
        let decoded = decode_file(path)?;
        let rgb = decoded.into_rgb32f();
        let (width, height) = (rgb.width() as usize, rgb.height() as usize);
        let pixels = rgb
            .pixels()
            .map(|p| {
                [
                    srgb_to_linear(p[0]),
                    srgb_to_linear(p[1]),
                    srgb_to_linear(p[2]),
                ]
            })
            .collect();
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Converts an image in linear Rec.2020 to linear sRGB. Colors outside the sRGB gamut keep
    /// their negative components, so no color information is lost.
    pub fn from_rec2020(image: &RgbImage) -> Self {
        let to_srgb = matrix::to_f32(&matrix::mul(
            &matrix::inverse(&SRGB_TO_XYZ).expect("sRGB matrix is invertible"),
            &REC2020_TO_XYZ,
        ));
        Self {
            width: image.width,
            height: image.height,
            pixels: image
                .pixels
                .iter()
                .map(|&p| matrix::apply(&to_srgb, p))
                .collect(),
        }
    }

    /// Loads an image file whose pixel values are linear Rec.2020, such as a floating point TIFF
    /// exported by darktable with the `LIN_REC2020` profile. The embedded profile is not read.
    pub fn load_linear_rec2020(path: &Path) -> Result<Self> {
        let decoded = decode_file(path)?;
        let rgb = decoded.into_rgb32f();
        let image = RgbImage {
            width: rgb.width() as usize,
            height: rgb.height() as usize,
            pixels: rgb.pixels().map(|p| [p[0], p[1], p[2]]).collect(),
        };
        Ok(Self::from_rec2020(&image))
    }

    /// Loads a floating point TIFF written by [`LinearImage::save_tiff`]: linear sRGB values
    /// stored as they are, including values below 0 and above 1.
    pub fn load_tiff(path: &Path) -> Result<Self> {
        let rgb = decode_file(path)?.into_rgb32f();
        Ok(Self {
            width: rgb.width() as usize,
            height: rgb.height() as usize,
            pixels: rgb.pixels().map(|p| [p[0], p[1], p[2]]).collect(),
        })
    }

    /// Writes the image as a 32-bit floating point TIFF holding the linear sRGB values unchanged.
    pub fn save_tiff(&self, path: &Path) -> Result<()> {
        let flat: Vec<f32> = self.pixels.iter().flatten().copied().collect();
        let buffer = image::Rgb32FImage::from_raw(self.width as u32, self.height as u32, flat)
            .context("image dimensions do not match its data")?;
        buffer
            .save_with_format(path, image::ImageFormat::Tiff)
            .with_context(|| format!("cannot write {}", path.display()))
    }

    /// Multiplies every value by `factor` (an exposure change).
    pub fn scaled(&self, factor: f32) -> Self {
        Self {
            width: self.width,
            height: self.height,
            pixels: self.pixels.iter().map(|p| p.map(|v| v * factor)).collect(),
        }
    }

    /// Mean relative luminance (Rec.709 weights).
    pub fn mean_luminance(&self) -> f64 {
        let sum: f64 = self
            .pixels
            .iter()
            .map(|p| (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]) as f64)
            .sum();
        sum / self.pixels.len() as f64
    }

    /// Shrinks by an integer factor, averaging blocks in linear light. Edge pixels that do not
    /// fill a whole block are dropped.
    pub fn downscale(&self, factor: usize) -> Self {
        assert!(factor >= 1, "factor must be at least 1");
        let (w, h) = (self.width / factor, self.height / factor);
        let norm = 1.0 / (factor * factor) as f32;
        Self::from_fn(w, h, |x, y| {
            let mut sum = [0.0f32; 3];
            for dy in 0..factor {
                let row = (y * factor + dy) * self.width;
                for dx in 0..factor {
                    let p = self.pixels[row + x * factor + dx];
                    sum[0] += p[0];
                    sum[1] += p[1];
                    sum[2] += p[2];
                }
            }
            [sum[0] * norm, sum[1] * norm, sum[2] * norm]
        })
    }

    /// Shrinks to an arbitrary smaller size by averaging, in linear light, the area each new
    /// pixel covers (partially covered source pixels count by their covered fraction).
    pub fn resized(&self, width: usize, height: usize) -> Self {
        assert!(width >= 1 && height >= 1, "size must be at least 1x1");
        assert!(
            width <= self.width && height <= self.height,
            "resized only shrinks"
        );
        // Fraction of each source index covered by target cell `i` along one axis.
        let spans = |target: usize, source: usize| -> Vec<Vec<(usize, f32)>> {
            let scale = source as f64 / target as f64;
            (0..target)
                .map(|i| {
                    let (start, end) = (i as f64 * scale, (i + 1) as f64 * scale);
                    let last = (end.ceil() as usize).min(source);
                    (start.floor() as usize..last)
                        .map(|s| {
                            let covered = (end.min((s + 1) as f64) - start.max(s as f64)).max(0.0);
                            (s, (covered / scale) as f32)
                        })
                        .collect()
                })
                .collect()
        };
        let (columns, rows) = (spans(width, self.width), spans(height, self.height));
        Self::from_fn(width, height, |x, y| {
            let mut sum = [0.0f32; 3];
            for (sy, wy) in &rows[y] {
                for (sx, wx) in &columns[x] {
                    let p = self.pixels[sy * self.width + sx];
                    let w = wx * wy;
                    sum[0] += p[0] * w;
                    sum[1] += p[1] * w;
                    sum[2] += p[2] * w;
                }
            }
            sum
        })
    }
}

/// Exposure factor that best maps `a` onto `b`: the median ratio of pixel luminances over the
/// midtones of `a`. The median ignores blown highlights, where raw converters legitimately differ
/// (clipping versus reconstruction) and would otherwise skew the factor for the whole image.
/// Returns 1.0 if `a` has no midtone pixels.
pub fn exposure_ratio(a: &LinearImage, b: &LinearImage) -> Result<f32> {
    ensure!(
        a.width == b.width && a.height == b.height,
        "image sizes differ"
    );
    let luminance = |p: &[f32; 3]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    let mut ratios: Vec<f32> = a
        .pixels
        .iter()
        .zip(&b.pixels)
        .filter_map(|(p, q)| {
            let (lp, lq) = (luminance(p), luminance(q));
            (lp > 0.01 && lp < 0.5 && lq > 0.0).then(|| lq / lp)
        })
        .collect();
    if ratios.is_empty() {
        return Ok(1.0);
    }
    ratios.sort_unstable_by(f32::total_cmp);
    Ok(ratios[ratios.len() / 2])
}

/// How well two differently tone-mapped renders of the same scene agree. Unlike [`compare`], this
/// does not expect equal pixel values: it asks whether hues match, whether light and dark areas
/// are ordered the same way, and whether neutral areas stay neutral.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookAgreement {
    /// Median luminance ratio reference / image over midtones.
    pub exposure_ratio: f32,
    /// Median absolute OKLab hue difference in degrees, over pixels that are clearly colored in
    /// both images.
    pub median_hue_difference_deg: f32,
    /// 90th percentile of the same.
    pub p90_hue_difference_deg: f32,
    /// Pearson correlation of log luminance, 1.0 when brightness ordering agrees perfectly.
    pub luminance_correlation: f32,
    /// Median OKLab chroma of the image where the reference is nearly neutral. Near 0 means no
    /// color cast relative to the reference.
    pub chroma_where_reference_is_neutral: f32,
    /// Number of pixels the hue statistics are based on.
    pub colored_pixels: usize,
}

/// Measures [`LookAgreement`] of `image` against `reference`. Sizes must match.
pub fn look_agreement(image: &LinearImage, reference: &LinearImage) -> Result<LookAgreement> {
    const COLORED: f32 = 0.05;
    const NEUTRAL: f32 = 0.015;
    let ratio = exposure_ratio(image, reference)?;
    let luminance = |p: &[f32; 3]| (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]).max(1e-5);

    let mut hue_differences = Vec::new();
    let mut neutral_chroma = Vec::new();
    let (mut sx, mut sy, mut sxx, mut syy, mut sxy, mut n) = (0.0f64, 0.0, 0.0, 0.0, 0.0, 0.0);
    for (p, q) in image.pixels.iter().zip(&reference.pixels) {
        // Clip to the display range the reference lives in, so blown areas compare fairly.
        let p = p.map(|v| (v * ratio).clamp(0.0, 1.0));
        let (a, b) = (linear_srgb_to_oklab(p), linear_srgb_to_oklab(*q));
        let (ca, cb) = (a[1].hypot(a[2]), b[1].hypot(b[2]));
        if ca > COLORED && cb > COLORED {
            let mut d = (a[2].atan2(a[1]) - b[2].atan2(b[1])).to_degrees().abs();
            if d > 180.0 {
                d = 360.0 - d;
            }
            hue_differences.push(d);
        }
        if cb < NEUTRAL && b[0] > 0.2 && b[0] < 0.95 {
            neutral_chroma.push(ca);
        }
        let (x, y) = (f64::from(luminance(&p).ln()), f64::from(luminance(q).ln()));
        sx += x;
        sy += y;
        sxx += x * x;
        syy += y * y;
        sxy += x * y;
        n += 1.0;
    }
    let percentile = |values: &mut Vec<f32>, fraction: f64| -> f32 {
        if values.is_empty() {
            return f32::NAN;
        }
        values.sort_unstable_by(f32::total_cmp);
        values[((values.len() - 1) as f64 * fraction).round() as usize]
    };
    let covariance = sxy / n - (sx / n) * (sy / n);
    let deviation = ((sxx / n - (sx / n).powi(2)) * (syy / n - (sy / n).powi(2))).sqrt();
    Ok(LookAgreement {
        exposure_ratio: ratio,
        colored_pixels: hue_differences.len(),
        median_hue_difference_deg: percentile(&mut hue_differences, 0.5),
        p90_hue_difference_deg: percentile(&mut hue_differences, 0.9),
        luminance_correlation: if deviation > 0.0 {
            (covariance / deviation) as f32
        } else {
            f32::NAN
        },
        chroma_where_reference_is_neutral: percentile(&mut neutral_chroma, 0.5),
    })
}

/// Result of comparing two images of equal size.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    /// Mean CIEDE2000 over all pixels.
    pub mean_delta_e: f32,
    /// 95th percentile CIEDE2000.
    pub p95_delta_e: f32,
    /// Largest CIEDE2000 of any pixel.
    pub max_delta_e: f32,
    /// Structural similarity of the sRGB-encoded luma, 1.0 for identical images.
    pub ssim: f32,
}

/// Compares two images pixel by pixel. They must have identical dimensions.
pub fn compare(a: &LinearImage, b: &LinearImage) -> Result<Comparison> {
    ensure!(
        a.width == b.width && a.height == b.height,
        "image sizes differ: {}x{} vs {}x{}",
        a.width,
        a.height,
        b.width,
        b.height
    );
    ensure!(!a.pixels.is_empty(), "images are empty");

    let mut diffs: Vec<f32> = a
        .pixels
        .iter()
        .zip(&b.pixels)
        .map(|(&p, &q)| delta_e_2000(linear_srgb_to_lab(p), linear_srgb_to_lab(q)))
        .collect();
    let mean = (diffs.iter().map(|&d| d as f64).sum::<f64>() / diffs.len() as f64) as f32;
    diffs.sort_unstable_by(f32::total_cmp);
    let p95 = diffs[((diffs.len() - 1) as f64 * 0.95).round() as usize];
    let max = diffs[diffs.len() - 1];

    Ok(Comparison {
        mean_delta_e: mean,
        p95_delta_e: p95,
        max_delta_e: max,
        ssim: ssim(a, b)?,
    })
}

/// sRGB-encoded Rec.709 luma in 0..1, the signal SSIM is computed on.
fn encoded_luma(img: &LinearImage) -> Vec<f32> {
    img.pixels
        .iter()
        .map(|p| {
            let y = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
            linear_to_srgb(y.clamp(0.0, 1.0))
        })
        .collect()
}

const SSIM_RADIUS: usize = 5;

/// Normalized 11-tap Gaussian with sigma 1.5, as in Wang et al. (2004).
fn gaussian_kernel() -> [f32; 2 * SSIM_RADIUS + 1] {
    let mut k = [0.0f32; 2 * SSIM_RADIUS + 1];
    let mut sum = 0.0;
    for (i, v) in k.iter_mut().enumerate() {
        let d = i as f32 - SSIM_RADIUS as f32;
        *v = (-d * d / (2.0 * 1.5 * 1.5)).exp();
        sum += *v;
    }
    k.map(|v| v / sum)
}

/// Gaussian-filters `src` over the region where the window fits entirely inside the image.
/// The result has size `(w - 10) x (h - 10)`.
fn blur_valid(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let k = gaussian_kernel();
    let (ow, oh) = (w - 2 * SSIM_RADIUS, h - 2 * SSIM_RADIUS);
    let mut horizontal = vec![0.0f32; ow * h];
    for y in 0..h {
        for x in 0..ow {
            let mut acc = 0.0;
            for (i, kv) in k.iter().enumerate() {
                acc += kv * src[y * w + x + i];
            }
            horizontal[y * ow + x] = acc;
        }
    }
    let mut out = vec![0.0f32; ow * oh];
    for y in 0..oh {
        for x in 0..ow {
            let mut acc = 0.0;
            for (i, kv) in k.iter().enumerate() {
                acc += kv * horizontal[(y + i) * ow + x];
            }
            out[y * ow + x] = acc;
        }
    }
    out
}

/// Mean structural similarity (Wang, Bovik, Sheikh, Simoncelli 2004) of the encoded luma, using
/// an 11x11 Gaussian window (sigma 1.5), K1 = 0.01, K2 = 0.03 and a dynamic range of 1.
pub fn ssim(a: &LinearImage, b: &LinearImage) -> Result<f32> {
    ensure!(
        a.width == b.width && a.height == b.height,
        "image sizes differ"
    );
    let (w, h) = (a.width, a.height);
    ensure!(
        w > 2 * SSIM_RADIUS && h > 2 * SSIM_RADIUS,
        "image {w}x{h} is too small for an 11x11 SSIM window"
    );
    const C1: f32 = 0.01 * 0.01;
    const C2: f32 = 0.03 * 0.03;

    let x = encoded_luma(a);
    let y = encoded_luma(b);
    let product =
        |p: &[f32], q: &[f32]| -> Vec<f32> { p.iter().zip(q).map(|(u, v)| u * v).collect() };

    let mu_x = blur_valid(&x, w, h);
    let mu_y = blur_valid(&y, w, h);
    let xx = blur_valid(&product(&x, &x), w, h);
    let yy = blur_valid(&product(&y, &y), w, h);
    let xy = blur_valid(&product(&x, &y), w, h);

    let mut total = 0.0f64;
    for i in 0..mu_x.len() {
        let (mx, my) = (mu_x[i], mu_y[i]);
        let var_x = xx[i] - mx * mx;
        let var_y = yy[i] - my * my;
        let cov = xy[i] - mx * my;
        let value = ((2.0 * mx * my + C1) * (2.0 * cov + C2))
            / ((mx * mx + my * my + C1) * (var_x + var_y + C2));
        total += value as f64;
    }
    Ok((total / mu_x.len() as f64) as f32)
}

/// Grid size of a [`Fingerprint`].
pub const FINGERPRINT_GRID: usize = 16;
/// Number of lightness histogram bins in a [`Fingerprint`].
pub const FINGERPRINT_BINS: usize = 32;

/// A small numeric summary of a render that can be committed to git in place of the image:
/// mean OKLab color of each cell of a 16x16 grid, plus a 32-bin OKLab lightness histogram.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub width: usize,
    pub height: usize,
    /// `FINGERPRINT_GRID * FINGERPRINT_GRID` cells, row-major, OKLab `[L, a, b]`.
    pub grid: Vec<[f32; 3]>,
    /// Fraction of pixels per lightness bin over L in 0..1; sums to 1.
    pub lightness_histogram: Vec<f32>,
}

/// How far apart two fingerprints are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FingerprintDistance {
    /// Mean Euclidean OKLab distance between corresponding grid cells.
    pub mean_grid: f32,
    /// Largest Euclidean OKLab distance of any grid cell.
    pub max_grid: f32,
    /// Sum of absolute histogram differences, between 0 and 2.
    pub histogram_l1: f32,
}

impl Fingerprint {
    /// Computes the fingerprint of an image at least 16 pixels wide and high.
    pub fn of(img: &LinearImage) -> Result<Self> {
        let n = FINGERPRINT_GRID;
        ensure!(
            img.width >= n && img.height >= n,
            "image is smaller than the {n}x{n} grid"
        );

        let mut sums = vec![[0.0f64; 3]; n * n];
        let mut counts = vec![0u64; n * n];
        let mut histogram = vec![0u64; FINGERPRINT_BINS];
        for y in 0..img.height {
            let cy = y * n / img.height;
            for x in 0..img.width {
                let lab = linear_srgb_to_oklab(img.pixels[y * img.width + x]);
                let cell = cy * n + x * n / img.width;
                for c in 0..3 {
                    sums[cell][c] += lab[c] as f64;
                }
                counts[cell] += 1;
                let bin = (lab[0].clamp(0.0, 1.0) * FINGERPRINT_BINS as f32) as usize;
                histogram[bin.min(FINGERPRINT_BINS - 1)] += 1;
            }
        }
        let grid = sums
            .iter()
            .zip(&counts)
            .map(|(s, &c)| [0, 1, 2].map(|i| (s[i] / c as f64) as f32))
            .collect();
        let total = (img.width * img.height) as f32;
        let lightness_histogram = histogram.iter().map(|&c| c as f32 / total).collect();
        Ok(Self {
            width: img.width,
            height: img.height,
            grid,
            lightness_histogram,
        })
    }

    /// Distance to another fingerprint. Image dimensions are not part of the distance.
    pub fn distance(&self, other: &Self) -> Result<FingerprintDistance> {
        ensure!(
            self.grid.len() == other.grid.len()
                && self.lightness_histogram.len() == other.lightness_histogram.len(),
            "fingerprints have different layouts"
        );
        let cell = |p: &[f32; 3], q: &[f32; 3]| {
            ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
        };
        let distances: Vec<f32> = self
            .grid
            .iter()
            .zip(&other.grid)
            .map(|(p, q)| cell(p, q))
            .collect();
        let mean_grid = distances.iter().sum::<f32>() / distances.len() as f32;
        let max_grid = distances.iter().copied().fold(0.0, f32::max);
        let histogram_l1 = self
            .lightness_histogram
            .iter()
            .zip(&other.lightness_histogram)
            .map(|(p, q)| (p - q).abs())
            .sum();
        Ok(FingerprintDistance {
            mean_grid,
            max_grid,
            histogram_l1,
        })
    }

    /// Serializes to pretty-printed JSON.
    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Parses JSON written by [`Fingerprint::to_json`].
    pub fn from_json(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random value in 0..1 for a pixel.
    fn noise(x: usize, y: usize, seed: u32) -> f32 {
        let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
            ^ (y as u32).wrapping_mul(0x85EB_CA77)
            ^ seed.wrapping_mul(0xC2B2_AE3D);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        (h & 0xFFFF) as f32 / 65535.0
    }

    fn textured(seed: u32) -> LinearImage {
        LinearImage::from_fn(64, 48, |x, y| {
            let base = x as f32 / 64.0;
            let n = noise(x, y, seed) * 0.2;
            [base * 0.8 + n, 0.3 + n, (y as f32 / 48.0) * 0.6 + n]
        })
    }

    #[test]
    fn identical_images_compare_as_equal() {
        let img = textured(1);
        let c = compare(&img, &img).unwrap();
        assert_eq!(c.mean_delta_e, 0.0);
        assert_eq!(c.max_delta_e, 0.0);
        assert!((c.ssim - 1.0).abs() < 1e-6, "{}", c.ssim);
    }

    #[test]
    fn uniform_color_shift_gives_the_expected_delta_e() {
        let p = [0.18, 0.18, 0.18];
        let q = [0.20, 0.18, 0.17];
        let expected = delta_e_2000(linear_srgb_to_lab(p), linear_srgb_to_lab(q));
        assert!(expected > 1.0);
        let c = compare(
            &LinearImage::filled(32, 32, p),
            &LinearImage::filled(32, 32, q),
        )
        .unwrap();
        assert!((c.mean_delta_e - expected).abs() < 1e-4);
        assert!((c.p95_delta_e - expected).abs() < 1e-4);
        assert!((c.max_delta_e - expected).abs() < 1e-4);
    }

    #[test]
    fn percentile_ignores_a_small_outlier_region_but_max_does_not() {
        let a = LinearImage::filled(100, 100, [0.2, 0.2, 0.2]);
        // 1% of the pixels are very different.
        let b = LinearImage::from_fn(100, 100, |x, y| {
            if y == 0 && x < 100 {
                [0.9, 0.1, 0.1]
            } else {
                [0.2, 0.2, 0.2]
            }
        });
        let c = compare(&a, &b).unwrap();
        assert_eq!(c.p95_delta_e, 0.0);
        assert!(c.max_delta_e > 20.0, "{c:?}");
        assert!(c.mean_delta_e > 0.0 && c.mean_delta_e < 1.0);
    }

    #[test]
    fn different_sizes_are_an_error() {
        let a = LinearImage::filled(32, 32, [0.5; 3]);
        let b = LinearImage::filled(32, 31, [0.5; 3]);
        assert!(compare(&a, &b).is_err());
    }

    #[test]
    fn ssim_drops_with_added_noise_and_is_symmetric() {
        let clean = textured(1);
        let slightly = LinearImage::from_fn(64, 48, |x, y| {
            let p = clean.pixels[y * 64 + x];
            let n = (noise(x, y, 99) - 0.5) * 0.05;
            [p[0] + n, p[1] + n, p[2] + n]
        });
        let heavily = LinearImage::from_fn(64, 48, |x, y| {
            let p = clean.pixels[y * 64 + x];
            let n = (noise(x, y, 99) - 0.5) * 0.5;
            [
                (p[0] + n).max(0.0),
                (p[1] + n).max(0.0),
                (p[2] + n).max(0.0),
            ]
        });
        let s1 = ssim(&clean, &slightly).unwrap();
        let s2 = ssim(&clean, &heavily).unwrap();
        assert!(s1 < 1.0 && s2 < s1, "s1 {s1} s2 {s2}");
        assert!((ssim(&slightly, &clean).unwrap() - s1).abs() < 1e-6);
    }

    #[test]
    fn ssim_of_unrelated_noise_is_near_zero() {
        let a = LinearImage::from_fn(64, 64, |x, y| [noise(x, y, 1); 3]);
        let b = LinearImage::from_fn(64, 64, |x, y| [noise(x, y, 2); 3]);
        let s = ssim(&a, &b).unwrap();
        assert!(s.abs() < 0.1, "{s}");
    }

    #[test]
    fn downscale_averages_in_linear_light() {
        // A black and white checkerboard averages to linear 0.5, not to encoded 0.5.
        let board = LinearImage::from_fn(8, 8, |x, y| [((x + y) % 2) as f32; 3]);
        let small = board.downscale(2);
        assert_eq!((small.width, small.height), (4, 4));
        assert!(small.pixels.iter().all(|p| (p[0] - 0.5).abs() < 1e-6));
        assert_eq!(board.downscale(1), board);
    }

    #[test]
    fn fingerprint_round_trips_through_json_and_detects_change() {
        let a = Fingerprint::of(&textured(1)).unwrap();
        assert_eq!(a.grid.len(), 256);
        assert!((a.lightness_histogram.iter().sum::<f32>() - 1.0).abs() < 1e-5);

        let restored = Fingerprint::from_json(&a.to_json().unwrap()).unwrap();
        let d = a.distance(&restored).unwrap();
        assert!(d.max_grid < 1e-6 && d.histogram_l1 < 1e-6);

        let brighter = LinearImage::from_fn(64, 48, |x, y| {
            textured(1).pixels[y * 64 + x].map(|v| v * 1.5)
        });
        let d = a.distance(&Fingerprint::of(&brighter).unwrap()).unwrap();
        assert!(d.mean_grid > 0.02, "{d:?}");
        assert!(d.histogram_l1 > 0.1, "{d:?}");
    }

    #[test]
    fn rec2020_conversion_keeps_neutrals_and_maps_a_known_color() {
        let gray = LinearImage::from_rec2020(&RgbImage::filled(2, 2, [0.18, 0.18, 0.18]));
        for v in gray.pixels[0] {
            assert!((v - 0.18).abs() < 1e-4, "{:?}", gray.pixels[0]);
        }
        // Rec.2020 red lies outside sRGB: more than 1 in red, negative green and blue.
        let red = LinearImage::from_rec2020(&RgbImage::filled(1, 1, [1.0, 0.0, 0.0])).pixels[0];
        assert!((red[0] - 1.6605).abs() < 1e-3, "{red:?}");
        assert!((red[1] + 0.1246).abs() < 1e-3, "{red:?}");
        assert!((red[2] + 0.0182).abs() < 1e-3, "{red:?}");
    }

    #[test]
    fn exposure_ratio_recovers_a_gain_despite_clipped_highlights() {
        let a = textured(5).scaled(0.5);
        // b is a at +1 EV, except that a tenth of the image is blown out very differently.
        let b = LinearImage::from_fn(64, 48, |x, y| {
            if x < 6 {
                [9.0, 9.0, 9.0]
            } else {
                a.pixels[y * 64 + x].map(|v| v * 2.0)
            }
        });
        let ratio = exposure_ratio(&a, &b).unwrap();
        assert!((ratio - 2.0).abs() < 1e-4, "{ratio}");
        // No midtones at all: no information, so no change.
        let black = LinearImage::filled(4, 4, [0.0; 3]);
        let white = LinearImage::filled(4, 4, [1.0; 3]);
        assert_eq!(exposure_ratio(&black, &white).unwrap(), 1.0);
        assert!(exposure_ratio(&black, &a).is_err(), "sizes differ");
    }

    #[test]
    fn float_tiff_round_trip_keeps_out_of_range_values() {
        let image =
            LinearImage::from_fn(5, 3, |x, y| [x as f32 * 0.7 - 0.2, y as f32 * 1.3, -0.05]);
        let dir = std::env::temp_dir().join(format!("pe-metrics-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("round-trip.tif");
        image.save_tiff(&path).unwrap();
        let restored = LinearImage::load_tiff(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(restored, image);
    }

    /// A scene with colored patches and a gray ramp.
    fn patches() -> LinearImage {
        LinearImage::from_fn(60, 40, |x, y| {
            let level = 0.1 + 0.6 * (y as f32 / 40.0);
            match x / 12 {
                0 => [level, level * 0.2, level * 0.2],
                1 => [level * 0.2, level, level * 0.2],
                2 => [level * 0.2, level * 0.3, level],
                3 => [level, level * 0.8, level * 0.1],
                _ => [level, level, level],
            }
        })
    }

    #[test]
    fn look_agreement_is_high_for_a_tone_mapped_copy() {
        // Same scene with a compressive tone curve applied to luminance, hue preserved. The scene
        // is kept dark enough that nothing clips at display white after exposure matching.
        let scene = patches().scaled(0.3);
        let toned = LinearImage::from_fn(60, 40, |x, y| {
            let p = scene.pixels[y * 60 + x];
            let l = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
            let gain = (l * 2.0).powf(0.7) / l;
            p.map(|v| v * gain)
        });
        let m = look_agreement(&scene, &toned).unwrap();
        assert!(m.colored_pixels > 1000);
        assert!(m.median_hue_difference_deg < 1.0, "{m:?}");
        assert!(m.luminance_correlation > 0.99, "{m:?}");
        assert!(m.chroma_where_reference_is_neutral < 0.005, "{m:?}");
    }

    #[test]
    fn look_agreement_detects_swapped_channels_and_a_color_cast() {
        let scene = patches();
        let swapped = LinearImage::from_fn(60, 40, |x, y| {
            let p = scene.pixels[y * 60 + x];
            [p[2], p[1], p[0]]
        });
        let m = look_agreement(&swapped, &scene).unwrap();
        assert!(m.median_hue_difference_deg > 60.0, "{m:?}");

        let cast = LinearImage::from_fn(60, 40, |x, y| {
            let p = scene.pixels[y * 60 + x];
            [p[0] * 1.3, p[1], p[2] * 0.75]
        });
        let m = look_agreement(&cast, &scene).unwrap();
        assert!(m.chroma_where_reference_is_neutral > 0.03, "{m:?}");
    }

    #[test]
    fn resizing_averages_covered_area_and_preserves_the_mean() {
        // Integer factor: identical to block averaging.
        let image = LinearImage::from_fn(8, 6, |x, y| [x as f32, y as f32, (x * y) as f32]);
        assert_eq!(image.resized(4, 3), image.downscale(2));
        // Non-integer factor: 3 pixels to 2. Each target covers 1.5 source pixels.
        let row = LinearImage::from_fn(3, 1, |x, _| [[0.0, 3.0, 9.0][x]; 3]);
        let small = row.resized(2, 1);
        assert!(
            (small.pixels[0][0] - 1.0).abs() < 1e-6,
            "{:?}",
            small.pixels
        );
        assert!(
            (small.pixels[1][0] - 7.0).abs() < 1e-6,
            "{:?}",
            small.pixels
        );
        // The overall mean is unchanged by any resize.
        let shrunk = image.resized(5, 4);
        let mean = |i: &LinearImage| {
            i.pixels.iter().map(|p| f64::from(p[2])).sum::<f64>() / i.pixels.len() as f64
        };
        assert!((mean(&shrunk) - mean(&image)).abs() < 1e-4);
        assert_eq!(image.resized(8, 6), image);
    }

    #[test]
    fn srgb8_bytes_decode_to_linear_light() {
        let image = LinearImage::from_srgb8(2, 1, &[0, 255, 188, 128, 128, 128]).unwrap();
        assert_eq!(image.pixels[0][0], 0.0);
        assert!((image.pixels[0][1] - 1.0).abs() < 1e-6);
        // sRGB 188 is very close to linear 0.5, sRGB 128 to 0.2158.
        assert!(
            (image.pixels[0][2] - 0.5).abs() < 0.005,
            "{:?}",
            image.pixels[0]
        );
        assert!(
            (image.pixels[1][0] - 0.2158).abs() < 1e-3,
            "{:?}",
            image.pixels[1]
        );
        assert!(LinearImage::from_srgb8(2, 2, &[0; 6]).is_err());
    }

    #[test]
    fn scaling_changes_mean_luminance_proportionally() {
        let img = textured(3);
        let base = img.mean_luminance();
        assert!((img.scaled(2.0).mean_luminance() - 2.0 * base).abs() < 1e-6);
    }

    #[test]
    fn fingerprint_grid_cells_follow_image_layout() {
        // Left half red, right half blue: left cells must differ from right cells.
        let img = LinearImage::from_fn(64, 64, |x, _| {
            if x < 32 {
                [0.8, 0.1, 0.1]
            } else {
                [0.1, 0.1, 0.8]
            }
        });
        let f = Fingerprint::of(&img).unwrap();
        let left = f.grid[0];
        let right = f.grid[FINGERPRINT_GRID - 1];
        assert!(left[1] > 0.1, "red has positive a: {left:?}");
        assert!(right[2] < -0.1, "blue has negative b: {right:?}");
        assert_eq!(f.grid[0], f.grid[FINGERPRINT_GRID * (FINGERPRINT_GRID - 1)]);
    }
}
