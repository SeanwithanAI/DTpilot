//! `dtpilot taste FOLDER --out DIR`: learn the owner's taste from past sidecars, read-only.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_analyze::{Support, analyze};
use pe_darktable::runner::Darktable;
use pe_output::{InputSnapshot, Output};
use pe_taste::{PastEdit, Sample, Taste};

/// File name of the learned taste in the output folder.
pub const TASTE_FILE: &str = "taste.json";

/// Sidecars found in a folder.
#[derive(Debug, Default)]
pub struct Found {
    /// (sidecar, RAW next to it), sorted.
    pub pairs: Vec<(PathBuf, PathBuf)>,
    /// Sidecars without their RAW, sorted.
    pub orphans: Vec<PathBuf>,
}

/// Sidecars under `folder`, recursively, without following symbolic links.
pub fn find_sidecars(folder: &Path) -> Result<Found> {
    let mut pairs = Vec::new();
    let mut orphans = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in
            std::fs::read_dir(&dir).with_context(|| format!("cannot list {}", dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
            {
                let raw = path.with_extension("");
                if raw.extension().is_some() && raw.is_file() {
                    pairs.push((path, raw));
                } else {
                    orphans.push(path);
                }
            }
        }
    }
    pairs.sort();
    orphans.sort();
    Ok(Found { pairs, orphans })
}

/// [`find_sidecars`] with darktable's duplicates: `NAME_01.EXT.xmp` is an edit of `NAME.EXT`.
pub fn find_edits(folder: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    let Found { mut pairs, orphans } = find_sidecars(folder)?;
    pairs.extend(
        orphans
            .into_iter()
            .filter_map(|sidecar| Some((sidecar.clone(), original_of(&sidecar)?)))
            .filter(|(_, raw)| raw.is_file()),
    );
    pairs.sort();
    Ok(pairs)
}

/// The RAW a duplicate's sidecar belongs to, by its name.
fn original_of(sidecar: &Path) -> Option<PathBuf> {
    let raw = sidecar.with_extension("");
    let (stem, extension) = (raw.file_stem()?.to_str()?, raw.extension()?.to_str()?);
    let (name, number) = stem.rsplit_once('_')?;
    (number.len() >= 2 && number.bytes().all(|b| b.is_ascii_digit()))
        .then(|| raw.with_file_name(format!("{name}.{extension}")))
}

pub fn run(folder: &Path, out: &Path) -> Result<String> {
    let folder = pe_core::places::resolve(folder)
        .with_context(|| format!("cannot open {}", folder.display()))?;
    let Found { pairs, orphans } = find_sidecars(&folder)?;
    ensure!(
        !pairs.is_empty(),
        "no sidecars with their RAW next to them in {}",
        folder.display()
    );
    let inputs: Vec<PathBuf> = pairs
        .iter()
        .flat_map(|(x, r)| [x.clone(), r.clone()])
        .collect();
    let snapshot = InputSnapshot::take(&inputs)?;
    let output = Output::open(out, std::slice::from_ref(&folder))?;
    let darktable = Darktable::from_environment()?.with_scratch_root(output.work_dir("darktable")?);
    let version = darktable.version()?;
    ensure!(
        version == "5.6.2",
        "dtpilot needs darktable 5.6.2, found {version}"
    );

    let mut report = String::new();
    let mut samples = Vec::new();
    let mut by_dtpilot = 0;
    for (sidecar, raw) in &pairs {
        let edit = PastEdit::load(sidecar)?;
        if edit.by_dtpilot {
            by_dtpilot += 1;
            continue;
        }
        let sha = snapshot
            .sha256(raw)
            .context("input missing from the snapshot")?;
        let analysis = analyze(raw, sha, &darktable, &output)?;
        if let Support::Unsupported(why) = &analysis.support {
            writeln!(report, "skipped {}: {why}", raw.display())?;
        }
        samples.push(Sample { edit, analysis });
    }
    output.remove_work("darktable")?;
    if by_dtpilot > 0 {
        writeln!(
            report,
            "skipped {by_dtpilot} sidecars dtpilot wrote: `dtpilot learn` brings in the ones you changed"
        )?;
    }
    for orphan in &orphans {
        writeln!(
            report,
            "skipped {}: its RAW is not next to it",
            orphan.display()
        )?;
    }

    let taste = Taste::learn(&samples);
    output.write(TASTE_FILE, serde_json::to_string_pretty(&taste)?.as_bytes())?;
    snapshot.verify()?;
    report.push_str(&summary(&taste));
    writeln!(report, "wrote {}", output.root().join(TASTE_FILE).display())?;
    Ok(report)
}

/// A readable summary of what was learned.
pub fn summary(taste: &Taste) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{} sidecars, {} edited beyond darktable's import",
        taste.photos, taste.edited
    );
    match &taste.exposure {
        Some(e) => {
            let _ = writeln!(
                s,
                "exposure: {:+.2} EV {:+.2} × key (from {} photos, typical error {:.2} EV); \
                 a photo of key -5 EV gets {:+.2} EV",
                e.intercept,
                e.slope,
                e.samples,
                e.residual_ev,
                e.predict(-5.0)
            );
            let _ = writeln!(
                s,
                "  edits ended at key {:+.1} / {:+.1} / {:+.1} EV (10th / 50th / 90th percentile); \
                 brightest 5 % up to {:+.1} EV over middle grey",
                e.result_key_ev[0], e.result_key_ev[1], e.result_key_ev[2], e.highlight_ev
            );
        }
        None => s.push_str("exposure: too few edited photos to learn from\n"),
    }
    let wb = &taste.white_balance;
    let _ = writeln!(
        s,
        "white balance: kept darktable's on {} of {}; median change {:+.1} mired (spread {:.1}): {}",
        wb.kept,
        wb.samples,
        wb.median_shift_mired,
        wb.spread_mired,
        if wb.consistent() {
            "consistent, repeated"
        } else {
            "not consistent, darktable's kept"
        }
    );
    s.push_str("styles:\n");
    for style in &taste.styles {
        let _ = writeln!(
            s,
            "  {:3} × {}",
            style.photos.len(),
            style.style.as_deref().unwrap_or("(no style)")
        );
    }
    let check = pe_autopilot::style_check(taste);
    let _ = writeln!(
        s,
        "style rule on your own edits, each left out in turn: {} of {} as you chose, {} wrong style, \
         {} styled edits left unstyled",
        check.right, check.photos, check.wrong, check.missed
    );
    if let Some(agx) = &taste.agx {
        let end = |name: &str, e: &pe_taste::AgxEnd| match agx.usual(e) {
            Some(v) => format!(
                "{name} {v:+.2} EV (changed on {} of {}, spread {:.2}, leave-one-out error {:.2} EV)",
                e.changed, agx.photos, e.spread_ev, e.check_error_ev
            ),
            None => format!(
                "{name} kept (changed on only {} of {})",
                e.changed, agx.photos
            ),
        };
        let _ = writeln!(
            s,
            "AgX range: {}; {}",
            end("black", &agx.black),
            end("white", &agx.white)
        );
    }
    for module in &taste.usual {
        let notable: Vec<String> = module
            .fields
            .iter()
            .filter(|f| f.value != 0.0 || f.check_error > 0.01)
            .filter(|f| !f.whole)
            .map(|f| format!("{} {:.3} (±{:.2})", f.name, f.value, f.check_error))
            .collect();
        let _ = writeln!(
            s,
            "{} as you usually set it, from {} edits: {}",
            module.operation,
            module.photos,
            notable.join(", ")
        );
    }
    if let Some(mask) = &taste.tone_mask {
        let setting = |name: &str, m: &pe_taste::MaskSetting| {
            format!(
                "{name} from {} edits: {} (darktable's picker {:+.2} offset: error {:.2} EV; your usual {:+.2}: error {:.2} EV)",
                m.samples,
                if m.uses_port() {
                    "per photo"
                } else {
                    "your usual"
                },
                m.offset,
                m.port_error,
                m.usual,
                m.usual_error
            )
        };
        let _ = writeln!(
            s,
            "tone equalizer mask: {}; {}",
            setting("exposure", &mask.exposure),
            setting("contrast", &mask.contrast)
        );
    }
    let top: Vec<String> = taste
        .modules
        .iter()
        .take(10)
        .map(|(m, n)| format!("{m} {n}"))
        .collect();
    let _ = writeln!(s, "modules: {}", top.join(", "));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duplicates_sidecar_names_its_raw() {
        let raw = |s: &str| original_of(Path::new(s));
        assert_eq!(raw("/p/Fuji_01.ARW.xmp"), Some("/p/Fuji.ARW".into()));
        assert_eq!(raw("/p/A_1_12.ARW.xmp"), Some("/p/A_1.ARW".into()));
        assert_eq!(raw("/p/Fuji.ARW.xmp"), None);
        assert_eq!(raw("/p/Fuji_top.ARW.xmp"), None);
        assert_eq!(raw("/p/Fuji_1.ARW.xmp"), None);
        assert_eq!(raw("/p/Fuji.xmp"), None);
    }
}
