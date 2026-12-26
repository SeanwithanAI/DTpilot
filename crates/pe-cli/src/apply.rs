//! `dtpilot apply --out DIR [--confirm] [--replace-existing]`: copies the sidecars of an autopilot
//! run next to their RAWs, so darktable reads them on import. A dry run without `--confirm`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_autopilot::Run;
use pe_output::{InputSnapshot, Output, Placement, sha256_file, sidecar_path_for};

use crate::autopilot::DECISIONS_FILE;

/// What will happen (or happened) to one photo.
#[derive(Debug, PartialEq)]
enum Plan {
    Place,
    Replace,
    AlreadyThere,
    KeepExisting,
    /// Refused, with the reason.
    Refuse(String),
}

pub fn run(out: &Path, confirm: bool, replace_existing: bool) -> Result<String> {
    let decisions = out.join(DECISIONS_FILE);
    let run: Run = serde_json::from_slice(
        &std::fs::read(&decisions)
            .with_context(|| format!("cannot read {}", decisions.display()))?,
    )
    .with_context(|| {
        format!(
            "{} is not from this dtpilot's autopilot (rerun `dtpilot autopilot`)",
            decisions.display()
        )
    })?;
    ensure!(
        run.folder.is_absolute(),
        "{} names a relative photo folder",
        decisions.display()
    );

    // The plan: read only.
    let mut plans = Vec::new();
    for photo in run.photos.iter().filter(|p| !p.skipped()) {
        let sidecar = photo.sidecar.clone().unwrap_or_default();
        let raw = run.folder.join(&photo.raw);
        let plan = plan(out, &sidecar, &raw, &photo.sha256, replace_existing);
        plans.push((photo.raw.clone(), sidecar, raw, plan));
    }

    let mut report = String::new();
    let mut placed: Vec<PathBuf> = Vec::new();
    if confirm {
        let output = Output::open(out, std::slice::from_ref(&run.folder))?;
        let raws: Vec<PathBuf> = plans
            .iter()
            .filter(|(.., p)| matches!(p, Plan::Place | Plan::Replace))
            .map(|(_, _, raw, _)| raw.clone())
            .collect();
        let snapshot = InputSnapshot::take(&raws)?;
        for (relative, sidecar, raw, plan) in &mut plans {
            if !matches!(plan, Plan::Place | Plan::Replace) {
                continue;
            }
            // Checked again against the snapshot: the photo must still be the analysed one.
            let expected = run
                .photos
                .iter()
                .find(|p| &p.raw == relative)
                .map(|p| p.sha256.as_str());
            if snapshot.sha256(raw) != expected {
                *plan = Plan::Refuse("the RAW changed since autopilot ran".into());
                continue;
            }
            *plan = match output.place_sidecar(sidecar, raw, relative, replace_existing) {
                Err(error) => Plan::Refuse(format!("{error:#}")),
                Ok(Placement::Placed) => Plan::Place,
                Ok(Placement::Replaced { backup }) => {
                    writeln!(
                        report,
                        "backed up the old sidecar of {} to {}",
                        relative.display(),
                        output.root().join(backup).display()
                    )?;
                    Plan::Replace
                }
                Ok(Placement::AlreadyThere) => Plan::AlreadyThere,
                Ok(Placement::KeptExisting) => Plan::KeepExisting,
            };
            if matches!(plan, Plan::Place | Plan::Replace) {
                placed.push(sidecar_path_for(raw)?);
            }
        }
        snapshot.verify_allowing(&placed)?;
    }

    let mut kept = 0;
    for (relative, _, raw, plan) in &plans {
        let target = sidecar_path_for(raw)?;
        let line = match (plan, confirm) {
            (Plan::Place, true) => format!("placed     {}", target.display()),
            (Plan::Place, false) => format!("would place {}", target.display()),
            (Plan::Replace, true) => format!("replaced   {}", target.display()),
            (Plan::Replace, false) => format!(
                "would replace {} (the old one backed up first)",
                target.display()
            ),
            (Plan::AlreadyThere, _) => {
                format!("unchanged  {}: already dtpilot's", target.display())
            }
            (Plan::KeepExisting, _) => {
                kept += 1;
                format!(
                    "kept       {}: the photo has its own sidecar",
                    target.display()
                )
            }
            (Plan::Refuse(why), _) => format!("refused    {}: {why}", relative.display()),
        };
        writeln!(report, "{line}")?;
    }
    let skipped = run.photos.iter().filter(|p| p.skipped()).count();
    if skipped > 0 {
        writeln!(
            report,
            "{skipped} photos had no sidecar (skipped by autopilot)"
        )?;
    }
    if kept > 0 {
        writeln!(
            report,
            "{kept} existing sidecars kept; --replace-existing replaces them, backing each up into {} first",
            out.display()
        )?;
    }
    if confirm {
        writeln!(
            report,
            "{} sidecars placed. Import the photos into darktable now: it reads sidecars only on \
             import. For a photo already in darktable's library, use history stack → load sidecar file.",
            placed.len()
        )?;
    } else {
        report.push_str("dry run: nothing was written; add --confirm to place the sidecars\n");
    }
    Ok(report)
}

/// What would happen to one photo, from reading only.
fn plan(out: &Path, sidecar: &Path, raw: &Path, sha256: &str, replace_existing: bool) -> Plan {
    let source = out.join(sidecar);
    let Ok(bytes) = std::fs::read(&source) else {
        return Plan::Refuse(format!("{} is missing", source.display()));
    };
    match sha256_file(raw) {
        Err(_) => return Plan::Refuse(format!("{} not found", raw.display())),
        Ok(sha) if sha != sha256 => {
            return Plan::Refuse("the RAW changed since autopilot ran; rerun autopilot".into());
        }
        Ok(_) => {}
    }
    let Ok(target) = sidecar_path_for(raw) else {
        return Plan::Refuse("the RAW's path has no file name".into());
    };
    match std::fs::read(&target) {
        Err(_) => Plan::Place,
        Ok(existing) if existing == bytes => Plan::AlreadyThere,
        Ok(_) if replace_existing => Plan::Replace,
        Ok(_) => Plan::KeepExisting,
    }
}
