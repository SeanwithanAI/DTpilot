//! `dtpilot autopilot FOLDER --out DIR`: a sidecar with the easy edits for every RAW in a folder,
//! written only inside the output folder, mirroring the folder's layout, with before/after
//! previews and the HTML report.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_ai::Provider;
use pe_analyze::analyze;
use pe_autopilot::review::review;
use pe_autopilot::scene::classify as classify_scene;
use pe_autopilot::sidecar::plan_sidecar;
use pe_autopilot::{Outcome, Run, Scene, StyleLibrary, decide, pick_look};
use pe_darktable::runner::Darktable;
use pe_metrics::LinearImage;
use pe_output::{InputSnapshot, Output, iso_utc};
use pe_report::previews::PREVIEW_WORK;
use pe_report::{REPORT_FILE, ReportInput, render_html, render_previews};
use pe_taste::Taste;

use crate::classify::{self, preview_of, render_preview};
use crate::harmony::harmonize;
use crate::look::{Look, Looks, describe_references, find_references, match_look};

/// File name of the decisions (the report's data) in the output folder.
pub const DECISIONS_FILE: &str = "decisions.json";

/// Work folder of the config copy used while darktable is open.
pub const FROZEN_CONFIG: &str = "darktable-config";

/// RAW extensions darktable reads that dtpilot looks for.
const RAW_EXTENSIONS: [&str; 12] = [
    "arw", "cr2", "cr3", "dng", "nef", "nrw", "orf", "pef", "raf", "rw2", "srw", "3fr",
];

/// RAW files under `folder`, recursively, without following symbolic links, sorted.
pub fn find_raws(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut raws = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in
            std::fs::read_dir(&dir).with_context(|| format!("cannot list {}", dir.display()))?
        {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() && is_raw(&path) {
                raws.push(path);
            }
        }
    }
    raws.sort();
    Ok(raws)
}

/// Which photos to edit, and how the run was started.
#[derive(Default)]
pub struct Scope<'a> {
    /// Only these files of the folder (`--only`); every RAW in it and below if empty.
    pub only: &'a [PathBuf],
    /// The owner has darktable open (`--beside-darktable`).
    pub beside_darktable: bool,
}

/// The RAWs of `folder` named in `only`: file names or paths inside the folder.
fn only_raws(folder: &Path, only: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut raws = Vec::new();
    for name in only {
        let path = folder.join(name);
        let raw = pe_core::places::resolve(&path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        ensure!(
            raw.starts_with(folder) && is_raw(&raw),
            "{} is not a RAW file inside {}",
            name.display(),
            folder.display()
        );
        raws.push(raw);
    }
    raws.sort();
    raws.dedup();
    Ok(raws)
}

pub fn is_raw(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        RAW_EXTENSIONS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str())
    })
}

/// `looks`: the look reference or references, with the strength and the renders a photo may spend
/// (`--look`, `--looks`). `reviewer`: the AI that comments on each result in the report (`--review`).
pub fn run(
    folder: &Path,
    out: &Path,
    taste: Option<&Path>,
    styles: &[PathBuf],
    looks: Option<(Looks, f64, usize, bool)>,
    reviewer: Option<&dyn Provider>,
    scope: &Scope,
) -> Result<String> {
    let folder = pe_core::places::resolve(folder)
        .with_context(|| format!("cannot open {}", folder.display()))?;
    let raws = if scope.only.is_empty() {
        find_raws(&folder)?
    } else {
        only_raws(&folder, scope.only)?
    };
    ensure!(!raws.is_empty(), "no RAW files in {}", folder.display());
    let taste: Option<Taste> = match taste {
        Some(path) => Some(
            serde_json::from_slice(
                &std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?,
            )
            .with_context(|| format!("{} is not a dtpilot taste file", path.display()))?,
        ),
        None => None,
    };
    let library = StyleLibrary::load(styles)?;
    let reference_paths = match &looks {
        Some((Looks::One(reference), ..)) => vec![
            pe_core::places::resolve(reference)
                .with_context(|| format!("cannot open {}", reference.display()))?,
        ],
        Some((Looks::PerScene { folder, .. }, ..)) => find_references(folder)?,
        None => vec![],
    };
    let loaded: Vec<Look> = match &looks {
        Some((_, strength, renders, closest)) => reference_paths
            .iter()
            .map(|r| Look::load(r, *strength, *renders, *closest))
            .collect::<Result<_>>()?,
        None => vec![],
    };
    let mut inputs = raws.clone();
    inputs.extend(reference_paths.iter().cloned());
    let snapshot = InputSnapshot::take(&inputs)?;
    let mut protected = vec![folder.clone()];
    protected.extend(styles.iter().cloned());
    protected.extend(
        reference_paths
            .iter()
            .filter_map(|r| r.parent().map(Path::to_path_buf)),
    );
    let output = Output::open(out, &protected)?;
    let mut darktable =
        Darktable::from_environment()?.with_scratch_root(output.work_dir("darktable")?);
    let mut open_config = None;
    if scope.beside_darktable {
        // Left over if an earlier run was stopped.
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

    // With `--looks`: the references' scenes, and the AI if one was given.
    let per_scene = match &looks {
        Some((Looks::PerScene { ai, .. }, ..)) => {
            Some((describe_references(&reference_paths, *ai)?, *ai))
        }
        _ => None,
    };

    let mut report = String::new();
    if taste.is_none() {
        report.push_str(
            "no --taste given: darktable's default exposure with generic guards, no styles\n",
        );
    }
    let mut outcomes = Vec::new();
    for (i, raw) in raws.iter().enumerate() {
        let relative = raw.strip_prefix(&folder).unwrap_or(raw).to_path_buf();
        let sha = snapshot
            .sha256(raw)
            .context("input missing from the snapshot")?;
        let analysis = analyze(raw, sha, &darktable, &output)?;
        let mut decision = decide(&analysis, taste.as_ref(), &library);
        if raw
            .with_file_name(format!(
                "{}.xmp",
                raw.file_name().unwrap_or_default().to_string_lossy()
            ))
            .exists()
        {
            decision.flags.push(
                "already has a sidecar next to it: copying dtpilot's over it would replace that edit".into(),
            );
        }
        let mut outcome = Outcome {
            raw: relative.clone(),
            sha256: sha.to_owned(),
            sidecar: None,
            decision,
            style_modules: vec![],
            style_skipped_modules: vec![],
            agx: None,
            modules: vec![],
            white_balance_k: None,
            harmony: None,
            look: None,
            look_pick: None,
            review: None,
            previews: None,
        };
        if outcome.decision.exposure.is_some() {
            let template = darktable.import_sidecar(raw, &output.work_dir("import")?)?;
            let (mut text, used) =
                plan_sidecar(&template, &mut outcome.decision, &library, taste.as_ref())?;
            let look = match &per_scene {
                Some((references, ai)) => {
                    let mut unanswered = None;
                    let label = match ai {
                        Some(ai) => {
                            let preview = render_preview(&darktable, &output, raw, i)?;
                            classify_scene(*ai, preview)
                                .map_err(|e| unanswered = Some(format!("{e:#}")))
                                .ok()
                        }
                        None => None,
                    };
                    let mut pick = pick_look(&Scene::new(&analysis.exif, label), references);
                    if let Some(why) = unanswered {
                        pick.reason = format!("{} (the AI did not answer: {why})", pick.reason);
                    }
                    let look = loaded
                        .iter()
                        .find(|l| Some(&l.reference) == pick.reference.as_ref());
                    outcome.look_pick = Some(pick);
                    look
                }
                None => loaded.first(),
            };
            if let Some(look) = look {
                let (matched, result) = match_look(&darktable, &output, raw, &text, look)?;
                text = matched;
                outcome.look = Some(result);
            } else {
                (text, outcome.harmony) = harmonize(&darktable, &output, raw, text)?;
            }
            let target = PathBuf::from(format!("{}.xmp", relative.display()));
            let written = output.write(&target, text.as_bytes())?;
            // The import sidecar built above is also what the before preview shows.
            outcome.previews = Some(render_previews(
                &darktable, &output, raw, &relative, &template, &written,
            )?);
            if let (Some(ai), Some(p)) = (reviewer, &outcome.previews) {
                let small =
                    |path: &Path| preview_of(LinearImage::load_srgb(&output.root().join(path))?);
                outcome.review = Some(review(ai, small(&p.before)?, small(&p.after)?));
            }
            outcome.sidecar = Some(target);
            outcome.style_modules = used.applied;
            outcome.style_skipped_modules = used.skipped;
            outcome.agx = used.agx;
            outcome.modules = used.modules;
            outcome.white_balance_k = used.white_balance_k;
        }
        writeln!(report, "{}", line(&outcome))?;
        outcomes.push(outcome);
    }
    output.remove_work("import")?;
    output.remove_work(PREVIEW_WORK)?;
    if looks.is_some() {
        output.remove_work("look")?;
    }
    if per_scene.is_some() {
        output.remove_work(classify::WORK)?;
    }
    output.remove_work("darktable")?;
    if scope.beside_darktable {
        output.remove_work(FROZEN_CONFIG)?;
    }
    let run = Run {
        folder: folder.clone(),
        generated: iso_utc(std::time::SystemTime::now()),
        photos: outcomes,
    };
    output.write(
        DECISIONS_FILE,
        serde_json::to_string_pretty(&run)?.as_bytes(),
    )?;
    let page = render_html(&ReportInput {
        folder: &run.folder,
        generated: run.generated.clone(),
        taste: taste.as_ref(),
        outcomes: &run.photos,
    });
    let report_path = output.write(REPORT_FILE, page.as_bytes())?;
    match open_config {
        Some(open) => {
            open.verify()?;
            snapshot.verify_beside_darktable()?;
        }
        None => snapshot.verify()?,
    }

    let outcomes = &run.photos;
    let written = outcomes.iter().filter(|o| o.sidecar.is_some()).count();
    let by_hand = outcomes
        .iter()
        .filter(|o| o.decision.edit_by_hand())
        .count();
    writeln!(
        report,
        "{written} sidecars written to {}, {} skipped, {by_hand} to look at by hand",
        output.root().display(),
        outcomes.len() - written
    )?;
    writeln!(report, "report: {}", report_path.display())?;
    report.push_str(
        "next: `dtpilot apply --out DIR` shows where the sidecars go, `--confirm` places them next to \
         the RAWs; import the photos into darktable afterwards: it reads sidecars only on import \
         (its library wins afterwards)\n",
    );
    Ok(report)
}

fn line(o: &Outcome) -> String {
    let d = &o.decision;
    let Some(e) = &d.exposure else {
        return format!("skip  {}: {}", o.raw.display(), d.flags.join("; "));
    };
    format!(
        "{}  {}: exposure {:+.2} EV, style {}{}, confidence {:.0} %{}{}",
        if d.edit_by_hand() { "LOOK" } else { "ok  " },
        o.raw.display(),
        e.applied,
        d.style.chosen.as_deref().unwrap_or("none"),
        o.harmony
            .as_ref()
            .map_or(String::new(), |h| format!(", {} harmony", h.rule)),
        d.confidence * 100.0,
        match (&o.look, &o.look_pick) {
            (Some(l), pick) => format!(
                ", look {}distance {:.2} → {:.2}",
                pick.as_ref()
                    .and_then(|_| l.reference.file_name())
                    .map_or(String::new(), |n| format!("{}, ", n.to_string_lossy())),
                l.before,
                l.after
            ),
            (None, Some(_)) => ", no look for its scene".to_owned(),
            (None, None) => String::new(),
        },
        if d.flags.is_empty() {
            String::new()
        } else {
            format!(" ({})", d.flags.join("; "))
        }
    )
}
