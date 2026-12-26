//! `dtpilot classify FOLDER --out DIR --ai PROVIDER`: the AI's scene classification of every RAW,
//! measured against the rule-based classifier (Phase 4's agreement test). Each photo
//! is rendered by darktable as it imports it, and only a small metadata-free preview of that render
//! is sent. Writes `classify.json` inside the output folder; reads FOLDER only.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_ai::{Preview, Provider};
use pe_analyze::{Lighting, Support, analyze, lighting};
use pe_autopilot::scene::{SceneLabel, classify};
use pe_autopilot::{LookPick, LookReference, Scene, pick_look};
use pe_core::image::RgbImage;
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_metrics::LinearImage;
use pe_output::{InputSnapshot, Output, iso_utc};
use serde::{Deserialize, Serialize};

use crate::autopilot::find_raws;
use crate::look::{describe_references, find_references};

/// File name of the results in the output folder.
pub const CLASSIFY_FILE: &str = "classify.json";
/// The agreement on the light Phase 4 asks for.
pub const AGREEMENT_NEEDED: f64 = 0.8;
/// Longest edge of the render the preview is made from.
const RENDER_EDGE: u32 = 1024;
pub const WORK: &str = "classify";

/// One photo's classification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoScene {
    /// The RAW, relative to the folder.
    pub raw: PathBuf,
    /// The rules' light and reason; `None` without exposure data.
    pub rules: Option<(Lighting, String)>,
    pub ai: Option<SceneLabel>,
    /// With `--looks`: the reference `autopilot --looks` would pick, or why none.
    #[serde(default)]
    pub look: Option<LookPick>,
    /// Why the AI was not asked or did not answer.
    pub error: Option<String>,
}

/// A whole run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Classification {
    pub folder: PathBuf,
    pub generated: String,
    pub provider: String,
    /// With `--looks`: the references and their scenes.
    #[serde(default)]
    pub references: Vec<LookReference>,
    pub photos: Vec<PhotoScene>,
}

impl Classification {
    /// (photos with both answers, of those where the AI and the rules name the same light).
    pub fn agreement(&self) -> (usize, usize) {
        let both: Vec<(Lighting, Lighting)> = self
            .photos
            .iter()
            .filter_map(|p| Some((p.rules.as_ref()?.0, p.ai.as_ref()?.lighting)))
            .collect();
        (both.len(), both.iter().filter(|(r, a)| r == a).count())
    }

    /// Whether the AI agrees with the rules on at least [`AGREEMENT_NEEDED`] of the photos.
    pub fn passed(&self) -> bool {
        let (n, same) = self.agreement();
        n > 0 && same as f64 >= AGREEMENT_NEEDED * n as f64
    }
}

/// `looks`: a folder of look references to pick from for each photo (nothing is edited).
pub fn run(
    folder: &Path,
    out: &Path,
    provider: &dyn Provider,
    looks: Option<&Path>,
) -> Result<String> {
    let folder = pe_core::places::resolve(folder)
        .with_context(|| format!("cannot open {}", folder.display()))?;
    let raws = find_raws(&folder)?;
    ensure!(!raws.is_empty(), "no RAW files in {}", folder.display());
    let reference_paths = match looks {
        Some(looks) => find_references(looks)?,
        None => vec![],
    };
    let mut inputs = raws.clone();
    inputs.extend(reference_paths.iter().cloned());
    let snapshot = InputSnapshot::take(&inputs)?;
    let mut protected = vec![folder.clone()];
    protected.extend(looks.map(Path::to_path_buf));
    let output = Output::open(out, &protected)?;
    let darktable = Darktable::from_environment()?.with_scratch_root(output.work_dir("darktable")?);
    let version = darktable.version()?;
    ensure!(
        version == "5.6.2",
        "dtpilot needs darktable 5.6.2, found {version}"
    );

    let references = describe_references(&reference_paths, Some(provider))?;
    let mut photos = Vec::new();
    let mut lines = String::new();
    for (i, raw) in raws.iter().enumerate() {
        let relative = raw.strip_prefix(&folder).unwrap_or(raw).to_path_buf();
        let sha = snapshot
            .sha256(raw)
            .context("input missing from the snapshot")?;
        let analysis = analyze(raw, sha, &darktable, &output)?;
        let mut photo = PhotoScene {
            raw: relative.clone(),
            rules: lighting(&analysis.exif),
            ai: None,
            look: None,
            error: None,
        };
        match &analysis.support {
            Support::Unsupported(why) => photo.error = Some(why.clone()),
            Support::Supported => {
                let preview = render_preview(&darktable, &output, raw, i)?;
                match classify(provider, preview) {
                    Ok(label) => photo.ai = Some(label),
                    Err(error) => photo.error = Some(format!("{error:#}")),
                }
            }
        }
        if looks.is_some() && analysis.support == Support::Supported {
            let scene = Scene::new(&analysis.exif, photo.ai.clone());
            photo.look = Some(pick_look(&scene, &references));
        }
        lines.push_str(&line(&photo));
        lines.push('\n');
        photos.push(photo);
    }
    output.remove_work(WORK)?;
    output.remove_work("import")?;
    output.remove_work("darktable")?;

    let run = Classification {
        folder: folder.clone(),
        generated: iso_utc(std::time::SystemTime::now()),
        provider: provider.name(),
        references,
        photos,
    };
    let written = output.write(
        CLASSIFY_FILE,
        serde_json::to_string_pretty(&run)?.as_bytes(),
    )?;
    snapshot.verify()?;
    let (n, same) = run.agreement();
    Ok(format!(
        "{lines}the AI ({}) and the rules name the same light on {same} of {n} photos ({:.0} %)\n{}\nwrote {}\n",
        run.provider,
        if n == 0 {
            0.0
        } else {
            100.0 * same as f64 / n as f64
        },
        if run.passed() {
            format!("PASSED: at least {:.0} % agree", AGREEMENT_NEEDED * 100.0)
        } else {
            format!(
                "NOT PASSED: fewer than {:.0} % agree",
                AGREEMENT_NEEDED * 100.0
            )
        },
        written.display()
    ))
}

/// darktable's import render of the photo, as a preview (at most 768 pixels, no metadata).
pub fn render_preview(
    darktable: &Darktable,
    output: &Output,
    raw: &Path,
    i: usize,
) -> Result<Preview> {
    let template = darktable.import_sidecar(raw, &output.work_dir("import")?)?;
    let folder = Path::new(WORK);
    let xmp = output.write_work(folder.join(format!("{i}.xmp")), template.as_bytes())?;
    let jpg = output.work_dir(folder)?.join(format!("{i}.jpg"));
    let mut request = RenderRequest::new(raw, &jpg);
    request.xmp = Some(xmp);
    request.max_edge = Some(RENDER_EDGE);
    darktable
        .render(&request)
        .with_context(|| format!("cannot render {}", raw.display()))?;
    output.record_work(folder)?;
    preview_of(LinearImage::load_srgb(&jpg)?)
}

/// The small, metadata-free JPEG of an image that may be sent.
pub fn preview_of(image: LinearImage) -> Result<Preview> {
    let rgb = RgbImage {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
    };
    Preview::of(&rgb, pe_ai::preview::DEFAULT_LONG_EDGE)
}

fn line(p: &PhotoScene) -> String {
    let look = p.look.as_ref().map_or(String::new(), |l| {
        format!(
            "\n      look: {} ({})",
            l.reference
                .as_ref()
                .and_then(|r| r.file_name())
                .map_or("none".into(), |n| n.to_string_lossy()),
            l.reason
        )
    });
    label_line(p) + &look
}

fn label_line(p: &PhotoScene) -> String {
    let rules = p
        .rules
        .as_ref()
        .map_or("no exposure data".to_owned(), |(l, _)| l.label().to_owned());
    match (&p.ai, &p.error) {
        (Some(ai), _) => format!(
            "{}  {}: rules {rules}, AI {} ({:?}, {:?}): {}",
            match &p.rules {
                Some((l, _)) if *l == ai.lighting => "same",
                Some(_) => "DIFF",
                None => "    ",
            },
            p.raw.display(),
            ai.lighting.label(),
            ai.place,
            ai.subject,
            ai.reason
        ),
        (None, Some(e)) => format!("skip  {}: {e}", p.raw.display()),
        (None, None) => format!("skip  {}", p.raw.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pe_autopilot::scene::{Place, Subject};

    fn photo(rules: Option<Lighting>, ai: Option<Lighting>) -> PhotoScene {
        PhotoScene {
            raw: "x.ARW".into(),
            rules: rules.map(|l| (l, String::new())),
            ai: ai.map(|lighting| SceneLabel {
                lighting,
                place: Place::Outdoor,
                subject: Subject::Street,
                reason: "r".into(),
                model: "m".into(),
            }),
            look: None,
            error: None,
        }
    }

    #[test]
    fn agreement_counts_photos_with_both_answers() {
        use Lighting::{Daylight, LowLight};
        let mut run = Classification {
            folder: "/f".into(),
            generated: String::new(),
            provider: "mock".into(),
            references: vec![],
            photos: vec![
                photo(Some(LowLight), Some(LowLight)),
                photo(Some(Daylight), Some(Daylight)),
                photo(Some(Daylight), Some(Daylight)),
                photo(Some(Daylight), Some(Daylight)),
                photo(Some(LowLight), Some(Daylight)),
                photo(None, Some(Daylight)),
                photo(Some(Daylight), None),
            ],
        };
        assert_eq!(run.agreement(), (5, 4));
        assert!(run.passed(), "4 of 5 is 80 %");
        run.photos[1].ai.as_mut().unwrap().lighting = LowLight;
        assert!(!run.passed());
        run.photos.clear();
        assert!(!run.passed());
    }
}
