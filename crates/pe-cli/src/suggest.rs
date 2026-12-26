//! `dtpilot suggest RAW --out DIR`: several versions of one photo to choose from: the owner's usual
//! edit, that edit with each style they use, and that edit matched to their look references. The
//! panel's "suggest versions" shows them in a window. With a feeling: the usual edit and three
//! strengths of that feeling ([`crate::feeling`]) instead.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use pe_ai::Provider;
use pe_analyze::analyze;
use pe_autopilot::feeling::{Change, Strength, check_feeling};
use pe_autopilot::sidecar::{append_look, plan_sidecar};
use pe_autopilot::{LookReference, Scene, StyleLibrary, decide};
use pe_darktable::Sidecar;
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_metrics::LinearImage;
use pe_mimic::look::LookBase;
use pe_output::{InputSnapshot, Output};
use pe_taste::Taste;
use serde::{Deserialize, Serialize};

use crate::autopilot::{FROZEN_CONFIG, is_raw};
use crate::feeling::{self, Measured};
use crate::harmony::harmonize;
use crate::look::{CLOSEST_RENDERS, Look, describe_references, find_references, match_look};

/// Longest edge of a version's picture.
const EDGE: u32 = 1600;
/// How many styles and look references are tried.
const MOST_STYLES: usize = 6;
const MOST_LOOKS: usize = 3;

pub struct Options<'a> {
    pub raw: &'a Path,
    pub out: &'a Path,
    pub taste: Option<&'a Path>,
    pub styles: &'a [PathBuf],
    /// The folder of look references.
    pub looks: Option<&'a Path>,
    pub beside_darktable: bool,
    /// Renders each look's search may spend.
    pub look_renders: Option<usize>,
    /// Versions for this feeling, by this AI, instead of styles and looks.
    pub feeling: Option<(&'a str, &'a dyn Provider)>,
}

/// Work folder and longest edge of the renders that a feeling's settings are judged by.
const FEELING_WORK: &str = "feeling";
const FEELING_EDGE: u32 = 768;

/// One version, also written as `N.json` next to its sidecar, so that `relearn` knows it. The window can stop
/// dtpilot after any version. The paths are absolute.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Version {
    pub name: String,
    pub picture: PathBuf,
    pub sidecar: PathBuf,
    /// The RAW's checksum.
    pub sha256: String,
    /// Whether it was matched to a look reference or made for a feeling: neither is the usual edit.
    pub look: bool,
    /// Why the AI made it this way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The versions in one output folder of `suggest`.
pub fn versions_in(folder: &Path) -> Vec<Version> {
    (1..=1 + MOST_STYLES + MOST_LOOKS)
        .map_while(|n| std::fs::read(folder.join(format!("{n}.json"))).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .collect()
}

/// Writes the versions one by one and prints a line for each as soon as it is ready:
/// `next: NAME` before the work, then `version: {json}` or `left out: NAME: why`.
pub fn run(options: &Options) -> Result<()> {
    let feeling = match options.feeling {
        Some((text, ai)) => Some((check_feeling(text)?, ai)),
        None => None,
    };
    let raw = pe_core::places::resolve(options.raw)
        .with_context(|| format!("cannot open {}", options.raw.display()))?;
    ensure!(is_raw(&raw), "{} is not a RAW file", raw.display());
    let folder = raw.parent().context("the RAW has no folder")?.to_path_buf();
    let taste: Option<Taste> = match options.taste {
        Some(path) => Some(
            serde_json::from_slice(
                &std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?,
            )
            .with_context(|| format!("{} is not a dtpilot taste file", path.display()))?,
        ),
        None => None,
    };
    let library = StyleLibrary::load(options.styles)?;
    let references = match options.looks {
        // An empty looks folder only means no looks.
        Some(looks) => match find_references(looks) {
            Ok(paths) => describe_references(&paths, None)?,
            Err(error) => {
                say(&format!("left out: looks: {error:#}"));
                vec![]
            }
        },
        None => vec![],
    };
    let mut inputs = vec![raw.clone()];
    inputs.extend(references.iter().map(|r| r.path.clone()));
    let snapshot = InputSnapshot::take(&inputs)?;
    let mut protected = vec![folder];
    protected.extend(options.styles.iter().cloned());
    protected.extend(options.looks.map(Path::to_path_buf));
    let output = Output::open(options.out, &protected)?;
    let mut darktable =
        Darktable::from_environment()?.with_scratch_root(output.work_dir("darktable")?);
    let mut open_config = None;
    if options.beside_darktable {
        output.remove_work(FROZEN_CONFIG)?;
        let (beside, open) = darktable.beside_open_darktable(&output.work_dir(FROZEN_CONFIG)?)?;
        output.record_work(FROZEN_CONFIG)?;
        darktable = beside;
        open_config = Some(open);
    }
    let version = darktable.version()?;
    ensure!(
        version == "5.6.2",
        "dtpilot needs darktable 5.6.2, found {version}"
    );

    say("next: your usual edit");
    let sha = snapshot
        .sha256(&raw)
        .context("input missing from the snapshot")?;
    let analysis = analyze(&raw, sha, &darktable, &output)?;
    let decision = decide(&analysis, taste.as_ref(), &library);
    ensure!(
        decision.exposure.is_some(),
        "this photo cannot be edited: {}",
        decision.flags.join("; ")
    );
    let template = darktable.import_sidecar(&raw, &output.work_dir("import")?)?;
    output.remove_work("import")?;
    let mut n = 0;
    let mut add = |name: String, text: &str, look: bool, reason: Option<String>| -> Result<()> {
        n += 1;
        let sidecar = output.write(format!("{n}.xmp"), text.as_bytes())?;
        let relative = format!("{n}.jpg");
        let picture = output.reserve(&relative)?;
        let mut request = RenderRequest::new(&raw, &picture);
        request.xmp = Some(sidecar.clone());
        request.max_edge = Some(EDGE);
        request.jpeg_quality = 90;
        darktable
            .render(&request)
            .with_context(|| format!("picture of {name}"))?;
        output.record(&relative)?;
        let version = Version {
            name,
            picture,
            sidecar,
            sha256: sha.to_owned(),
            look,
            reason,
        };
        output.write(format!("{n}.json"), &serde_json::to_vec_pretty(&version)?)?;
        say(&format!("version: {}", serde_json::to_string(&version)?));
        Ok(())
    };

    let mut own = decision.clone();
    let (usual, _) = plan_sidecar(&template, &mut own, &library, taste.as_ref())?;
    let name = match &own.style.chosen {
        Some(style) => format!("your usual edit (with {style})"),
        None => "your usual edit".into(),
    };
    // The looks start from the edit without the harmony: they aim at their reference's colors.
    let (harmonized, _) = harmonize(&darktable, &output, &raw, usual.clone())?;
    add(name, &harmonized, false, None)?;

    let mut no_version = None;
    if let Some((feeling, ai)) = &feeling {
        let base = LookBase::of(&Sidecar::parse(&harmonized)?.modules())?;
        // Left over if an earlier run was stopped.
        output.remove_work(FEELING_WORK)?;
        let mut count = 0;
        let mut render = |text: &str| -> Result<LinearImage> {
            count += 1;
            let xmp = output.write_work(format!("{FEELING_WORK}/{count}.xmp"), text.as_bytes())?;
            let jpg = output.work_dir(FEELING_WORK)?.join(format!("{count}.jpg"));
            let mut request = RenderRequest::new(&raw, &jpg);
            request.xmp = Some(xmp);
            request.max_edge = Some(FEELING_EDGE);
            darktable
                .render(&request)
                .with_context(|| format!("trial {count} of the feeling"))?;
            LinearImage::load_srgb(&jpg)
        };
        let usual = Measured::of(render(&harmonized)?);
        let reach = usual.reach();
        let text_for =
            |change: &Change| append_look(&harmonized, &feeling::entries(&base, change, reach)?);
        let made = feeling::versions(
            *ai,
            feeling,
            &usual,
            &|change| text_for(change).map(|_| ()),
            &mut |change| render(&text_for(change)?),
            &|step| say(&format!("next: {step}")),
        )?;
        output.record_work(FEELING_WORK)?;
        output.remove_work(FEELING_WORK)?;
        let mut why_not = Vec::new();
        for (strength, version) in made {
            match version {
                Ok(change) => add(
                    strength.name().to_owned(),
                    &text_for(&change)?,
                    true,
                    Some(change.reason),
                )?,
                Err(why) => {
                    say(&format!("left out: {}: {why}", strength.name()));
                    why_not.push(why);
                }
            }
        }
        if why_not.len() == Strength::ALL.len() {
            why_not.dedup();
            no_version = Some(why_not.join("; "));
        }
    }
    let (styles, references) = match feeling {
        Some(_) => (vec![], vec![]),
        None => (styles_used(taste.as_ref(), &library), references),
    };
    for style in styles {
        if own.style.chosen.as_ref() == Some(&style) {
            continue;
        }
        say(&format!("next: {style}"));
        let mut with = decision.clone();
        with.style.chosen = Some(style.clone());
        let (text, _) = plan_sidecar(&template, &mut with, &library, taste.as_ref())?;
        if with.style.chosen.is_none() {
            let why = with.flags.last().cloned().unwrap_or_default();
            say(&format!("left out: {style}: {why}"));
            continue;
        }
        let (text, _) = harmonize(&darktable, &output, &raw, text)?;
        add(format!("style: {style}"), &text, false, None)?;
    }

    for reference in nearest_light(&Scene::new(&analysis.exif, None), references) {
        let name = reference
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        say(&format!("next: the look of {name} (a few minutes)"));
        let renders = options.look_renders.unwrap_or(CLOSEST_RENDERS);
        let look = match Look::load(&reference.path, 1.0, renders, true) {
            Ok(look) => look,
            Err(error) => {
                say(&format!("left out: {name}: {error:#}"));
                continue;
            }
        };
        // A failed render stops everything: it can be the check that nothing of the owner's changed.
        let (text, _) = match_look(&darktable, &output, &raw, &usual, &look)?;
        add(format!("look: {name}"), &text, true, None)?;
    }

    output.remove_work("darktable")?;
    match open_config {
        Some(open) => {
            output.remove_work(FROZEN_CONFIG)?;
            open.verify()?;
            snapshot.verify_beside_darktable()?;
        }
        None => snapshot.verify()?,
    }
    if let Some(why) = no_version {
        bail!("no version for this feeling: {why}");
    }
    say(&format!("done: {n} versions"));
    Ok(())
}

/// A line for the window, at once even into a pipe. A window that was closed is no error here.
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", line.replace('\n', " "))
        .and_then(|()| out.flush())
        .ok();
}

/// The styles the owner's own edits use and the library has, most used first.
fn styles_used(taste: Option<&Taste>, library: &StyleLibrary) -> Vec<String> {
    let mut used: Vec<(usize, String)> = taste
        .iter()
        .flat_map(|t| &t.styles)
        .filter_map(|s| Some((s.photos.len(), s.style.clone()?)))
        .filter(|(_, name)| library.find(name).is_some())
        .collect();
    used.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    used.truncate(MOST_STYLES);
    used.into_iter().map(|(_, name)| name).collect()
}

/// The references taken in the light nearest to the photo's; those without exposure data last.
fn nearest_light(scene: &Scene, mut references: Vec<LookReference>) -> Vec<LookReference> {
    let away = |r: &LookReference| match (&scene.light, &r.scene.light) {
        (Some((_, a)), Some((_, b))) => (a - b).abs(),
        _ => f64::INFINITY,
    };
    references.sort_by(|a, b| away(a).total_cmp(&away(b)));
    references.truncate(MOST_LOOKS);
    references
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_looks_nearest_in_light_come_first_and_unknown_ones_last() {
        let scene = |ev: Option<f64>| Scene {
            light: ev.map(|e| (pe_analyze::Lighting::LowLight, e)),
            label: None,
        };
        let references = [Some(12.0), None, Some(4.0), Some(6.5), Some(5.0)]
            .iter()
            .enumerate()
            .map(|(i, ev)| LookReference {
                path: format!("{i}.jpg").into(),
                scene: scene(*ev),
            })
            .collect::<Vec<_>>();
        let names = |s: &Scene| -> Vec<String> {
            nearest_light(s, references.clone())
                .iter()
                .map(|r| r.path.display().to_string())
                .collect()
        };
        assert_eq!(names(&scene(Some(4.2))), ["2.jpg", "4.jpg", "3.jpg"]);
        // Without exposure data: the first ones.
        assert_eq!(names(&scene(None)), ["0.jpg", "1.jpg", "2.jpg"]);
    }

    #[test]
    fn without_a_taste_no_style_is_suggested() {
        assert!(styles_used(None, &StyleLibrary::default()).is_empty());
    }
}
