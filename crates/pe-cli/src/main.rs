//! `dtpilot`: the darktable autopilot's command-line front end.
//!
//! - `dtpilot inspect FILE…` decodes darktable styles (`.dtstyle`) and edit sidecars (`.xmp`)
//!   and shows every module in effect with its version, blending and settings.
//! - `dtpilot autopilot FOLDER --out DIR [--taste FILE] [--styles DIR]` writes a sidecar with
//!   exposure (and a style when confident) for every RAW in a folder, into the output folder,
//!   with before/after previews and `report.html`.
//! - `dtpilot apply --out DIR [--confirm] [--replace-existing]` places those sidecars next to
//!   their RAWs (a dry run without `--confirm`; existing sidecars kept unless asked).
//! - `dtpilot evaluate FOLDER --out DIR [--styles DIR]` checks dtpilot against the owner's past
//!   edits (leave-one-out, CIEDE2000 against two baselines) and writes `evaluation.html`.
//! - `dtpilot learn RUN --taste-from FOLDER --out DIR` shows what the owner changed after dtpilot
//!   and learns the taste again from their edits plus the photos they changed.
//! - `dtpilot relearn --from FOLDER… --runs DIR --out DIR` is the panel's "learn from my changes":
//!   all of the owner's edits and what they changed on dtpilot's results, kept only if closer.
//! - `dtpilot mimic REFERENCE --raw A.ARW [--raw …] --name NAME --out DIR` fits a darktable style
//!   to a reference look.
//! - `dtpilot taste FOLDER --out DIR` learns the owner's taste from the sidecars in a folder
//!   (read-only) and writes `taste.json`.
//!
//! dtpilot only reads its inputs. Commands that write write only inside the output folder given
//! with `--out`, except `apply --confirm`, which writes only `.xmp` sidecars next to the RAWs;
//! see CLAUDE.md.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use pe_darktable::{Fields, HistoryItem, Sidecar, Style, Value, final_state};

mod ai;
mod apply;
mod autopilot;
mod classify;
mod evaluate;
mod feeling;
mod harmony;
mod install;
mod job;
mod learn;
mod look;
mod mimic;
mod relearn;
mod settings;
mod suggest;
mod taste;

#[derive(Parser)]
#[command(
    name = "dtpilot",
    version,
    about = "darktable autopilot: does the easy edits as darktable sidecars and styles"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Installs dtpilot and its panel in darktable, or removes them. Shows what it would do;
    /// does it with --confirm.
    Install {
        #[arg(long)]
        confirm: bool,
        /// Remove dtpilot instead. Your looks, runs and learned style stay.
        #[arg(long)]
        uninstall: bool,
    },
    /// Shows the panel's settings, or changes them for the next start of darktable.
    Settings {
        /// NAME=VALUE: photos, looks, ai or hermes_url.
        #[arg(long = "set")]
        set: Vec<String>,
        /// Read the key for this AI (hermes, openai or gemini) from standard input and save it in its
        /// private file.
        #[arg(long, value_name = "AI")]
        key: Option<String>,
    },
    /// Runs a job of darktable's panel.
    #[command(hide = true)]
    Job { file: PathBuf },
    /// Lists the look references in a folder, for darktable's panel.
    #[command(hide = true)]
    Looks { folder: PathBuf },
    /// Makes a folder for the results of darktable's panel.
    #[command(hide = true)]
    MakeFolder { folder: PathBuf },
    /// Makes an empty file only its owner can read, for darktable's panel to put a key in.
    #[command(hide = true)]
    KeyFile { file: PathBuf },
    /// Show what a darktable style (.dtstyle) or edit sidecar (.xmp) contains: every module in
    /// effect, its parameter version, blending and decoded settings. Reads only.
    Inspect {
        /// .dtstyle or .xmp files.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Show long lists (curves, tables) in full instead of their first values.
        #[arg(long)]
        full: bool,
        /// Show for a sidecar the whole history, including steps past its end point, instead
        /// of only the modules in effect.
        #[arg(long)]
        history: bool,
    },
    /// Write a darktable sidecar with the easy edits (exposure, and a style when confident) for
    /// every RAW in FOLDER and its subfolders. Reads the RAWs only; writes the sidecars (in the
    /// folder's layout), decisions.json, before/after previews (rendered by darktable-cli),
    /// report.html and working files inside --out.
    Autopilot {
        folder: PathBuf,
        /// Output folder (created if missing). Nothing is written anywhere else.
        #[arg(long)]
        out: PathBuf,
        /// Only this RAW of FOLDER (a file name or a path inside it; may be repeated).
        #[arg(long)]
        only: Vec<PathBuf>,
        /// darktable is open: allow it to save its own config and sidecars during the run. The
        /// darktable plugin uses this.
        #[arg(long)]
        beside_darktable: bool,
        /// taste.json written by `dtpilot taste`. Without it: darktable's defaults, no styles.
        #[arg(long)]
        taste: Option<PathBuf>,
        /// Folders with .dtstyle files to apply styles from (default: darktable's own).
        #[arg(long)]
        styles: Vec<PathBuf>,
        /// A look reference (a JPEG or other image): after its usual edit, each photo's tone and
        /// color are moved toward the reference's look (AgX, color balance rgb, color equalizer;
        /// darktable renders every try, about 3 minutes a photo).
        #[arg(long, group = "look_source")]
        look: Option<PathBuf>,
        /// A folder of look references: each photo is moved toward the one of its scene, or none.
        /// With --ai, the scene is the AI's (checked against the EXIF light); without it, the
        /// reference taken in the nearest light is used.
        #[arg(long, group = "look_source")]
        looks: Option<PathBuf>,
        /// The AI looks at each result and notes what is clearly wrong in the report. It changes
        /// nothing. Needs --ai.
        #[arg(long, requires = "ai")]
        review: bool,
        /// The AI for --looks and --review: `claude` (the API), `claude-code` (your Claude subscription, through
        /// Claude Code), `ollama` (a local model), `hermes` (Hermes Agent), `openai`, `gemini` or `mock:FILE`. Only small
        /// metadata-free previews of the photos and the references are sent.
        #[arg(long)]
        ai: Option<String>,
        /// The model (default: claude-opus-5-5 for Claude, gemma4:12b for Ollama,
        /// gpt-6.2-sol for OpenAI, gemini-helium for Gemini).
        #[arg(long, requires = "ai")]
        ai_model: Option<String>,
        /// The service's address, if not the default.
        #[arg(long, requires = "ai")]
        ai_url: Option<String>,
        /// A file with the API key of `hermes`, `openai` or `gemini` (instead of API_SERVER_KEY,
        /// OPENAI_API_KEY or GEMINI_API_KEY), so it is not on the command line.
        #[arg(long, requires = "ai")]
        ai_key_file: Option<PathBuf>,
        /// How far toward the reference's look, from 0 (dtpilot's edit) to 1 (as close as the
        /// settings get). Default: 0.5, or 1 with --look-closest.
        #[arg(long, requires = "look_source")]
        look_strength: Option<f64>,
        /// As close to the reference as the settings get: all the way in color, also the lean of
        /// the colors (white balance, the hue of the blues) and blown lights (a masked exposure).
        #[arg(long, requires = "look_source")]
        look_closest: bool,
        /// Renders each photo's look search may spend (default: 80, or 120 with --look-closest).
        #[arg(long, requires = "look_source")]
        look_renders: Option<usize>,
    },
    /// Place the sidecars of an autopilot run (in --out) next to their RAWs, so darktable reads them
    /// on import. Without --confirm only shows what it would do. A RAW that already has a
    /// different sidecar keeps it unless --replace-existing (the old one is backed up into --out
    /// first). Refuses a RAW whose checksum changed since autopilot.
    Apply {
        /// The output folder of `dtpilot autopilot` (holds decisions.json and the sidecars).
        #[arg(long)]
        out: PathBuf,
        /// Actually write next to the photos.
        #[arg(long)]
        confirm: bool,
        /// Replace a different sidecar already next to a RAW (backed up first).
        #[arg(long)]
        replace_existing: bool,
    },
    /// Ask an AI what each photo in FOLDER shows (the light, indoors or out, the subject) and
    /// measure its answers on the light against the rule-based classifier (EXIF). Only a small
    /// metadata-free preview of darktable's render is sent. Reads FOLDER only; writes
    /// classify.json inside --out.
    Classify {
        folder: PathBuf,
        /// Output folder (created if missing). Nothing is written anywhere else.
        #[arg(long)]
        out: PathBuf,
        /// The AI: `claude` (the API), `claude-code` (your Claude subscription, through Claude
        /// Code), `ollama` (a local model), `hermes` (Hermes Agent), `openai`, `gemini` or `mock:FILE` (replayed answers).
        #[arg(long)]
        ai: String,
        /// The model (default: claude-opus-5-5 for Claude, gemma4:12b for Ollama,
        /// gpt-6.2-sol for OpenAI, gemini-helium for Gemini).
        #[arg(long)]
        ai_model: Option<String>,
        /// The service's address, if not the default.
        #[arg(long)]
        ai_url: Option<String>,
        /// A file with the API key of `hermes`, `openai` or `gemini` (instead of API_SERVER_KEY,
        /// OPENAI_API_KEY or GEMINI_API_KEY), so it is not on the command line.
        #[arg(long)]
        ai_key_file: Option<PathBuf>,
        /// A folder of look references: also show which one `autopilot --looks` would pick for
        /// each photo. Nothing is edited.
        #[arg(long)]
        looks: Option<PathBuf>,
    },
    /// Check dtpilot against the owner's past edits in FOLDER: for each, learn the taste from the
    /// others, let dtpilot edit the RAW, and compare darktable's renders with the owner's own
    /// (CIEDE2000), against two baselines. Reads FOLDER only; writes evaluation.json,
    /// evaluation.html and the renders inside --out.
    Evaluate {
        folder: PathBuf,
        /// Output folder (created if missing). Nothing is written anywhere else.
        #[arg(long)]
        out: PathBuf,
        /// Folders with .dtstyle files (default: darktable's own).
        #[arg(long)]
        styles: Vec<PathBuf>,
        /// Also leave out of each photo's taste the edits shot within this many minutes of it
        /// (the same scene, e.g. a horizontal and a vertical take), so that learning from the
        /// nearest edits is not flattered by a twin.
        #[arg(long)]
        scene_minutes: Option<f64>,
        /// Also try the styles of the library on top of dtpilot's edit: screen them all on every
        /// fifth photo (small renders), keep the N that bring those closest to your edits, then
        /// report how close the best of them gets on each photo. Chosen knowing your edit: a
        /// ceiling for choosing styles, not a rule. Slow (about two seconds a render).
        #[arg(long)]
        try_styles: Option<usize>,
    },
    /// After fine-tuning dtpilot's photos in darktable: show what you changed and learn the taste
    /// again from your own edits in --taste-from plus the photos you changed (not the ones left as
    /// dtpilot wrote them). RUN is the autopilot output folder. Reads only; writes taste.json,
    /// learn.json and learn.html inside --out.
    Learn {
        run: PathBuf,
        /// The folder with your own past edits (sidecars next to their RAWs).
        #[arg(long)]
        taste_from: PathBuf,
        /// Output folder (created if missing). Nothing is written anywhere else.
        #[arg(long)]
        out: PathBuf,
    },
    /// Learn your style again from every photo you graded in darktable (duplicates too) and from what
    /// you changed on the panel's results. taste.json in --out is replaced only if the new style is
    /// closer to your edits; the old one is kept in a dated backup folder. Your photos are only read.
    Relearn {
        /// A folder with your RAWs and their .xmp files (repeat for more). One that cannot be reached
        /// keeps what was learned from it.
        #[arg(long = "from")]
        from: Vec<PathBuf>,
        /// The folder with the panel's runs.
        #[arg(long)]
        runs: Option<PathBuf>,
        /// The folder with taste.json. Nothing is written anywhere else.
        #[arg(long)]
        out: PathBuf,
        /// Folders with .dtstyle files.
        #[arg(long)]
        styles: Vec<PathBuf>,
        /// darktable is open: work from a copy of its config.
        #[arg(long)]
        beside_darktable: bool,
        /// Go back to the style before the last change instead.
        #[arg(long, conflicts_with_all = ["from", "runs"])]
        undo: bool,
    },
    /// Several versions of one photo to choose from: your usual edit, that edit with each style your
    /// own edits use, and that edit as close as it gets to your look references (the three nearest in
    /// light). Writes a sidecar and a picture of each inside --out. The panel shows them in a window.
    Suggest {
        raw: PathBuf,
        /// Output folder (created if missing). Nothing is written anywhere else.
        #[arg(long)]
        out: PathBuf,
        /// taste.json written by `dtpilot taste`. Without it: a standard edit and no styles.
        #[arg(long)]
        taste: Option<PathBuf>,
        /// Folders with .dtstyle files (default: darktable's own).
        #[arg(long)]
        styles: Vec<PathBuf>,
        /// The folder with your look references.
        #[arg(long)]
        looks: Option<PathBuf>,
        /// darktable is open: work from a copy of its config.
        #[arg(long)]
        beside_darktable: bool,
        /// Renders each look's search may spend (default: 120).
        #[arg(long, requires = "looks")]
        look_renders: Option<usize>,
        /// Instead of styles and looks: three strengths (subtle, medium, strong) of this feeling, such as
        /// --feeling="moody and nostalgic". The AI gets this text, measurements and small previews
        /// without metadata, never the RAW, its name or its place.
        #[arg(long, requires = "ai", conflicts_with = "looks", value_name = "TEXT")]
        feeling: Option<String>,
        /// Who chooses the settings for the feeling: ollama (this computer), claude-code, claude, hermes,
        /// openai, gemini, or mock:FILE.
        #[arg(long, requires = "feeling")]
        ai: Option<String>,
        /// The model, if not the AI's default.
        #[arg(long, requires = "ai")]
        ai_model: Option<String>,
        /// The service's address, if not the default.
        #[arg(long, requires = "ai")]
        ai_url: Option<String>,
        /// A file with the API key of `hermes`, `openai` or `gemini`, so it is not on the command line.
        #[arg(long, requires = "ai")]
        ai_key_file: Option<PathBuf>,
    },
    /// Make a darktable style that gives your RAWs the look of REFERENCE (another photo's finished
    /// look): darktable renders each candidate, and the closest look statistics win. Reads only;
    /// writes NAME.dtstyle, previews, mimic.json and mimic.html inside --out.
    Mimic {
        reference: PathBuf,
        /// A RAW to fit on (give two or three different ones for a style that travels).
        #[arg(long = "raw", required = true)]
        raws: Vec<PathBuf>,
        /// The style's name in darktable.
        #[arg(long)]
        name: String,
        /// How many times the search may render each RAW (about 2 s each): fewer is faster and
        /// rougher.
        #[arg(long, default_value_t = mimic::MAX_EVALUATIONS)]
        max_renders: usize,
        /// Output folder (created if missing). Nothing is written anywhere else.
        #[arg(long)]
        out: PathBuf,
    },
    /// Learn the owner's taste from past darktable sidecars in FOLDER (and its subfolders):
    /// exposure, white balance and style choices measured against each photo's RAW. Reads the
    /// sidecars and RAWs only; writes taste.json and its working files inside --out.
    Taste {
        folder: PathBuf,
        /// Output folder (created if missing). Nothing is written anywhere else.
        #[arg(long)]
        out: PathBuf,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Inspect {
            files,
            full,
            history,
        } => {
            for (i, file) in files.iter().enumerate() {
                if i > 0 {
                    println!();
                }
                print!("{}", inspect(file, full, history)?);
            }
            Ok(())
        }
        Command::Autopilot {
            folder,
            out,
            taste,
            mut styles,
            look,
            looks,
            only,
            beside_darktable,
            review,
            ai,
            ai_model,
            ai_url,
            ai_key_file,
            look_strength,
            look_closest,
            look_renders,
        } => {
            let (strength, renders) = if look_closest {
                (1.0, look::CLOSEST_RENDERS)
            } else {
                (look::DEFAULT_STRENGTH, look::DEFAULT_RENDERS)
            };
            let look_strength = look_strength.unwrap_or(strength);
            let look_renders = look_renders.unwrap_or(renders);
            if styles.is_empty() {
                styles.extend(pe_core::places::darktable_styles_dir());
            }
            let ai = ai
                .map(|ai| {
                    ai::provider(
                        &ai,
                        ai_model.as_deref(),
                        ai_url.as_deref(),
                        ai_key_file.as_deref(),
                    )
                })
                .transpose()?;
            anyhow::ensure!(
                ai.is_none() || looks.is_some() || review,
                "--ai needs something to do: --looks DIR or --review"
            );
            let choice = match (&look, &looks) {
                (Some(reference), _) => Some(look::Looks::One(reference)),
                (None, Some(folder)) => Some(look::Looks::PerScene {
                    folder,
                    ai: ai.as_deref(),
                }),
                (None, None) => None,
            };
            print!(
                "{}",
                autopilot::run(
                    &folder,
                    &out,
                    taste.as_deref(),
                    &styles,
                    choice.map(|c| (c, look_strength, look_renders, look_closest)),
                    ai.as_deref().filter(|_| review),
                    &autopilot::Scope {
                        only: &only,
                        beside_darktable,
                    },
                )?
            );
            Ok(())
        }
        Command::Apply {
            out,
            confirm,
            replace_existing,
        } => {
            print!("{}", apply::run(&out, confirm, replace_existing)?);
            Ok(())
        }
        Command::Classify {
            folder,
            out,
            ai,
            ai_model,
            ai_url,
            ai_key_file,
            looks,
        } => {
            let provider = ai::provider(
                &ai,
                ai_model.as_deref(),
                ai_url.as_deref(),
                ai_key_file.as_deref(),
            )?;
            print!(
                "{}",
                classify::run(&folder, &out, provider.as_ref(), looks.as_deref())?
            );
            Ok(())
        }
        Command::Evaluate {
            folder,
            out,
            mut styles,
            scene_minutes,
            try_styles,
        } => {
            if styles.is_empty() {
                styles.extend(pe_core::places::darktable_styles_dir());
            }
            print!(
                "{}",
                evaluate::run(&folder, &out, &styles, scene_minutes, try_styles)?
            );
            Ok(())
        }
        Command::Learn {
            run,
            taste_from,
            out,
        } => {
            print!("{}", learn::run(&run, &taste_from, &out)?);
            Ok(())
        }
        Command::Relearn {
            from,
            runs,
            out,
            styles,
            beside_darktable,
            undo,
        } => {
            let report = if undo {
                relearn::undo(&out)?
            } else {
                relearn::run(&relearn::Options {
                    from: &from,
                    runs: runs.as_deref(),
                    out: &out,
                    styles: &styles,
                    beside_darktable,
                })?
            };
            print!("{report}");
            Ok(())
        }
        Command::Install { confirm, uninstall } => {
            print!("{}", install::run(confirm, uninstall)?);
            Ok(())
        }
        Command::Settings { set, key } => {
            print!("{}", settings::run(&set, key.as_deref())?);
            Ok(())
        }
        Command::Job { file } => job::run(&file),
        Command::Looks { folder } => {
            for path in look::find_references(&folder)? {
                println!("look: {}", path.display());
            }
            Ok(())
        }
        Command::MakeFolder { folder } => pe_output::make_folder(&folder).map(|_| ()),
        Command::KeyFile { file } => pe_output::new_key_file(&file),
        Command::Suggest {
            raw,
            out,
            taste,
            mut styles,
            looks,
            beside_darktable,
            look_renders,
            feeling,
            ai,
            ai_model,
            ai_url,
            ai_key_file,
        } => {
            // Both or neither: clap sees to it. A bad key or address shows before any work.
            let ai = ai
                .map(|ai| {
                    ai::provider(
                        &ai,
                        ai_model.as_deref(),
                        ai_url.as_deref(),
                        ai_key_file.as_deref(),
                    )
                })
                .transpose()?;
            if styles.is_empty() {
                styles.extend(pe_core::places::darktable_styles_dir());
            }
            suggest::run(&suggest::Options {
                raw: &raw,
                out: &out,
                taste: taste.as_deref(),
                styles: &styles,
                looks: looks.as_deref(),
                beside_darktable,
                look_renders,
                feeling: feeling.as_deref().zip(ai.as_deref()),
            })
        }
        Command::Mimic {
            reference,
            raws,
            name,
            out,
            max_renders,
        } => {
            print!(
                "{}",
                mimic::run(&reference, &raws, &name, &out, max_renders)?
            );
            Ok(())
        }
        Command::Taste { folder, out } => {
            print!("{}", taste::run(&folder, &out)?);
            Ok(())
        }
    }
}

/// The text `inspect` prints for one file.
fn inspect(path: &Path, full: bool, whole_history: bool) -> Result<String> {
    let mut out = String::new();
    let is_xmp = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xmp"));
    let items = if is_xmp {
        let sidecar = Sidecar::load(path)?;
        writeln!(
            out,
            "{}: darktable sidecar, {} history steps, end point {}{}, auto presets applied: {}",
            path.display(),
            sidecar.history.len(),
            sidecar.history_end,
            if sidecar.history_end < sidecar.history.len() {
                format!(
                    " ({} later steps ignored)",
                    sidecar.history.len() - sidecar.history_end
                )
            } else {
                String::new()
            },
            if sidecar.auto_presets_applied {
                "yes"
            } else {
                "no"
            },
        )?;
        if whole_history {
            writeln!(out, "whole history:")?;
            sidecar.history.clone()
        } else {
            let modules = final_state(sidecar.active());
            writeln!(out, "{} modules in effect:", modules.len())?;
            modules
        }
    } else {
        let style = Style::load(path)?;
        writeln!(
            out,
            "{}: darktable style \"{}\", {} modules{}",
            path.display(),
            style.name,
            style.items.len(),
            if style.description.is_empty() {
                String::new()
            } else {
                format!(" ({})", style.description)
            }
        )?;
        style.items
    };
    for item in &items {
        describe(&mut out, item, full)
            .with_context(|| format!("{}: {}", path.display(), item.label()))?;
    }
    Ok(out)
}

fn describe(out: &mut String, item: &HistoryItem, full: bool) -> Result<()> {
    let blending = item.blending()?;
    let mut blend = Vec::new();
    if blending.opacity < 100.0 {
        blend.push(format!("opacity {}", number(blending.opacity)));
    }
    for (on, name) in [
        (blending.drawn_mask, "drawn mask"),
        (blending.parametric_mask, "parametric mask"),
        (blending.raster_mask, "raster mask"),
    ] {
        if on {
            blend.push(name.to_owned());
        }
    }
    if blending.blend_mode != 0 {
        blend.push(format!("blend mode {}", blending.blend_mode));
    }
    writeln!(
        out,
        "  {} v{}{}{}",
        item.label(),
        item.version,
        if item.enabled { "" } else { " (off)" },
        if blend.is_empty() {
            String::new()
        } else {
            format!(", {}", blend.join(", "))
        }
    )?;
    for (name, value) in item.decode()?.0 {
        writeln!(out, "      {name} = {}", show(&value, full))?;
    }
    Ok(())
}

/// Lists longer than this are cut short unless `--full` is given.
const SHORT_LIST: usize = 8;

fn show(value: &Value, full: bool) -> String {
    match value {
        Value::Float(v) => number(f64::from(*v)),
        Value::Int(v) => v.to_string(),
        Value::UInt(v) => v.to_string(),
        Value::U16(v) => v.to_string(),
        Value::Text(text) => format!("{text:?}"),
        Value::List(items) => {
            let shown = if full {
                items.len()
            } else {
                items.len().min(SHORT_LIST)
            };
            let mut text: Vec<String> = items[..shown].iter().map(|v| show(v, full)).collect();
            if shown < items.len() {
                text.push(format!("… {} in all", items.len()));
            }
            format!("[{}]", text.join(", "))
        }
        Value::Struct(fields) => show_fields(fields, full),
    }
}

fn show_fields(fields: &Fields, full: bool) -> String {
    let parts: Vec<String> = fields
        .0
        .iter()
        .map(|(name, value)| format!("{name}: {}", show(value, full)))
        .collect();
    format!("{{{}}}", parts.join(", "))
}

/// A number with at most 4 decimals and no trailing zeros.
fn number(v: f64) -> String {
    let text = format!("{v:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::number;

    #[test]
    fn numbers_are_short() {
        assert_eq!(number(1.5), "1.5");
        assert_eq!(number(2.0), "2");
        assert_eq!(number(-0.00001), "0");
        assert_eq!(number(0.123456), "0.1235");
    }
}
