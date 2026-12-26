//! `dtpilot install`: puts this dtpilot, the window beside it and the panel in their places.

use anyhow::{Context, Result, ensure};
use pe_core::places;
use pe_darktable::runner::Darktable;
use pe_output::{InstallPlaces, Plan};

/// The panel this dtpilot belongs to.
const PANEL: &str = include_str!("../../../plugins/darktable/dtpilot.lua");
const SUPPORTED: &str = "5.6.2";

/// Returns what was done, or without `confirm` what would be.
pub fn run(confirm: bool, uninstall: bool) -> Result<String> {
    let folders = InstallPlaces {
        config: places::darktable_config_dir()
            .context("cannot tell where darktable's settings are")?,
        data: places::data_dir().context("cannot tell where dtpilot's files go")?,
        programs: places::programs_dir().context("cannot tell where programs go")?,
    };
    let plan = if uninstall {
        Plan::uninstall(&folders)?
    } else {
        ensure!(
            folders.config.is_dir(),
            "darktable has no settings at {} yet: install darktable {SUPPORTED}, start it once, close it, and try again",
            folders.config.display()
        );
        let version = Darktable::from_environment()
            .and_then(|d| d.version())
            .context("darktable was not found")?;
        ensure!(
            version == SUPPORTED,
            "dtpilot works with darktable {SUPPORTED} only, and this is {version}"
        );
        let here = std::env::current_exe()?;
        Plan::install(&folders, here.parent().context("no program folder")?, PANEL)?
    };
    let steps: String = plan.describe().iter().map(|s| format!("  {s}\n")).collect();
    if plan.is_empty() {
        let state = if uninstall {
            "is not installed"
        } else {
            "is installed and up to date"
        };
        return Ok(format!("dtpilot {state}. Nothing to do.\n"));
    }
    if !confirm {
        return Ok(format!(
            "This would:\n{steps}Nothing was changed. Add --confirm to do it.\n"
        ));
    }
    plan.carry_out()?;
    let done = if uninstall {
        format!(
            "dtpilot is removed. Your looks, runs and learned style are still in {}.",
            folders.data.display()
        )
    } else {
        "dtpilot is installed. Start darktable (again, if it is open): the panel is on the right in the lighttable.".into()
    };
    Ok(format!("{steps}{done}\n"))
}
