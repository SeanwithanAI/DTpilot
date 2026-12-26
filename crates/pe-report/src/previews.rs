//! Before/after previews, rendered by darktable-cli through the guarded runner straight into the
//! output folder (reserved and logged by `pe-output`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use pe_autopilot::Previews;
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_output::Output;

/// Folder of the previews inside the output folder.
pub const PREVIEWS_DIR: &str = "previews";
/// Longest edge of a preview, in pixels.
pub const PREVIEW_EDGE: u32 = 1200;
/// Working folder (inside `<out>/.work/`) for the import sidecar the before preview is rendered
/// from; the caller removes it at the end of the run.
pub const PREVIEW_WORK: &str = "preview";
const JPEG_QUALITY: u8 = 88;

/// Where a photo's previews go: `previews/<subfolders>/<file name>-before.jpg` and `-after.jpg`,
/// with the dots of the file name replaced, so `a.ARW` and `a.DNG` do not share previews.
pub fn preview_paths(raw_relative: &Path) -> Previews {
    let stem = raw_relative
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .replace('.', "_");
    let dir = Path::new(PREVIEWS_DIR).join(raw_relative.parent().unwrap_or(Path::new("")));
    Previews {
        before: dir.join(format!("{stem}-before.jpg")),
        after: dir.join(format!("{stem}-after.jpg")),
    }
}

/// Renders a photo's previews: before from darktable's import sidecar (`import_sidecar`, the text
/// `Darktable::import_sidecar` gave), after from dtpilot's sidecar at `sidecar` (a full path in the
/// output folder). `raw` is only read.
pub fn render_previews(
    darktable: &Darktable,
    output: &Output,
    raw: &Path,
    raw_relative: &Path,
    import_sidecar: &str,
    sidecar: &Path,
) -> Result<Previews> {
    let paths = preview_paths(raw_relative);
    let before_xmp = output.write_work(
        Path::new(PREVIEW_WORK).join("import.xmp"),
        import_sidecar.as_bytes(),
    )?;
    render_one(darktable, output, raw, &before_xmp, &paths.before)?;
    render_one(darktable, output, raw, sidecar, &paths.after)?;
    Ok(paths)
}

fn render_one(
    darktable: &Darktable,
    output: &Output,
    raw: &Path,
    xmp: &Path,
    relative: &Path,
) -> Result<()> {
    let target: PathBuf = output.reserve(relative)?;
    let mut request = RenderRequest::new(raw, &target);
    request.xmp = Some(xmp.to_path_buf());
    request.max_edge = Some(PREVIEW_EDGE);
    request.jpeg_quality = JPEG_QUALITY;
    darktable.render(&request).with_context(|| {
        format!(
            "darktable could not render the preview of {}",
            raw.display()
        )
    })?;
    output.record(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_mirror_the_folders_and_keep_extensions_apart() {
        let p = preview_paths(Path::new("trip/peak/Mt.Peak-Top.ARW"));
        assert_eq!(
            p.before,
            Path::new("previews/trip/peak/Mt_Peak-Top_ARW-before.jpg")
        );
        assert_eq!(
            p.after,
            Path::new("previews/trip/peak/Mt_Peak-Top_ARW-after.jpg")
        );
        assert_ne!(
            preview_paths(Path::new("a.ARW")).before,
            preview_paths(Path::new("a.DNG")).before
        );
        assert_eq!(
            preview_paths(Path::new("a.ARW")).before,
            Path::new("previews/a_ARW-before.jpg")
        );
    }
}
