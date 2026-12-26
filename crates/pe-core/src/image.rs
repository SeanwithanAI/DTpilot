//! A plain three-channel floating point image.

/// A three-channel `f32` image, row-major. What the channels mean (camera RGB, linear Rec.2020,
/// ...) is defined by whoever produces it.
#[derive(Clone, Debug, PartialEq)]
pub struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[f32; 3]>,
}

impl RgbImage {
    /// An image filled with one value.
    pub fn filled(width: usize, height: usize, value: [f32; 3]) -> Self {
        Self {
            width,
            height,
            pixels: vec![value; width * height],
        }
    }

    /// The pixel at `(x, y)`.
    #[inline]
    pub fn get(&self, x: usize, y: usize) -> [f32; 3] {
        self.pixels[y * self.width + x]
    }

    /// A copy of the rectangle starting at `(x, y)` with the given size.
    ///
    /// # Panics
    /// Panics if the rectangle does not lie inside the image.
    pub fn cropped(&self, x: usize, y: usize, width: usize, height: usize) -> Self {
        assert!(
            x + width <= self.width && y + height <= self.height,
            "crop {width}x{height} at ({x}, {y}) exceeds the {}x{} image",
            self.width,
            self.height
        );
        let mut pixels = Vec::with_capacity(width * height);
        for row in y..y + height {
            let start = row * self.width + x;
            pixels.extend_from_slice(&self.pixels[start..start + width]);
        }
        Self {
            width,
            height,
            pixels,
        }
    }
}

/// How a stored frame must be turned to be upright (the eight EXIF orientations).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    /// EXIF 1: already upright.
    Normal,
    /// EXIF 2: mirrored left to right.
    HorizontalFlip,
    /// EXIF 3: upside down.
    Rotate180,
    /// EXIF 4: mirrored top to bottom.
    VerticalFlip,
    /// EXIF 5: mirrored along the top-left to bottom-right diagonal.
    Transpose,
    /// EXIF 6: must be rotated 90 degrees clockwise.
    Rotate90,
    /// EXIF 7: mirrored along the other diagonal.
    Transverse,
    /// EXIF 8: must be rotated 270 degrees clockwise.
    Rotate270,
}

impl Orientation {
    /// True if applying the orientation swaps width and height.
    pub fn swaps_dimensions(self) -> bool {
        matches!(
            self,
            Self::Transpose | Self::Rotate90 | Self::Transverse | Self::Rotate270
        )
    }
}

impl RgbImage {
    /// Returns the image turned upright according to `orientation`.
    pub fn oriented(&self, orientation: Orientation) -> Self {
        if orientation == Orientation::Normal {
            return self.clone();
        }
        let (w, h) = (self.width, self.height);
        let (out_w, out_h) = if orientation.swaps_dimensions() {
            (h, w)
        } else {
            (w, h)
        };
        let mut pixels = Vec::with_capacity(out_w * out_h);
        for y in 0..out_h {
            for x in 0..out_w {
                let (sx, sy) = match orientation {
                    Orientation::Normal => (x, y),
                    Orientation::HorizontalFlip => (w - 1 - x, y),
                    Orientation::Rotate180 => (w - 1 - x, h - 1 - y),
                    Orientation::VerticalFlip => (x, h - 1 - y),
                    Orientation::Transpose => (y, x),
                    Orientation::Rotate90 => (y, h - 1 - x),
                    Orientation::Transverse => (w - 1 - y, h - 1 - x),
                    Orientation::Rotate270 => (w - 1 - y, x),
                };
                pixels.push(self.pixels[sy * w + sx]);
            }
        }
        Self {
            width: out_w,
            height: out_h,
            pixels,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3x2 image whose pixel values name their position: red = x, green = y.
    ///
    /// ```text
    /// a b c
    /// d e f
    /// ```
    fn sample() -> RgbImage {
        let mut image = RgbImage::filled(3, 2, [0.0; 3]);
        for y in 0..2 {
            for x in 0..3 {
                image.pixels[y * 3 + x] = [x as f32, y as f32, 0.0];
            }
        }
        image
    }

    /// The layout as letters, rows separated by '/'.
    fn letters(image: &RgbImage) -> String {
        let mut out = String::new();
        for y in 0..image.height {
            if y > 0 {
                out.push('/');
            }
            for x in 0..image.width {
                let p = image.get(x, y);
                out.push((b'a' + (p[1] as u8) * 3 + p[0] as u8) as char);
            }
        }
        out
    }

    #[test]
    fn cropping_copies_the_requested_rectangle() {
        let mut image = RgbImage::filled(4, 3, [0.0; 3]);
        for (index, pixel) in image.pixels.iter_mut().enumerate() {
            pixel[0] = index as f32;
        }
        let crop = image.cropped(1, 1, 2, 2);
        assert_eq!((crop.width, crop.height), (2, 2));
        let values: Vec<f32> = crop.pixels.iter().map(|p| p[0]).collect();
        assert_eq!(values, [5.0, 6.0, 9.0, 10.0]);
        assert_eq!(image.cropped(0, 0, 4, 3), image);
    }

    #[test]
    #[should_panic(expected = "exceeds")]
    fn cropping_outside_the_image_panics() {
        let _ = RgbImage::filled(4, 3, [0.0; 3]).cropped(2, 0, 3, 1);
    }

    #[test]
    fn each_orientation_moves_pixels_to_the_documented_place() {
        let image = sample();
        assert_eq!(letters(&image), "abc/def");
        let expected = [
            (Orientation::Normal, "abc/def"),
            (Orientation::HorizontalFlip, "cba/fed"),
            (Orientation::Rotate180, "fed/cba"),
            (Orientation::VerticalFlip, "def/abc"),
            (Orientation::Transpose, "ad/be/cf"),
            // Rotated 90 degrees clockwise: the left column becomes the top row, bottom first.
            (Orientation::Rotate90, "da/eb/fc"),
            (Orientation::Transverse, "fc/eb/da"),
            // Rotated 90 degrees counter-clockwise: the right column becomes the top row.
            (Orientation::Rotate270, "cf/be/ad"),
        ];
        for (orientation, layout) in expected {
            assert_eq!(
                letters(&image.oriented(orientation)),
                layout,
                "{orientation:?}"
            );
        }
    }

    #[test]
    fn rotations_compose_back_to_the_original() {
        let image = sample();
        let quarter = image.oriented(Orientation::Rotate90);
        assert_eq!((quarter.width, quarter.height), (2, 3));
        assert_eq!(quarter.oriented(Orientation::Rotate270), image);
        assert_eq!(
            quarter.oriented(Orientation::Rotate90),
            image.oriented(Orientation::Rotate180)
        );
        for flip in [
            Orientation::HorizontalFlip,
            Orientation::VerticalFlip,
            Orientation::Transpose,
            Orientation::Transverse,
        ] {
            assert_eq!(image.oriented(flip).oriented(flip), image, "{flip:?}");
        }
    }
}
