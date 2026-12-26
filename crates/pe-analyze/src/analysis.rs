//! The analysis of one RAW: EXIF and measurements on darktable's scene-linear render, cached by the
//! RAW's checksum in the output folder's work area (`.work/analysis/<sha256>.json`).

use std::path::Path;

use anyhow::{Context, Result};
use pe_core::image::RgbImage;
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_metrics::LinearImage;
use pe_output::Output;
use serde::{Deserialize, Serialize};

use crate::exif::Exif;
use crate::measure::{Measurements, measure};

/// Bump when what is measured changes, so old cache entries are not used.
const CACHE_VERSION: u32 = 2;
/// Long edge of the measurement render.
const MEASURE_EDGE: u32 = 768;

/// Whether dtpilot can edit the photo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Support {
    Supported,
    /// darktable cannot open it (iPhone ProRAW with darktable 5.6.2), with the reason.
    Unsupported(String),
}

/// Everything dtpilot knows about a photo before deciding anything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Analysis {
    pub cache_version: u32,
    pub file_name: String,
    pub sha256: String,
    pub exif: Exif,
    pub support: Support,
    /// `None` when unsupported.
    pub measurements: Option<Measurements>,
}

/// Analyses a RAW: from the cache if this exact file (by checksum) was analysed before, else by
/// reading its EXIF and rendering it once, scene-linear, with darktable-cli.
pub fn analyze(
    raw: &Path,
    sha256: &str,
    darktable: &Darktable,
    output: &Output,
) -> Result<Analysis> {
    let cache = format!("analysis/{sha256}.json");
    let cache_path = output.root().join(pe_output::WORK_DIR).join(&cache);
    if let Ok(text) = std::fs::read_to_string(&cache_path)
        && let Ok(cached) = serde_json::from_str::<Analysis>(&text)
        && cached.cache_version == CACHE_VERSION
        && cached.sha256 == sha256
    {
        return Ok(cached);
    }

    let file_name = raw
        .file_name()
        .context("RAW path has no file name")?
        .to_string_lossy()
        .into_owned();
    let exif = Exif::read(raw)?;
    let support = support_of(raw, &exif);
    let measurements = match support {
        Support::Supported => Some(render_and_measure(raw, sha256, darktable, output)?),
        Support::Unsupported(_) => None,
    };
    let analysis = Analysis {
        cache_version: CACHE_VERSION,
        file_name,
        sha256: sha256.to_owned(),
        exif,
        support,
        measurements,
    };
    output.write_work(&cache, serde_json::to_string_pretty(&analysis)?.as_bytes())?;
    Ok(analysis)
}

/// darktable 5.6.2 cannot read Apple ProRAW ("No RAW chunks found"), so those are not rendered.
fn support_of(raw: &Path, exif: &Exif) -> Support {
    let dng = raw
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dng"));
    if dng && exif.make.as_deref() == Some("Apple") {
        Support::Unsupported(
            "Apple ProRAW: darktable 5.6.2 cannot open it (\"No RAW chunks found\")".to_owned(),
        )
    } else {
        Support::Supported
    }
}

/// darktable's scene-linear render (as-shot white balance, no presets, no tone mapping, linear
/// Rec.2020), measured in linear sRGB.
fn render_and_measure(
    raw: &Path,
    sha256: &str,
    darktable: &Darktable,
    output: &Output,
) -> Result<Measurements> {
    let dir = output.work_dir("measure")?;
    let tiff = dir.join(format!("{sha256}.tif"));
    if tiff.exists() {
        std::fs::remove_file(&tiff)?;
    }
    let mut request = RenderRequest::new(raw, &tiff);
    request.max_edge = Some(MEASURE_EDGE);
    request.icc_type = Some("LIN_REC2020".into());
    request.apply_custom_presets = false;
    request.extra_conf = vec![
        ("plugins/darkroom/workflow".into(), "none".into()),
        ("plugins/imageio/format/tiff/bpp".into(), "32".into()),
        ("plugins/imageio/format/tiff/compress".into(), "0".into()),
    ];
    darktable
        .render(&request)
        .with_context(|| format!("darktable could not render {}", raw.display()))?;
    output.record_work("measure")?;
    let image = LinearImage::load_linear_rec2020(&tiff)?;
    output.remove_work("measure")?;
    Ok(measure(&RgbImage {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
    }))
}
