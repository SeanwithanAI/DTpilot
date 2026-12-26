//! EXIF data of a RAW file, read in Rust, so that dtpilot needs no other program for it on Windows and
//! macOS. RAW files that are not TIFF inside (such as Fujifilm's RAF) are read
//! with exiv2, in print mode only. Neither writes to the file.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use exif::{Context as Ifd, In, Tag, Value};
use pe_core::places;
use serde::{Deserialize, Serialize};

/// The EXIF fields dtpilot uses. Missing fields are `None`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Exif {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub iso: Option<f64>,
    /// Seconds.
    pub exposure_time: Option<f64>,
    pub f_number: Option<f64>,
    /// Millimetres.
    pub focal_length: Option<f64>,
    /// Exposure compensation set on the camera, in EV.
    pub exposure_bias: Option<f64>,
    /// `YYYY:MM:DD HH:MM:SS` as the camera wrote it.
    pub date_time: Option<String>,
}

const KEYS: [&str; 10] = [
    "Exif.Image.Make",
    "Exif.Image.Model",
    "Exif.Photo.LensModel",
    "Exif.Photo.ISOSpeedRatings",
    "Exif.Photo.ExposureTime",
    "Exif.Photo.FNumber",
    "Exif.Photo.FocalLength",
    "Exif.Photo.ExposureBiasValue",
    "Exif.Photo.DateTimeOriginal",
    "Exif.Image.DateTimeOriginal",
];

impl Exif {
    /// Reads the EXIF data of a RAW file.
    pub fn read(path: &Path) -> Result<Self> {
        ensure!(path.is_file(), "not a file: {}", path.display());
        let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        let read = exif::Reader::new()
            .continue_on_error(true)
            .read_from_container(&mut BufReader::new(file))
            .or_else(|e| e.distill_partial_result(|_| ()));
        match read {
            Ok(data) => Ok(Self::of(&data)),
            Err(_) => Self::read_with_exiv2(path),
        }
    }

    fn of(data: &exif::Exif) -> Self {
        let value = |tag| data.get_field(tag, In::PRIMARY).map(|f| &f.value);
        let text = |tag| match value(tag)? {
            Value::Ascii(parts) => {
                let text = String::from_utf8_lossy(parts.first()?).trim().to_owned();
                (!text.is_empty()).then_some(text)
            }
            _ => None,
        };
        let number = |tag| {
            let number = match value(tag)? {
                Value::Rational(v) => v.first()?.to_f64(),
                Value::SRational(v) => v.first()?.to_f64(),
                other => f64::from(other.get_uint(0)?),
            };
            number.is_finite().then_some(number)
        };
        Exif {
            make: text(Tag::Make),
            model: text(Tag::Model),
            lens: text(Tag::LensModel),
            iso: number(Tag::PhotographicSensitivity),
            exposure_time: number(Tag::ExposureTime),
            f_number: number(Tag::FNumber),
            focal_length: number(Tag::FocalLength),
            exposure_bias: number(Tag::ExposureBiasValue),
            date_time: text(Tag::DateTimeOriginal)
                .or_else(|| text(Tag(Ifd::Tiff, Tag::DateTimeOriginal.number()))),
        }
    }

    /// Reads the EXIF data with `exiv2 pr` (print).
    pub fn read_with_exiv2(path: &Path) -> Result<Self> {
        let path =
            places::resolve(path).with_context(|| format!("cannot resolve {}", path.display()))?;
        let mut command = Command::new("exiv2");
        command.args(["-q", "-Pkv"]);
        for key in KEYS {
            command.args(["-K", key]);
        }
        command.arg("pr").arg(&path);
        let output = command.output().with_context(|| {
            format!(
                "reading the camera data of {} needs the program exiv2",
                path.display()
            )
        })?;
        // exiv2 exits with 253 when some keys are missing; any output it gave is still valid.
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(Self::parse(&text))
    }

    /// Parses `exiv2 -Pkv` output: one `key value` line per field.
    pub fn parse(text: &str) -> Self {
        let mut exif = Exif::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            match key {
                "Exif.Image.Make" => exif.make = Some(value.to_owned()),
                "Exif.Image.Model" => exif.model = Some(value.to_owned()),
                "Exif.Photo.LensModel" => exif.lens = Some(value.to_owned()),
                "Exif.Photo.ISOSpeedRatings" => exif.iso = number(value),
                "Exif.Photo.ExposureTime" => exif.exposure_time = number(value),
                "Exif.Photo.FNumber" => exif.f_number = number(value),
                "Exif.Photo.FocalLength" => exif.focal_length = number(value),
                "Exif.Photo.ExposureBiasValue" => exif.exposure_bias = number(value),
                "Exif.Photo.DateTimeOriginal" | "Exif.Image.DateTimeOriginal" => {
                    exif.date_time.get_or_insert_with(|| value.to_owned());
                }
                _ => {}
            }
        }
        exif
    }

    /// The camera as "Make Model", e.g. "SONY ILCE-6000".
    pub fn camera(&self) -> String {
        match (&self.make, &self.model) {
            (Some(make), Some(model)) if model.starts_with(make.as_str()) => model.clone(),
            (Some(make), Some(model)) => format!("{make} {model}"),
            (None, Some(model)) => model.clone(),
            (Some(make), None) => make.clone(),
            (None, None) => "unknown camera".to_owned(),
        }
    }

    /// Exposure value at ISO 100 of the scene as shot: log2(N²/t) − log2(ISO/100). About 15 for
    /// bright sun, 12 overcast, 8 bright interiors, 5 night streets, 0 or less for dark scenes.
    pub fn ev100(&self) -> Option<f64> {
        let (n, t, iso) = (self.f_number?, self.exposure_time?, self.iso?);
        (n > 0.0 && t > 0.0 && iso > 0.0).then(|| (n * n / t).log2() - (iso / 100.0).log2())
    }
}

/// A number as exiv2 prints raw values: `100`, `1/800`, `-3/10`, or the first of several.
fn number(text: &str) -> Option<f64> {
    let first = text.split_whitespace().next()?;
    match first.split_once('/') {
        Some((n, d)) => {
            let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
            (d != 0.0).then(|| n / d)
        }
        None => first.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exiv2_output_is_parsed() {
        let exif = Exif::parse(
            "Exif.Image.Make                               SONY\n\
             Exif.Image.Model                              ILCE-6000\n\
             Exif.Photo.ExposureTime                       1/800\n\
             Exif.Photo.FNumber                            80/10\n\
             Exif.Photo.ISOSpeedRatings                    100\n\
             Exif.Photo.ExposureBiasValue                  -3/10\n\
             Exif.Photo.LensModel                          30mm F1.4 DC DN | Contemporary 016\n",
        );
        assert_eq!(exif.camera(), "SONY ILCE-6000");
        assert_eq!(exif.f_number, Some(8.0));
        assert_eq!(exif.exposure_bias, Some(-0.3));
        assert_eq!(
            exif.lens.as_deref(),
            Some("30mm F1.4 DC DN | Contemporary 016")
        );
        assert!((exif.ev100().unwrap() - (64.0f64 * 800.0).log2()).abs() < 1e-9);
        assert_eq!(number("0/0"), None);
    }
}
