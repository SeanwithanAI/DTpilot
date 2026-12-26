//! Color harmony on every edit without a look: darktable's auto harmony, measured per photo.

use std::path::Path;

use anyhow::{Context, Result};
use pe_analyze::harmony::{detect, hue_histogram};
use pe_autopilot::HarmonyUse;
use pe_autopilot::harmony::{add_harmony, before_harmony, sets_harmony};
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_metrics::LinearImage;
use pe_output::Output;

/// Work folder, removed after each photo.
const WORK: &str = "harmony";
/// About the size of the darkroom's preview, which darktable's auto button measures.
const EDGE: u32 = 1000;

/// The sidecar with the photo's color harmony added. A sidecar that sets color harmonizer already
/// (a style or a preset of the owner) and a photo without color stay as they are.
pub fn harmonize(
    darktable: &Darktable,
    output: &Output,
    raw: &Path,
    sidecar: String,
) -> Result<(String, Option<HarmonyUse>)> {
    if sets_harmony(&sidecar)? {
        return Ok((sidecar, None));
    }
    // Left over if an earlier run was stopped.
    output.remove_work(WORK)?;
    let tiff = output.work_dir(WORK)?.join("input.tif");
    let xmp = output.write_work(
        format!("{WORK}/input.xmp"),
        before_harmony(&sidecar)?.as_bytes(),
    )?;
    let mut request = RenderRequest::new(raw, &tiff);
    request.xmp = Some(xmp);
    request.max_edge = Some(EDGE);
    request.full_quality = false;
    request.icc_type = Some("LIN_REC2020".into());
    request.extra_conf = vec![
        ("plugins/imageio/format/tiff/bpp".into(), "32".into()),
        ("plugins/imageio/format/tiff/compress".into(), "0".into()),
    ];
    darktable
        .render(&request)
        .with_context(|| format!("measuring the colors of {}", raw.display()))?;
    output.record_work(WORK)?;
    let image = LinearImage::load_linear_rec2020(&tiff)?;
    output.remove_work(WORK)?;
    match detect(&hue_histogram(&image.pixels)) {
        Some(harmony) => {
            let (text, used) = add_harmony(&sidecar, &harmony)?;
            Ok((text, Some(used)))
        }
        None => Ok((sidecar, None)),
    }
}
