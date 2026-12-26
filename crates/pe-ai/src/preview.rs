//! The only picture data that ever leaves the machine: a small sRGB JPEG with nothing in it but
//! pixels. No EXIF, XMP, GPS, ICC profile, comment or thumbnail, and no file name.

use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use pe_core::color::linear_to_srgb;
use pe_core::image::RgbImage;

/// Longest side a preview may have.
pub const MAX_LONG_EDGE: usize = 1024;
/// Default longest side.
pub const DEFAULT_LONG_EDGE: usize = 768;

/// A downscaled, metadata-free JPEG.
#[derive(Clone, Debug)]
pub struct Preview {
    pub jpeg: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

impl Preview {
    /// Makes a preview of a rendered picture given as linear sRGB values, at most `long_edge`
    /// pixels on its longer side (capped at [`MAX_LONG_EDGE`]). Never enlarges.
    pub fn of(image: &RgbImage, long_edge: usize) -> Result<Self> {
        ensure!(image.width > 0 && image.height > 0, "empty picture");
        let long_edge = long_edge.clamp(64, MAX_LONG_EDGE);
        let scale = (long_edge as f64 / image.width.max(image.height) as f64).min(1.0);
        let width = ((image.width as f64 * scale).round() as usize).max(1);
        let height = ((image.height as f64 * scale).round() as usize).max(1);
        let small = downscale(image, width, height);
        let rgb: Vec<u8> = small
            .pixels
            .iter()
            .flat_map(|p| p.map(|v| (linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8))
            .collect();
        let mut jpeg = Vec::new();
        let encoder = jpeg_encoder::Encoder::new(&mut jpeg, 85);
        // The encoder writes only the mandatory JFIF header; no profile is added.
        encoder
            .encode(
                &rgb,
                width as u16,
                height as u16,
                jpeg_encoder::ColorType::Rgb,
            )
            .context("JPEG encoding failed")?;
        let jpeg = strip_metadata(&jpeg)?;
        Ok(Self {
            jpeg,
            width,
            height,
        })
    }

    /// The JPEG as base64, for JSON requests.
    pub fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.jpeg)
    }
}

/// Area-average downscale in linear light: each output pixel is the mean of the source pixels
/// its footprint covers (partly covered source pixels count by their covered share).
fn downscale(image: &RgbImage, width: usize, height: usize) -> RgbImage {
    let sx = image.width as f64 / width as f64;
    let sy = image.height as f64 / height as f64;
    let mut out = RgbImage::filled(width, height, [0.0; 3]);
    for oy in 0..height {
        let (y0, y1) = (oy as f64 * sy, (oy + 1) as f64 * sy);
        for ox in 0..width {
            let (x0, x1) = (ox as f64 * sx, (ox + 1) as f64 * sx);
            let mut sum = [0.0f64; 3];
            let mut total = 0.0;
            for y in (y0.floor() as usize)..(y1.ceil() as usize).min(image.height) {
                let wy = (y1.min(y as f64 + 1.0) - y0.max(y as f64)).max(0.0);
                for x in (x0.floor() as usize)..(x1.ceil() as usize).min(image.width) {
                    let w = wy * (x1.min(x as f64 + 1.0) - x0.max(x as f64)).max(0.0);
                    let p = image.get(x, y);
                    for c in 0..3 {
                        sum[c] += w * f64::from(p[c]);
                    }
                    total += w;
                }
            }
            out.pixels[oy * width + ox] = sum.map(|v| (v / total) as f32);
        }
    }
    out
}

/// The marker segments of a JPEG up to the image data, as (marker, segment bytes).
pub fn segments(jpeg: &[u8]) -> Result<Vec<(u8, Vec<u8>)>> {
    ensure!(jpeg.starts_with(&[0xFF, 0xD8]), "not a JPEG");
    let mut out = Vec::new();
    let mut i = 2;
    loop {
        ensure!(
            i + 4 <= jpeg.len() && jpeg[i] == 0xFF,
            "broken JPEG marker at {i}"
        );
        let marker = jpeg[i + 1];
        let length = usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
        ensure!(
            length >= 2 && i + 2 + length <= jpeg.len(),
            "broken JPEG segment"
        );
        out.push((marker, jpeg[i + 4..i + 2 + length].to_vec()));
        i += 2 + length;
        if marker == 0xDA {
            return Ok(out);
        }
    }
}

/// Removes every application (APP1 to APP15) and comment segment, keeping the JFIF header,
/// tables, frame and image data. A safeguard: the encoder above writes none of them.
pub fn strip_metadata(jpeg: &[u8]) -> Result<Vec<u8>> {
    ensure!(jpeg.starts_with(&[0xFF, 0xD8]), "not a JPEG");
    let mut out = vec![0xFF, 0xD8];
    let mut i = 2;
    loop {
        ensure!(
            i + 4 <= jpeg.len() && jpeg[i] == 0xFF,
            "broken JPEG marker at {i}"
        );
        let marker = jpeg[i + 1];
        let length = usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
        ensure!(
            length >= 2 && i + 2 + length <= jpeg.len(),
            "broken JPEG segment"
        );
        let metadata = (0xE1..=0xEF).contains(&marker) || marker == 0xFE;
        if !metadata {
            out.extend_from_slice(&jpeg[i..i + 2 + length]);
        }
        i += 2 + length;
        if marker == 0xDA {
            out.extend_from_slice(&jpeg[i..]);
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: usize, height: usize) -> RgbImage {
        let mut image = RgbImage::filled(width, height, [0.2, 0.1, 0.05]);
        for (i, p) in image.pixels.iter_mut().enumerate() {
            let x = (i % width) as f32 / width as f32;
            *p = [x, 0.3, 1.0 - x];
        }
        image
    }

    #[test]
    fn downscale_keeps_the_mean_and_never_enlarges() {
        let image = picture(301, 199);
        let preview = Preview::of(&image, 100).unwrap();
        assert_eq!((preview.width, preview.height), (100, 66));
        let small = downscale(&image, 100, 66);
        let mean = |i: &RgbImage| {
            i.pixels.iter().map(|p| f64::from(p[0])).sum::<f64>() / i.pixels.len() as f64
        };
        assert!((mean(&small) - mean(&image)).abs() < 1e-3);
        let tiny = Preview::of(&picture(40, 30), 768).unwrap();
        assert_eq!((tiny.width, tiny.height), (40, 30));
    }

    #[test]
    fn strip_removes_exif_icc_and_comments_and_keeps_the_picture() {
        let preview = Preview::of(&picture(300, 200), 300).unwrap();
        // Splice an EXIF, an ICC and a comment segment in after the JFIF header.
        let jfif_end = 2 + 2 + usize::from(u16::from_be_bytes([preview.jpeg[4], preview.jpeg[5]]));
        let mut dirty = preview.jpeg[..jfif_end].to_vec();
        for (marker, body) in [
            (0xE1u8, b"Exif\0\0GPS 35.36N 138.73E".to_vec()),
            (0xE2, b"ICC_PROFILE\0sRGB".to_vec()),
            (0xFE, b"shot by somebody".to_vec()),
        ] {
            dirty.extend([0xFF, marker]);
            dirty.extend(((body.len() + 2) as u16).to_be_bytes());
            dirty.extend(body);
        }
        dirty.extend_from_slice(&preview.jpeg[jfif_end..]);
        let clean = strip_metadata(&dirty).unwrap();
        assert_eq!(clean, preview.jpeg);
    }
}
