//! `dtpilot learn RUN --taste-from FOLDER --out DIR`: what the owner changed after dtpilot, and a
//! new taste. RUN is an autopilot output folder (its `decisions.json` and sidecars); each photo's
//! sidecar next to its RAW is what darktable wrote after the owner's fine-tuning. A photo the
//! owner changed counts as one of their edits; one left as dtpilot wrote it does not, so dtpilot
//! never learns from itself. The taste is learned again from the owner's own
//! edits in FOLDER plus the changed photos, each photo once. Reads only; writes `taste.json`,
//! `learn.json` and `learn.html` inside --out.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_analyze::analyze;
use pe_autopilot::Run;
use pe_darktable::runner::Darktable;
use pe_output::{InputSnapshot, Output, sidecar_path_for};
use pe_report::learn::{LEARN_FILE, LEARN_REPORT, Learned, PhotoChanges, render_learn};
use pe_taste::changes::changes;
use pe_taste::{PastEdit, Sample, Taste};

use crate::autopilot::DECISIONS_FILE;
use crate::taste::{Found, TASTE_FILE, find_sidecars, summary};

pub fn run(run_dir: &Path, taste_from: &Path, out: &Path) -> Result<String> {
    let decisions = run_dir.join(DECISIONS_FILE);
    let run: Run = serde_json::from_slice(
        &std::fs::read(&decisions)
            .with_context(|| format!("cannot read {}", decisions.display()))?,
    )
    .with_context(|| {
        format!(
            "{} is not from this dtpilot's autopilot",
            decisions.display()
        )
    })?;
    ensure!(
        run.folder.is_absolute(),
        "{} names a relative photo folder",
        decisions.display()
    );
    let taste_from = pe_core::places::resolve(taste_from)
        .with_context(|| format!("cannot open {}", taste_from.display()))?;
    let Found { pairs, .. } = find_sidecars(&taste_from)?;

    // The run's photos: dtpilot's sidecar, and the owner's next to the RAW if there is one.
    let mut photos = Vec::new();
    for photo in run.photos.iter().filter(|p| !p.skipped()) {
        let raw = run.folder.join(&photo.raw);
        let ours = run_dir.join(photo.sidecar.as_ref().context("no sidecar")?);
        let theirs = sidecar_path_for(&raw)?;
        photos.push((photo, raw, ours, theirs));
    }
    let mut inputs: Vec<PathBuf> = pairs
        .iter()
        .flat_map(|(x, r)| [x.clone(), r.clone()])
        .collect();
    for (_, raw, ours, theirs) in &photos {
        inputs.push(raw.clone());
        inputs.push(ours.clone());
        if theirs.is_file() {
            inputs.push(theirs.clone());
        }
    }
    inputs.sort();
    inputs.dedup();
    let snapshot = InputSnapshot::take(&inputs)?;
    let output = Output::open(out, &[taste_from.clone(), run.folder.clone()])?;
    let darktable = Darktable::from_environment()?.with_scratch_root(output.work_dir("darktable")?);
    let version = darktable.version()?;
    ensure!(
        version == "5.6.2",
        "dtpilot needs darktable 5.6.2, found {version}"
    );

    // Compare each run photo with what the owner left.
    let mut results = Vec::new();
    let mut changed_pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (photo, raw, ours, theirs) in &photos {
        let mut result = PhotoChanges {
            raw: photo.raw.clone(),
            status: String::new(),
            changes: vec![],
        };
        if !theirs.is_file() {
            result.status = "no sidecar next to the RAW (not applied?)".into();
        } else if snapshot.sha256(raw) != Some(photo.sha256.as_str()) {
            result.status = "the RAW changed since autopilot: not used".into();
        } else {
            let ours_text = std::fs::read_to_string(ours)
                .with_context(|| format!("cannot read {}", ours.display()))?;
            let theirs_text = std::fs::read_to_string(theirs)
                .with_context(|| format!("cannot read {}", theirs.display()))?;
            if !PastEdit::load(theirs).is_ok_and(|e| e.by_dtpilot) {
                result.status =
                    "the sidecar next to the RAW is not dtpilot's (kept or replaced): not used"
                        .into();
            } else {
                let found = changes(&ours_text, &theirs_text)?;
                if found.is_empty() {
                    result.status = "unchanged: not learned from".into();
                } else {
                    result.status = "changed: learned from".into();
                    result.changes = found.iter().map(|c| c.describe()).collect();
                    changed_pairs.push((theirs.clone(), raw.clone()));
                }
            }
        }
        results.push(result);
    }

    // The owner's own edits (dtpilot's sidecars left out) plus the changed photos, each RAW once.
    let mut by_raw: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for (sidecar, raw) in &pairs {
        if PastEdit::load(sidecar).is_ok_and(|e| !e.by_dtpilot) {
            by_raw.insert(raw.clone(), sidecar.clone());
        }
    }
    let from_folder = by_raw.len();
    for (sidecar, raw) in &changed_pairs {
        by_raw.insert(raw.clone(), sidecar.clone());
    }
    let mut samples = Vec::new();
    for (raw, sidecar) in &by_raw {
        let edit = PastEdit::load(sidecar)?;
        let sha = snapshot
            .sha256(raw)
            .context("input missing from the snapshot")?;
        let analysis = analyze(raw, sha, &darktable, &output)?;
        samples.push(Sample { edit, analysis });
    }
    output.remove_work("darktable")?;
    let taste = Taste::learn(&samples);

    let learned = Learned {
        run: run_dir.to_path_buf(),
        taste_from: taste_from.clone(),
        generated: pe_output::iso_utc(std::time::SystemTime::now()),
        from_folder,
        from_run: changed_pairs.len(),
        photos: results,
    };
    output.write(TASTE_FILE, serde_json::to_string_pretty(&taste)?.as_bytes())?;
    output.write(
        LEARN_FILE,
        serde_json::to_string_pretty(&learned)?.as_bytes(),
    )?;
    let page = output.write(LEARN_REPORT, render_learn(&learned).as_bytes())?;
    snapshot.verify()?;

    let mut report = String::new();
    for p in &learned.photos {
        writeln!(report, "{}: {}", p.raw.display(), p.status)?;
        for c in &p.changes {
            writeln!(report, "    {c}")?;
        }
    }
    writeln!(
        report,
        "taste learned from {} of your edits in {} and {} photos you changed after dtpilot",
        learned.from_folder,
        taste_from.display(),
        learned.from_run
    )?;
    report.push_str(&summary(&taste));
    writeln!(
        report,
        "wrote {} and {}",
        output.root().join(TASTE_FILE).display(),
        page.display()
    )?;
    Ok(report)
}
